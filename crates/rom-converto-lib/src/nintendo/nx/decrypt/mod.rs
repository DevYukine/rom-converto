//! Encrypted NSP/XCI -> NxEmu DNSP/DXCI.
//!
//! NxEmu ships no decryption code and loads `.dnsp` / `.dxci` instead:
//! the same containers with every NCA rewritten as plaintext (see
//! [`nca`]) and the gamecard magic changed from `HEAD` to `DXCI`.
//! Decryption preserves every size, so the output mirrors the input
//! byte for byte except for the rewritten NCAs, the HFS0 entry hashes
//! that cover their headers, and the gamecard header's root-HFS0 hash.
//! Tickets, certificates, and CNMT XMLs are copied through untouched.
//!
//! A [`DecryptPlan`] reads the output at any offset and
//! [`DecryptPlan::stream`] sends it in order to a [`DecryptSink`]: a file
//! for `nx decrypt`, the NX writer for a native pack.

pub(crate) mod bucket_tree;
pub(crate) mod nca;

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::nintendo::nx::constants::{
    DNCA_MAGIC, HFS0_ENTRY_SIZE, HFS0_HEADER_SIZE, NCA_HEADER_SIZE,
};
use crate::nintendo::nx::container::{
    ContainerEntry, ContainerKind, DXCI_MAGIC, XCI_HEAD_MAGIC_OFFSET, list_container,
    xci_root_partitions,
};
use crate::nintendo::nx::error::{NxError, NxResult};
use crate::nintendo::nx::keys::KeySet;
use crate::nintendo::nx::meta::merge_inline_tickets;
use crate::nintendo::nx::models::hfs0::{Hfs0, Hfs0FileRef};
use crate::nintendo::nx::ncz::expand::expand;
use crate::nintendo::nx::walker::{InputReader, NcaInput};
use crate::util::bytes::u64_le;
use crate::util::{
    AtomicProgress, CancelToken, Cancelled, ProgressReporter, extent_end, run_scratch_write,
};
use nca::NcaPlainPlan;

const XCI_HFS0_OFFSET_FIELD: u64 = 0x130;
const XCI_ROOT_HEADER_SIZE_OFFSET: usize = 0x138;
const XCI_ROOT_HEADER_HASH_OFFSET: usize = 0x140;
/// Gamecard header length; the root HFS0 can never start inside it.
const XCI_HEADER_SIZE: u64 = 0x200;
const HFS0_ENTRY_HASH_OFFSET: usize = 0x20;
const CHUNK: usize = 4 << 20;

/// The name [`DecryptPlan::stream`] gives a gamecard's update partition.
pub(crate) const UPDATE_PARTITION: &str = "partition.hfs0";

/// Decrypts the NSP or XCI at `input` into the DNSP/DXCI at `output`.
/// Tickets bundled in the container supply the title keys of
/// rights-protected NCAs; `keys` must hold the header key and the
/// key-area/titlekek keys for each NCA's key generation.
///
/// # Errors
/// Fails if `input` is compressed (NSZ/XCZ), if a needed key is
/// missing, if an NCA already carries the `DNCA` magic, if a section
/// uses XTS (encrypted input only) or a sparse layer, or on the
/// underlying I/O and parsing errors. Plaintext NCAs (NCA3 magic,
/// header and sections in the clear) are accepted and only get their
/// headers rewritten.
pub fn decrypt_container(
    input: &Path,
    output: &Path,
    keys: &KeySet,
    progress: &dyn ProgressReporter,
    cancel: Option<&CancelToken>,
) -> NxResult<()> {
    let plan = plan_decrypt(input, keys)?;
    for warning in &plan.warnings {
        progress.warn(warning);
    }
    let never = CancelToken::new();
    let cancel = cancel.unwrap_or(&never);
    let mut out = BufWriter::new(File::create(output)?);
    plan.stream(
        &mut WriteSink {
            out: &mut out,
            cancel,
        },
        progress,
        cancel,
    )?;
    out.flush()?;
    Ok(())
}

/// Async twin of [`decrypt_container`]: writes to a scratch sibling of
/// `output` and publishes it on success; a cancelled or failed run
/// leaves nothing behind.
pub async fn decrypt_container_async(
    input: PathBuf,
    output: PathBuf,
    keys: KeySet,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> NxResult<()> {
    let plan = tokio::task::spawn_blocking(move || plan_decrypt(&input, &keys)).await??;
    for warning in &plan.warnings {
        progress.warn(warning);
    }
    progress.start(plan.total, "Decrypting Switch container");
    run_scratch_write(
        &output,
        true,
        progress,
        &cancel,
        move |file, bytes_done, cancel| {
            let proxy = AtomicProgress {
                counter: bytes_done,
            };
            let mut out = BufWriter::new(file);
            let mut sink = WriteSink {
                out: &mut out,
                cancel: &cancel,
            };
            plan.stream(&mut sink, &proxy, &cancel)?;
            out.flush()?;
            Ok(())
        },
    )
    .await
}

/// Receives the output of a [`DecryptPlan`] front to back.
pub(crate) trait DecryptSink {
    /// Container bytes outside every NCA, in chunks: rewritten headers
    /// and ranges copied from the input.
    fn bytes(&mut self, bytes: &[u8]) -> NxResult<()>;
    /// One whole NCA as written (plaintext), or a gamecard's whole
    /// update partition named [`UPDATE_PARTITION`]. `src` yields exactly
    /// `size` bytes.
    fn file(&mut self, name: &str, size: u64, src: &mut dyn Read) -> NxResult<()>;
}

/// [`DecryptSink`] writing the output as one file.
struct WriteSink<'a, W> {
    out: &'a mut W,
    cancel: &'a CancelToken,
}

impl<W: Write> DecryptSink for WriteSink<'_, W> {
    fn bytes(&mut self, bytes: &[u8]) -> NxResult<()> {
        Ok(self.out.write_all(bytes)?)
    }

    fn file(&mut self, _: &str, size: u64, src: &mut dyn Read) -> NxResult<()> {
        let mut buf = vec![0u8; CHUNK.min(size as usize)];
        let mut left = size;
        while left > 0 {
            if self.cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            let n = (CHUNK as u64).min(left) as usize;
            src.read_exact(&mut buf[..n])?;
            self.out.write_all(&buf[..n])?;
            left -= n as u64;
        }
        Ok(())
    }
}

/// Counts the bytes read through it towards the progress.
pub(crate) struct Counted<'a, R> {
    pub inner: R,
    pub progress: &'a dyn ProgressReporter,
}

impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.progress.inc(n as u64);
        Ok(n)
    }
}

/// Everything a decrypt run writes: the byte ranges of the source that
/// differ in the output, plus the warnings planning produced.
pub(crate) struct DecryptPlan {
    src: Arc<dyn NcaInput>,
    /// Output size, which is the source's.
    pub(crate) total: u64,
    /// Ascending and disjoint.
    segments: Vec<Segment>,
    /// The `(offset, size)` of a gamecard's update partition when it
    /// holds files.
    update: Option<(u64, u64)>,
    /// Planning runs off the reporter (behind a byte-counter proxy under
    /// `spawn_blocking`), so its warnings are replayed by the caller.
    pub(crate) warnings: Vec<String>,
}

fn plan_decrypt(input: &Path, keys: &KeySet) -> NxResult<DecryptPlan> {
    let listing = list_container(input)?;
    // An NSZ renamed to .nsp passes the extension gate, so the entry
    // names are the only reliable compression signal.
    if listing.kind.is_compressed() || listing.entries.iter().any(|e| is_ncz(&e.name)) {
        return Err(NxError::CompressedInputUnsupported(input.to_path_buf()));
    }
    let mut keys = keys.clone();
    merge_inline_tickets(input, &listing, &mut keys);
    let file = File::open(input)?;
    let total = file.metadata()?.len();
    DecryptPlan::new(Arc::new(file), total, listing.kind, &listing.entries, &keys)
}

/// Plans the DNSP or DXCI a native pack keeps for `input`: what
/// `nx decrypt` writes for an NSP or XCI, or for the NSP or XCI an NSZ or
/// XCZ decompresses to (read in place, nothing decompressed to disk), and
/// the input itself when every game NCA in it is already `DNCA`.
///
/// # Errors
/// As [`decrypt_container`], plus NCZ header and size errors.
pub(crate) fn plan_pack(input: &Path, keys: &KeySet) -> NxResult<DecryptPlan> {
    let listing = list_container(input)?;
    let mut keys = keys.clone();
    merge_inline_tickets(input, &listing, &mut keys);
    let (src, total, kind, entries): (Arc<dyn NcaInput>, _, _, _) =
        if listing.kind.is_compressed() || listing.entries.iter().any(|e| is_ncz(&e.name)) {
            let kind = if listing.kind.is_xci() {
                ContainerKind::Xcz
            } else {
                ContainerKind::Nsz
            };
            let e = expand(input, kind, keys.header_key()?)?;
            (e.src, e.total, e.kind, e.entries)
        } else {
            let file = File::open(input)?;
            let total = file.metadata()?.len();
            (Arc::new(file), total, listing.kind, listing.entries)
        };
    if all_dnca(&*src, total, &entries)? {
        DecryptPlan::plain(src, total, kind, &entries)
    } else {
        DecryptPlan::new(src, total, kind, &entries, &keys)
    }
}

/// Whether every NCA outside an update partition already carries `DNCA`.
fn all_dnca(src: &dyn NcaInput, total: u64, entries: &[ContainerEntry]) -> NxResult<bool> {
    let mut ncas = entries
        .iter()
        .filter(|e| is_nca(&e.name) && e.partition != Some("update"))
        .peekable();
    if ncas.peek().is_none() {
        return Ok(false);
    }
    let mut magic = [0u8; 4];
    for e in ncas {
        if e.size < NCA_HEADER_SIZE as u64 || extent_end(e.abs_offset, e.size, total).is_none() {
            return Ok(false);
        }
        src.read_exact_at(&mut magic, e.abs_offset + 0x200)?;
        if magic != DNCA_MAGIC {
            return Ok(false);
        }
    }
    Ok(true)
}

/// One byte range of the output that differs from the input: either
/// replacement bytes (patched headers) or an NCA, rewritten as
/// plaintext or (`None`) kept as it is.
struct Segment {
    abs: u64,
    len: u64,
    kind: SegmentKind,
}

enum SegmentKind {
    Bytes(Vec<u8>),
    Nca {
        name: String,
        plan: Option<NcaPlainPlan>,
    },
}

fn is_nca(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".nca")
}

fn is_ncz(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".ncz")
}

impl DecryptPlan {
    fn new(
        src: Arc<dyn NcaInput>,
        total: u64,
        kind: ContainerKind,
        entries: &[ContainerEntry],
        keys: &KeySet,
    ) -> NxResult<Self> {
        let mut warnings = Vec::new();
        let (segments, update) = match kind {
            ContainerKind::Nsp => (nsp_segments(&src, total, entries, keys)?, None),
            ContainerKind::Xci => {
                let layout = xci_layout(&*src, total)?;
                let update = layout.update;
                (
                    xci_segments(&src, total, layout, keys, &mut warnings)?,
                    update,
                )
            }
            ContainerKind::Nsz | ContainerKind::Xcz => {
                unreachable!("compressed kinds are expanded or rejected first")
            }
        };
        Self::assemble(src, total, segments, update, warnings)
    }

    /// The plan of an already decrypted container: its NCAs as they are.
    fn plain(
        src: Arc<dyn NcaInput>,
        total: u64,
        kind: ContainerKind,
        entries: &[ContainerEntry],
    ) -> NxResult<Self> {
        let segments = entries
            .iter()
            .filter(|e| is_nca(&e.name))
            .map(|e| Segment {
                abs: e.abs_offset,
                len: e.size,
                kind: SegmentKind::Nca {
                    name: e.name.clone(),
                    plan: None,
                },
            })
            .collect();
        let update = match kind {
            ContainerKind::Xci => xci_layout(&*src, total)?.update,
            _ => None,
        };
        Self::assemble(src, total, segments, update, Vec::new())
    }

    fn assemble(
        src: Arc<dyn NcaInput>,
        total: u64,
        mut segments: Vec<Segment>,
        update: Option<(u64, u64)>,
        warnings: Vec<String>,
    ) -> NxResult<Self> {
        segments.sort_by_key(|s| s.abs);
        let mut pos = 0;
        for s in &segments {
            if s.abs < pos {
                return Err(NxError::OverlappingEntries);
            }
            pos = extent_end(s.abs, s.len, total).ok_or(NxError::OverlappingEntries)?;
        }
        if update.is_some_and(|(at, len)| extent_end(at, len, total).is_none()) {
            return Err(NxError::OverlappingEntries);
        }
        Ok(Self {
            src,
            total,
            segments,
            update,
            warnings,
        })
    }

    /// The NCAs outside a gamecard's update partition as `(name, offset,
    /// size)` in the output, in output order.
    pub(crate) fn ncas(&self) -> Vec<(&str, u64, u64)> {
        let in_update = |abs: u64| {
            self.update
                .is_some_and(|(at, len)| abs >= at && abs - at < len)
        };
        self.segments
            .iter()
            .filter_map(|s| match &s.kind {
                SegmentKind::Nca { name, .. } if !in_update(s.abs) => {
                    Some((name.as_str(), s.abs, s.len))
                }
                _ => None,
            })
            .collect()
    }

    /// Sends the output to `sink` front to back: every NCA (and an
    /// update partition) through [`DecryptSink::file`], everything
    /// between them through [`DecryptSink::bytes`].
    ///
    /// # Errors
    /// Fails on read errors, sink errors, and with
    /// [`NxError::Cancelled`] once `cancel` fires.
    pub(crate) fn stream(
        &self,
        sink: &mut dyn DecryptSink,
        progress: &dyn ProgressReporter,
        cancel: &CancelToken,
    ) -> NxResult<()> {
        let mut units = self.ncas();
        units.extend(self.update.map(|(at, len)| (UPDATE_PARTITION, at, len)));
        units.sort_by_key(|u| u.1);

        let mut buf = vec![0u8; CHUNK];
        let mut pos = 0;
        for (name, abs, len) in units {
            if abs < pos {
                return Err(NxError::OverlappingEntries);
            }
            self.stream_bytes(pos, abs, &mut buf, sink, progress, cancel)?;
            let mut src = Counted {
                inner: InputReader::new(self, abs, len),
                progress,
            };
            sink.file(name, len, &mut src)?;
            pos = abs + len;
        }
        self.stream_bytes(pos, self.total, &mut buf, sink, progress, cancel)
    }

    fn stream_bytes(
        &self,
        mut pos: u64,
        end: u64,
        buf: &mut [u8],
        sink: &mut dyn DecryptSink,
        progress: &dyn ProgressReporter,
        cancel: &CancelToken,
    ) -> NxResult<()> {
        while pos < end {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            let n = (buf.len() as u64).min(end - pos) as usize;
            self.read_exact_at(&mut buf[..n], pos)?;
            sink.bytes(&buf[..n])?;
            progress.inc(n as u64);
            pos += n as u64;
        }
        Ok(())
    }
}

/// The output, readable at any offset.
impl NcaInput for DecryptPlan {
    fn read_exact_at(&self, mut buf: &mut [u8], mut offset: u64) -> NxResult<()> {
        if extent_end(offset, buf.len() as u64, self.total).is_none() {
            return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
        }
        while !buf.is_empty() {
            let i = self.segments.partition_point(|s| s.abs + s.len <= offset);
            let n = match self.segments.get(i) {
                Some(s) if s.abs <= offset => {
                    let rel = offset - s.abs;
                    let n = (s.len - rel).min(buf.len() as u64) as usize;
                    let head = &mut buf[..n];
                    match &s.kind {
                        SegmentKind::Bytes(bytes) => {
                            head.copy_from_slice(&bytes[rel as usize..rel as usize + n]);
                        }
                        SegmentKind::Nca {
                            plan: Some(plan), ..
                        } => plan.read_plain(&*self.src, s.abs, rel, head)?,
                        SegmentKind::Nca { plan: None, .. } => {
                            self.src.read_exact_at(head, offset)?;
                        }
                    }
                    n
                }
                next => {
                    let end = next.map_or(self.total, |s| s.abs);
                    let n = (end - offset).min(buf.len() as u64) as usize;
                    self.src.read_exact_at(&mut buf[..n], offset)?;
                    n
                }
            };
            buf = &mut buf[n..];
            offset += n as u64;
        }
        Ok(())
    }
}

fn nsp_segments(
    src: &Arc<dyn NcaInput>,
    total: u64,
    entries: &[ContainerEntry],
    keys: &KeySet,
) -> NxResult<Vec<Segment>> {
    let mut segments = Vec::new();
    for entry in entries.iter().filter(|e| is_nca(&e.name)) {
        // An entry running past the end of the file is refused while
        // planning, before any scratch output exists or a read runs off
        // the end.
        if extent_end(entry.abs_offset, entry.size, total).is_none() {
            return Err(NxError::OverlappingEntries);
        }
        let plan =
            NcaPlainPlan::open(src.clone(), entry.abs_offset, entry.size, &entry.name, keys)?;
        segments.push(Segment {
            abs: entry.abs_offset,
            len: entry.size,
            kind: SegmentKind::Nca {
                name: entry.name.clone(),
                plan: Some(plan),
            },
        });
    }
    Ok(segments)
}

/// A gamecard's root HFS0 and its partitions.
struct XciLayout {
    hfs0_off: u64,
    root: Hfs0,
    /// Root entry, absolute offset and header of each partition.
    partitions: Vec<(Hfs0FileRef, u64, Hfs0)>,
    update: Option<(u64, u64)>,
}

fn xci_layout(src: &dyn NcaInput, total: u64) -> NxResult<XciLayout> {
    let mut field = [0u8; 8];
    src.read_exact_at(&mut field, XCI_HFS0_OFFSET_FIELD)?;
    let hfs0_off = u64::from_le_bytes(field);
    if hfs0_off < XCI_HEADER_SIZE {
        return Err(NxError::InvalidXci);
    }
    let mut reader = BufReader::new(InputReader::new(src, 0, total));
    reader.seek(SeekFrom::Start(hfs0_off))?;
    let root = Hfs0::read(&mut reader)?;
    let partitions: Vec<(Hfs0FileRef, u64, Hfs0)> = xci_root_partitions(&mut reader, &root)?
        .into_iter()
        .map(|(entry, abs, sub)| (entry.clone(), abs, sub))
        .collect();
    let update = partitions
        .iter()
        .find(|(entry, _, sub)| entry.name.eq_ignore_ascii_case("update") && !sub.files.is_empty())
        .map(|(entry, abs, _)| (*abs, entry.size));
    Ok(XciLayout {
        hfs0_off,
        root,
        partitions,
        update,
    })
}

/// Plans an XCI rewrite: the gamecard prefix with the `DXCI` magic and
/// refreshed root-HFS0 hash, the root and partition headers with
/// refreshed entry hashes, and every NCA in every partition. NxEmu
/// only reads the `update` partition to install firmware and skips
/// any update NCA it cannot open, while its system NCAs may need
/// newer keys or layouts than the game itself, so an update NCA that
/// cannot be planned is copied through with a warning instead of
/// failing the conversion. I/O errors stay fatal.
fn xci_segments(
    src: &Arc<dyn NcaInput>,
    total: u64,
    layout: XciLayout,
    keys: &KeySet,
    warnings: &mut Vec<String>,
) -> NxResult<Vec<Segment>> {
    let hfs0_off = layout.hfs0_off;
    let mut root_header = read_at(&**src, hfs0_off, layout.root.data_section_offset - hfs0_off)?;

    let mut segments = Vec::new();
    for (partition, part_abs, sub) in &layout.partitions {
        let mut sub_header = read_at(&**src, *part_abs, sub.data_section_offset - part_abs)?;

        for (i, entry) in sub.files.iter().enumerate() {
            if !is_nca(&entry.name) {
                continue;
            }
            let abs = sub
                .data_section_offset
                .checked_add(entry.data_offset)
                .ok_or(NxError::InvalidXci)?;
            if extent_end(abs, entry.size, total).is_none() {
                return Err(NxError::OverlappingEntries);
            }
            let plan = match NcaPlainPlan::open(src.clone(), abs, entry.size, &entry.name, keys) {
                Err(err)
                    if partition.name.eq_ignore_ascii_case("update")
                        && !matches!(err, NxError::IoError(_)) =>
                {
                    warnings.push(format!(
                        "update partition NCA {} left encrypted: {err}",
                        entry.name
                    ));
                    continue;
                }
                plan => plan?,
            };
            let digest =
                plan.plain_prefix_digest(&**src, abs, u64::from(entry.hashed_region_size))?;
            set_entry_hash(&mut sub_header, i, &digest);
            segments.push(Segment {
                abs,
                len: entry.size,
                kind: SegmentKind::Nca {
                    name: entry.name.clone(),
                    plan: Some(plan),
                },
            });
        }
        segments.push(Segment {
            abs: *part_abs,
            len: sub_header.len() as u64,
            kind: SegmentKind::Bytes(sub_header),
        });
    }

    // Retail hash regions often run past the header they start with (an
    // empty partition's 0x10-byte header under a 0x200 region), into
    // whatever follows: the next partition's header or an NCA. So both
    // hashes are taken over the output once everything they may cover
    // is planned, the gamecard one including the patched root header.
    let view = DecryptPlan::assemble(src.clone(), total, segments, None, Vec::new())?;
    for (index, (partition, part_abs, _)) in layout.partitions.iter().enumerate() {
        let digest = output_digest(&view, *part_abs, u64::from(partition.hashed_region_size))?;
        set_entry_hash(&mut root_header, index, &digest);
    }
    let mut segments = view.segments;
    segments.push(Segment {
        abs: hfs0_off,
        len: root_header.len() as u64,
        kind: SegmentKind::Bytes(root_header),
    });
    let view = DecryptPlan::assemble(src.clone(), total, segments, None, Vec::new())?;

    // Only the gamecard header changes; the rest of the prefix, whose
    // length comes from the file, is copied through.
    let mut prefix = read_at(&**src, 0, XCI_HEADER_SIZE)?;
    prefix[XCI_HEAD_MAGIC_OFFSET as usize..XCI_HEAD_MAGIC_OFFSET as usize + 4]
        .copy_from_slice(&DXCI_MAGIC);
    let hashed = u64_le(&prefix, XCI_ROOT_HEADER_SIZE_OFFSET);
    let root_hash = output_digest(&view, hfs0_off, hashed)?;
    prefix[XCI_ROOT_HEADER_HASH_OFFSET..XCI_ROOT_HEADER_HASH_OFFSET + 32]
        .copy_from_slice(&root_hash);

    let mut segments = view.segments;
    segments.push(Segment {
        abs: 0,
        len: XCI_HEADER_SIZE,
        kind: SegmentKind::Bytes(prefix),
    });
    Ok(segments)
}

/// The SHA-256 of the `len` output bytes at `abs`. Streams in
/// fixed-size chunks because `len` comes from the untrusted XCI headers.
fn output_digest(view: &DecryptPlan, abs: u64, len: u64) -> NxResult<[u8; 32]> {
    let end = extent_end(abs, len, view.total).ok_or(NxError::InvalidXci)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; (CHUNK as u64).min(len) as usize];
    let mut pos = abs;
    while pos < end {
        let take = (CHUNK as u64).min(end - pos) as usize;
        view.read_exact_at(&mut buf[..take], pos)?;
        hasher.update(&buf[..take]);
        pos += take as u64;
    }
    Ok(hasher.finalize().into())
}

fn read_at(src: &dyn NcaInput, abs: u64, len: u64) -> NxResult<Vec<u8>> {
    let mut buf = vec![0u8; len as usize];
    src.read_exact_at(&mut buf, abs)?;
    Ok(buf)
}

/// Stores a SHA-256 digest in HFS0 entry `index` of `header`.
fn set_entry_hash(header: &mut [u8], index: usize, digest: &[u8; 32]) {
    let at = HFS0_HEADER_SIZE + index * HFS0_ENTRY_SIZE + HFS0_ENTRY_HASH_OFFSET;
    header[at..at + 32].copy_from_slice(digest);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nintendo::nx::constants::NCA_HEADER_SIZE;
    use crate::nintendo::nx::crypto::aes_ctr::apply_ctr;
    use crate::nintendo::nx::crypto::aes_xts::decrypt_nca_header;
    use crate::nintendo::nx::models::cnmt::CNMT_CONTENT_TYPE_PROGRAM;
    use crate::nintendo::nx::models::hfs0::hash_first_chunk;
    use crate::nintendo::nx::test_fixtures::{
        TEST_BODY_KEY, TEST_HEADER_KEY, WarnRecorder, build_meta_nca,
        build_synthetic_nca_with_rights_id, build_test_nsp, build_test_xci,
        build_test_xci_partitions, synthetic_keyset,
    };
    use crate::util::NoProgress;
    use tempfile::TempDir;

    fn write_temp(dir: &TempDir, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.path().join(name);
        File::create(&path).unwrap().write_all(bytes).unwrap();
        path
    }

    fn expected_plain_meta_nca(dir: &TempDir, encrypted: &[u8]) -> Vec<u8> {
        let file = Arc::new(File::open(write_temp(dir, "x.nca", encrypted)).unwrap());
        let plan = NcaPlainPlan::open(
            file.clone(),
            0,
            encrypted.len() as u64,
            "x.nca",
            &synthetic_keyset(),
        )
        .unwrap();
        let mut out = Vec::new();
        plan.write_plain(&file, 0, &mut out, &NoProgress, None)
            .unwrap();
        out
    }

    #[test]
    fn nsp_rewrites_ncas_in_place_and_keeps_other_files() {
        let nca = build_meta_nca(
            0x0100_0000_0000_1000,
            1,
            CNMT_CONTENT_TYPE_PROGRAM,
            &[[0xAB; 16]],
        );
        let tik = vec![0x5Au8; 0x2C0];
        let nsp = build_test_nsp(&[
            (
                "0000000000000000000000000000000a.cnmt.nca".into(),
                nca.clone(),
            ),
            ("title.tik".into(), tik.clone()),
        ]);
        let dir = TempDir::new().unwrap();
        let input = write_temp(&dir, "game.nsp", &nsp);
        let output = dir.path().join("game.dnsp");

        decrypt_container(&input, &output, &synthetic_keyset(), &NoProgress, None).unwrap();

        let out = std::fs::read(&output).unwrap();
        assert_eq!(out.len(), nsp.len());
        let nca_start = nsp.len() - tik.len() - nca.len();
        assert_eq!(&out[..nca_start], &nsp[..nca_start]);
        assert_eq!(
            &out[nca_start..nca_start + nca.len()],
            expected_plain_meta_nca(&dir, &nca)
        );
        assert_eq!(&out[nca_start + nca.len()..], tik.as_slice());

        let mut header = [0u8; NCA_HEADER_SIZE];
        header.copy_from_slice(&nca[..NCA_HEADER_SIZE]);
        decrypt_nca_header(&mut header, &TEST_HEADER_KEY).unwrap();
        let plain = &out[nca_start..nca_start + NCA_HEADER_SIZE];
        assert_eq!(&plain[0x200..0x204], b"DNCA");
        assert_eq!(&plain[0x204..0x280], &header[0x204..0x280]);

        // Independent oracle for the section body: decrypt it straight
        // from the input with the fixture's body key and its counter
        // (both CTR halves zero, section starting at 0x4000), rather
        // than trusting the planner with itself.
        let mut section = nca[0x4000..].to_vec();
        let mut counter = [0u8; 16];
        counter[8..].copy_from_slice(&(0x4000u64 / 16).to_be_bytes());
        apply_ctr(&TEST_BODY_KEY, &counter, &mut section).unwrap();
        assert_eq!(
            &out[nca_start + 0x4000..nca_start + nca.len()],
            &section[..]
        );
    }

    #[test]
    fn nsp_planning_rejects_an_nca_entry_running_past_eof() {
        let nca = build_meta_nca(
            0x0100_0000_0000_3000,
            1,
            CNMT_CONTENT_TYPE_PROGRAM,
            &[[0xEE; 16]],
        );
        let nsp = build_test_nsp(&[("0000000000000000000000000000000c.cnmt.nca".into(), nca)]);
        let dir = TempDir::new().unwrap();
        // The NCA is the only entry, so dropping the last byte leaves its
        // offset + size one past the end of the file.
        let input = write_temp(&dir, "cut.nsp", &nsp[..nsp.len() - 1]);

        let err = match plan_decrypt(&input, &synthetic_keyset()) {
            Err(err) => err,
            Ok(_) => panic!("planning must reject an NCA entry past the end of the file"),
        };
        assert!(matches!(err, NxError::OverlappingEntries));
    }

    #[test]
    fn xci_planning_rejects_an_nca_entry_running_past_eof() {
        let nca = build_meta_nca(
            0x0100_0000_0000_3000,
            1,
            CNMT_CONTENT_TYPE_PROGRAM,
            &[[0xEE; 16]],
        );
        let xci = build_test_xci(&[("0000000000000000000000000000000c.cnmt.nca".into(), nca)]);
        let dir = TempDir::new().unwrap();
        // The secure NCA is the last payload, so dropping the last byte
        // leaves its offset + size one past the end of the file.
        let input = write_temp(&dir, "cut.xci", &xci[..xci.len() - 1]);

        let err = match plan_decrypt(&input, &synthetic_keyset()) {
            Err(err) => err,
            Ok(_) => panic!("planning must reject an NCA entry past the end of the file"),
        };
        assert!(matches!(err, NxError::OverlappingEntries));
    }

    #[test]
    fn xci_patches_magic_and_refreshes_hfs0_hashes() {
        let nca = build_meta_nca(
            0x0100_0000_0000_2000,
            3,
            CNMT_CONTENT_TYPE_PROGRAM,
            &[[0xCD; 16]],
        );
        let xci = build_test_xci(&[(
            "0000000000000000000000000000000b.cnmt.nca".into(),
            nca.clone(),
        )]);
        let dir = TempDir::new().unwrap();
        let input = write_temp(&dir, "game.xci", &xci);
        let output = dir.path().join("game.dxci");

        decrypt_container(&input, &output, &synthetic_keyset(), &NoProgress, None).unwrap();

        let out = std::fs::read(&output).unwrap();
        assert_eq!(out.len(), xci.len());
        assert_eq!(&out[0x100..0x104], b"DXCI");

        let hfs0_off = u64_le(&out, 0x130) as usize;
        let root_size = u64_le(&out, 0x138) as usize;
        let root_hash: [u8; 32] = Sha256::digest(&out[hfs0_off..hfs0_off + root_size]).into();
        assert_eq!(&out[0x140..0x160], &root_hash);

        let mut reader = std::io::Cursor::new(&out);
        reader.seek(SeekFrom::Start(hfs0_off as u64)).unwrap();
        let root = Hfs0::read(&mut reader).unwrap();
        let secure = root.files.iter().find(|f| f.name == "secure").unwrap();
        let part_abs = root.data_section_offset + secure.data_offset;
        reader.seek(SeekFrom::Start(part_abs)).unwrap();
        let sub = Hfs0::read(&mut reader).unwrap();
        let sub_header = &out[part_abs as usize..sub.data_section_offset as usize];
        assert_eq!(
            secure.sha256,
            hash_first_chunk(sub_header, secure.hashed_region_size)
        );

        let entry = &sub.files[0];
        let nca_abs = (sub.data_section_offset + entry.data_offset) as usize;
        let plain = &out[nca_abs..nca_abs + entry.size as usize];
        assert_eq!(plain, expected_plain_meta_nca(&dir, &nca));
        assert_eq!(
            entry.sha256,
            hash_first_chunk(plain, entry.hashed_region_size)
        );

        // Everything outside the patched headers and the NCA is untouched.
        assert_eq!(&out[0x160..hfs0_off], &xci[0x160..hfs0_off]);
        assert_eq!(&out[nca_abs + plain.len()..], &xci[nca_abs + plain.len()..]);
    }

    /// Parses the HFS0 at absolute offset `at` of an XCI image.
    fn hfs0_at(xci: &[u8], at: u64) -> Hfs0 {
        let mut reader = std::io::Cursor::new(xci);
        reader.seek(SeekFrom::Start(at)).unwrap();
        Hfs0::read(&mut reader).unwrap()
    }

    /// Applies `patch` to a `build_test_xci_partitions` image, then
    /// recomputes its root-entry hashes and gamecard root-header hash over
    /// the patched bytes, so the input stays self-consistent.
    fn patch_xci(mut xci: Vec<u8>, patch: impl FnOnce(&mut [u8], &Hfs0)) -> Vec<u8> {
        let hfs0_off = u64_le(&xci, 0x130) as usize;
        let root = hfs0_at(&xci, hfs0_off as u64);
        patch(&mut xci, &root);

        let root = hfs0_at(&xci, hfs0_off as u64);
        for (i, entry) in root.files.iter().enumerate() {
            let part_abs = (root.data_section_offset + entry.data_offset) as usize;
            let hashed_end = part_abs + entry.hashed_region_size as usize;
            let digest: [u8; 32] = Sha256::digest(&xci[part_abs..hashed_end]).into();
            set_entry_hash(
                &mut xci[hfs0_off..root.data_section_offset as usize],
                i,
                &digest,
            );
        }
        let root_len = u64_le(&xci, 0x138) as usize;
        let root_hash: [u8; 32] = Sha256::digest(&xci[hfs0_off..hfs0_off + root_len]).into();
        xci[0x140..0x160].copy_from_slice(&root_hash);
        xci
    }

    /// Checks a decrypted XCI against its input: same size, `DXCI` magic,
    /// plaintext NCAs, and every gamecard, root and file hash equal to the
    /// SHA-256 of the output bytes it covers.
    fn assert_decrypted_xci(xci: &[u8], out: &[u8]) {
        assert_eq!(out.len(), xci.len());
        assert_eq!(&out[0x100..0x104], b"DXCI");

        let hfs0_off = u64_le(out, 0x130) as usize;
        let root_len = u64_le(out, 0x138) as usize;
        let root_hash: [u8; 32] = Sha256::digest(&out[hfs0_off..hfs0_off + root_len]).into();
        assert_eq!(&out[0x140..0x160], &root_hash);

        let root = hfs0_at(out, hfs0_off as u64);
        for entry in &root.files {
            let part_abs = (root.data_section_offset + entry.data_offset) as usize;
            let hashed_end = part_abs + entry.hashed_region_size as usize;
            let digest: [u8; 32] = Sha256::digest(&out[part_abs..hashed_end]).into();
            assert_eq!(entry.sha256, digest, "root entry {}", entry.name);

            let sub = hfs0_at(out, part_abs as u64);
            for file in &sub.files {
                let abs = (sub.data_section_offset + file.data_offset) as usize;
                let plain = &out[abs..abs + file.size as usize];
                assert_eq!(
                    file.sha256,
                    hash_first_chunk(plain, file.hashed_region_size),
                    "file {}",
                    file.name
                );
                if is_nca(&file.name) {
                    assert_eq!(&plain[0x200..0x204], b"DNCA");
                }
            }
        }
    }

    /// The empty `normal` partition gets a 0x10-byte HFS0 header while its
    /// root entry still hashes the 0x200 bytes after it, and the gamecard
    /// root-header size runs past the root HFS0 header through the
    /// rewritten secure partition header.
    #[test]
    fn xci_with_short_empty_partition_header_decrypts() {
        let nca = build_meta_nca(
            0x0100_0000_0000_6000,
            1,
            CNMT_CONTENT_TYPE_PROGRAM,
            &[[0xC1; 16]],
        );
        let xci = build_test_xci_partitions(&[(
            "secure",
            &[("0000000000000000000000000000000f.cnmt.nca".into(), nca)],
        )]);
        let xci = patch_xci(xci, |xci, root| {
            let normal = root.files.iter().find(|f| f.name == "normal").unwrap();
            let normal_abs = (root.data_section_offset + normal.data_offset) as usize;
            xci[normal_abs + 8..normal_abs + 12].copy_from_slice(&0u32.to_le_bytes());
            let secure = root.files.iter().find(|f| f.name == "secure").unwrap();
            let sec_abs = root.data_section_offset + secure.data_offset;
            let sec_end = hfs0_at(xci, sec_abs).data_section_offset;
            let hashed = sec_end - u64_le(xci, 0x130);
            xci[0x138..0x140].copy_from_slice(&hashed.to_le_bytes());
        });
        let dir = TempDir::new().unwrap();
        let input = write_temp(&dir, "game.xci", &xci);
        let output = dir.path().join("game.dxci");

        decrypt_container(&input, &output, &synthetic_keyset(), &NoProgress, None).unwrap();

        assert_decrypted_xci(&xci, &std::fs::read(&output).unwrap());
    }

    /// Root entry hash regions running into bytes decryption rewrites:
    /// the empty `normal` partition's region runs on through the secure
    /// partition header, and the secure one into the plaintext NCA.
    #[test]
    fn xci_hash_regions_running_into_rewritten_bytes_cover_the_output() {
        let nca = build_meta_nca(
            0x0100_0000_0000_7000,
            1,
            CNMT_CONTENT_TYPE_PROGRAM,
            &[[0xC2; 16]],
        );
        let xci = build_test_xci_partitions(&[(
            "secure",
            &[("0000000000000000000000000000000f.cnmt.nca".into(), nca)],
        )]);
        let xci = patch_xci(xci, |xci, root| {
            let part = |name: &str| {
                let i = root.files.iter().position(|f| f.name == name).unwrap();
                (i, root.data_section_offset + root.files[i].data_offset)
            };
            let set_hashed = |xci: &mut [u8], i: usize, len: u64| {
                let at =
                    u64_le(xci, 0x130) as usize + HFS0_HEADER_SIZE + i * HFS0_ENTRY_SIZE + 0x14;
                xci[at..at + 4].copy_from_slice(&(len as u32).to_le_bytes());
            };
            let (normal, normal_abs) = part("normal");
            let (secure, sec_abs) = part("secure");
            let sec_end = hfs0_at(xci, sec_abs).data_section_offset;
            set_hashed(xci, normal, sec_end - normal_abs);
            set_hashed(xci, secure, sec_end - sec_abs + 0x400);
        });
        let dir = TempDir::new().unwrap();
        let input = write_temp(&dir, "game.xci", &xci);
        let output = dir.path().join("game.dxci");

        decrypt_container(&input, &output, &synthetic_keyset(), &NoProgress, None).unwrap();

        assert_decrypted_xci(&xci, &std::fs::read(&output).unwrap());
    }

    #[test]
    fn xci_hash_region_past_end_of_file_is_rejected() {
        let nca = build_meta_nca(
            0x0100_0000_0000_8000,
            1,
            CNMT_CONTENT_TYPE_PROGRAM,
            &[[0xC3; 16]],
        );
        let xci = build_test_xci_partitions(&[(
            "secure",
            &[("0000000000000000000000000000000f.cnmt.nca".into(), nca)],
        )]);
        let past_eof = xci.len() as u64 + 1;
        let hfs0_off = u64_le(&xci, 0x130);
        let root = hfs0_at(&xci, hfs0_off);
        let i = root.files.iter().position(|f| f.name == "secure").unwrap();
        let sec_abs = root.data_section_offset + root.files[i].data_offset;

        // The gamecard root-header region, then the secure root entry's
        // region, ends one byte past the end of the file.
        let mut gamecard = xci.clone();
        gamecard[0x138..0x140].copy_from_slice(&(past_eof - hfs0_off).to_le_bytes());
        let mut entry = xci;
        let at = hfs0_off as usize + HFS0_HEADER_SIZE + i * HFS0_ENTRY_SIZE + 0x14;
        entry[at..at + 4].copy_from_slice(&((past_eof - sec_abs) as u32).to_le_bytes());

        let dir = TempDir::new().unwrap();
        for (name, image) in [("gamecard.xci", gamecard), ("entry.xci", entry)] {
            let input = write_temp(&dir, name, &image);
            let err = match plan_decrypt(&input, &synthetic_keyset()) {
                Err(err) => err,
                Ok(_) => panic!("{name}: planning must reject a hash region past the end"),
            };
            assert!(matches!(err, NxError::InvalidXci), "{name}: {err}");
        }
    }

    /// XCI whose update partition holds a rights-protected NCA with no
    /// bundled ticket and whose secure partition holds a decryptable
    /// meta NCA.
    fn build_xci_with_unplannable_update() -> Vec<u8> {
        let update_nca = build_synthetic_nca_with_rights_id(&[0x77; 0x200], [0xEE; 16]);
        let secure_nca = build_meta_nca(
            0x0100_0000_0000_4000,
            1,
            CNMT_CONTENT_TYPE_PROGRAM,
            &[[0xF1; 16]],
        );
        build_test_xci_partitions(&[
            (
                "update",
                &[(
                    "0000000000000000000000000000000c.nca".into(),
                    update_nca.clone(),
                )],
            ),
            (
                "secure",
                &[(
                    "0000000000000000000000000000000d.cnmt.nca".into(),
                    secure_nca.clone(),
                )],
            ),
        ])
    }

    /// An update NCA that cannot be planned (rights-protected with no
    /// bundled ticket) is copied through encrypted with a warning,
    /// while the secure NCA is still decrypted.
    #[test]
    fn xci_copies_unplannable_update_nca_through_with_warning() {
        let update_nca = build_synthetic_nca_with_rights_id(&[0x77; 0x200], [0xEE; 16]);
        let xci = build_xci_with_unplannable_update();
        let dir = TempDir::new().unwrap();
        let input = write_temp(&dir, "game.xci", &xci);
        let output = dir.path().join("game.dxci");

        let recorder = WarnRecorder::default();
        decrypt_container(&input, &output, &synthetic_keyset(), &recorder, None).unwrap();

        let out = std::fs::read(&output).unwrap();
        assert_eq!(out.len(), xci.len());

        let mut reader = std::io::Cursor::new(&out);
        let hfs0_off = u64_le(&out, 0x130) as usize;
        reader.seek(SeekFrom::Start(hfs0_off as u64)).unwrap();
        let root = Hfs0::read(&mut reader).unwrap();

        let update = root.files.iter().find(|f| f.name == "update").unwrap();
        let upd_abs = root.data_section_offset + update.data_offset;
        reader.seek(SeekFrom::Start(upd_abs)).unwrap();
        let upd = Hfs0::read(&mut reader).unwrap();
        let upd_end =
            (upd.data_section_offset + upd.files[0].data_offset + upd.files[0].size) as usize;
        // Partition header (entry hash untouched) and NCA bytes are
        // copied through verbatim.
        assert_eq!(
            &out[upd_abs as usize..upd_end],
            &xci[upd_abs as usize..upd_end]
        );
        assert_eq!(upd.files[0].size as usize, update_nca.len());
        let upd_nca_abs = (upd.data_section_offset + upd.files[0].data_offset) as usize;
        assert_eq!(
            &out[upd_nca_abs..upd_nca_abs + update_nca.len()],
            update_nca.as_slice()
        );

        let secure = root.files.iter().find(|f| f.name == "secure").unwrap();
        let sec_abs = root.data_section_offset + secure.data_offset;
        reader.seek(SeekFrom::Start(sec_abs)).unwrap();
        let sec = Hfs0::read(&mut reader).unwrap();
        let sec_nca_abs = (sec.data_section_offset + sec.files[0].data_offset) as usize + 0x200;
        assert_eq!(&out[sec_nca_abs..sec_nca_abs + 4], b"DNCA");

        let warnings = recorder.warnings.lock().expect("warning lock");
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("update partition NCA") && w.contains(".nca")),
            "{warnings:?}"
        );
    }

    /// `nx info` labels our own output decrypted: the DNSP once every
    /// NCA is plaintext, and the DXCI even though its update NCA stayed
    /// encrypted.
    #[test]
    fn info_reports_decrypted_output() {
        use crate::nintendo::nx::info::read_info;
        let dir = TempDir::new().unwrap();
        let nca = build_meta_nca(
            0x0100_0000_0000_5000,
            1,
            CNMT_CONTENT_TYPE_PROGRAM,
            &[[0xA5; 16]],
        );
        let nsp = build_test_nsp(&[("0000000000000000000000000000000e.nca".into(), nca)]);
        let nsp = write_temp(&dir, "game.nsp", &nsp);
        let dnsp = dir.path().join("game.dnsp");
        decrypt_container(&nsp, &dnsp, &synthetic_keyset(), &NoProgress, None).unwrap();
        let xci = write_temp(&dir, "game.xci", &build_xci_with_unplannable_update());
        let dxci = dir.path().join("game.dxci");
        decrypt_container(&xci, &dxci, &synthetic_keyset(), &NoProgress, None).unwrap();

        assert!(!read_info(&nsp, None, &[]).unwrap().is_decrypted);
        assert!(read_info(&dnsp, None, &[]).unwrap().is_decrypted);
        assert!(!read_info(&xci, None, &[]).unwrap().is_decrypted);
        assert!(read_info(&dxci, None, &[]).unwrap().is_decrypted);
    }

    /// The async wrapper must replay the update-partition warning on
    /// the outer reporter; the GUI/runner only sees that one.
    #[tokio::test]
    async fn async_decrypt_replays_update_warning() {
        let xci = build_xci_with_unplannable_update();
        let dir = TempDir::new().unwrap();
        let input = write_temp(&dir, "game.xci", &xci);
        let output = dir.path().join("game.dxci");

        let recorder = WarnRecorder::default();
        decrypt_container_async(
            input.clone(),
            output.clone(),
            synthetic_keyset(),
            &recorder,
            CancelToken::new(),
        )
        .await
        .unwrap();

        let warnings = recorder.warnings.lock().expect("warning lock");
        assert!(
            warnings.iter().any(|w| w.contains("update partition NCA")),
            "{warnings:?}"
        );
    }

    /// A plaintext NCA as other tools emit it: the XTS-decrypted
    /// header as is (`NCA3` magic, FS headers still claiming CTR) over
    /// decrypted sections. Only the header rewrite is left to do, and
    /// no key is needed for it.
    #[test]
    fn plaintext_nca3_gets_only_its_header_rewritten() {
        let nca = build_meta_nca(
            0x0100_0000_0000_3000,
            1,
            CNMT_CONTENT_TYPE_PROGRAM,
            &[[0xEF; 16]],
        );
        let dir = TempDir::new().unwrap();
        let expected = expected_plain_meta_nca(&dir, &nca);
        let mut plaintext = expected.clone();
        let mut header = [0u8; NCA_HEADER_SIZE];
        header.copy_from_slice(&nca[..NCA_HEADER_SIZE]);
        decrypt_nca_header(&mut header, &TEST_HEADER_KEY).unwrap();
        plaintext[..NCA_HEADER_SIZE].copy_from_slice(&header);
        assert_eq!(&plaintext[0x200..0x204], b"NCA3");

        let file = Arc::new(File::open(write_temp(&dir, "h.nca", &plaintext)).unwrap());
        let plan = NcaPlainPlan::open(
            file.clone(),
            0,
            plaintext.len() as u64,
            "h.nca",
            &KeySet::default(),
        )
        .unwrap();
        let mut out = Vec::new();
        plan.write_plain(&file, 0, &mut out, &NoProgress, None)
            .unwrap();
        assert_eq!(out, expected);
    }

    #[test]
    fn compressed_input_is_rejected() {
        let dir = TempDir::new().unwrap();
        let input = write_temp(&dir, "game.nsz", &build_test_nsp(&[]));
        let err = decrypt_container(
            &input,
            &dir.path().join("game.dnsp"),
            &synthetic_keyset(),
            &NoProgress,
            None,
        )
        .unwrap_err();
        assert!(matches!(err, NxError::CompressedInputUnsupported(_)));
    }

    /// An NSZ renamed to .nsp passes the extension gate; its .ncz
    /// entries must still be rejected instead of copied through.
    #[test]
    fn ncz_entry_is_rejected() {
        let nsp = build_test_nsp(&[("data.ncz".into(), vec![0xAB; 0x200])]);
        let dir = TempDir::new().unwrap();
        let input = write_temp(&dir, "game.nsp", &nsp);
        let err = decrypt_container(
            &input,
            &dir.path().join("game.dnsp"),
            &synthetic_keyset(),
            &NoProgress,
            None,
        )
        .unwrap_err();
        assert!(matches!(err, NxError::CompressedInputUnsupported(path) if path == input));
    }
}
