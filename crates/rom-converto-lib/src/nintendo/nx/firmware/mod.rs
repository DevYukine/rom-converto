//! NxEmu firmware decryption: firmware dump folder or .zip to a firmware .dnsp.
//!
//! A firmware dump is a flat set of `<id>.nca` and `<id>.cnmt.nca` files.
//! NxEmu installs firmware from a `.dnsp`: a PFS0 holding every NCA under
//! its original name, each rewritten as a plaintext `DNCA` (see
//! [`crate::nintendo::nx::decrypt`]). A dump counts as firmware when it
//! holds the SystemUpdate meta (`0100000000000816`) and the SystemVersion
//! data title (`0100000000000809`), whose RomFS `file` carries the version.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::nintendo::nx::constants::{DNCA_MAGIC, NCA_HEADER_SIZE};
use crate::nintendo::nx::crypto::aes_xts::decrypt_nca_header;
use crate::nintendo::nx::decrypt::nca::NcaPlainPlan;
use crate::nintendo::nx::error::{NxError, NxResult};
use crate::nintendo::nx::keys::KeySet;
use crate::nintendo::nx::models::nca::{
    CONTENT_TYPE_DATA, CONTENT_TYPE_META, FS_TYPE_ROMFS, NcaHeader,
};
use crate::nintendo::nx::models::pfs0::{Pfs0, Pfs0LayoutHints, build_header};
use crate::nintendo::nx::romfs::RomfsReader;
use crate::nintendo::nx::walker::{NcaWalker, is_plaintext_header};
use crate::util::archive::list_members;
use crate::util::fs::{collect_files_with_exts, has_ext, is_os_junk_dir, is_os_junk_file};
use crate::util::pread::file_read_exact_at;
use crate::util::{
    AtomicProgress, CancelToken, Cancelled, DEFAULT_SPACE_HEADROOM, NoProgress, ProgressReporter,
    TempSpaceShortfall, available_space, format_bytes, run_scratch_write, space_shortfall,
    spawn_blocking_with_progress,
};

const SYSTEM_UPDATE_TITLE: u64 = 0x0100_0000_0000_0816;
const SYSTEM_VERSION_TITLE: u64 = 0x0100_0000_0000_0809;
/// NxEmu reads the SystemVersion `file` as one struct of this size.
const SYSTEM_VERSION_SIZE: usize = 0x100;
/// The NUL-padded display version inside the SystemVersion `file`.
const DISPLAY_VERSION: std::ops::Range<usize> = 0x68..0x80;
/// The SystemVersion RomFS holds one 0x100-byte file; anything past this
/// is not a SystemVersion title and is not read into memory.
const MAX_VERSION_ROMFS: u64 = 1 << 20;
/// The SystemVersion NCA is under 100 KiB, so a bigger one is refused
/// before it is inflated.
const MAX_VERSION_NCA: u64 = 16 << 20;
const INFLATE_CHUNK: usize = 1 << 20;

/// Version and content counts of a Switch firmware dump.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct NxFirmwareInfo {
    /// Display version from the SystemVersion title, such as `23.0.1`.
    pub version: String,
    pub major: u8,
    pub minor: u8,
    pub micro: u8,
    pub nca_count: u32,
    /// Meta NCAs, one per title.
    pub title_count: u32,
    /// True when every NCA carries the `DNCA` magic NxEmu installs from.
    pub decrypted: bool,
}

/// The NCAs of a firmware folder or zip, listed by name and size
/// without reading them.
pub(crate) struct FirmwareListing {
    input: PathBuf,
    /// Sorted by name.
    ncas: Vec<ListedNca>,
}

impl FirmwareListing {
    /// Returns the summed size of the listed NCAs.
    pub(crate) fn nca_bytes(&self) -> u64 {
        self.ncas
            .iter()
            .fold(0, |sum, nca| sum.saturating_add(nca.size))
    }
}

struct ListedNca {
    /// Basename, kept as the entry name in the output.
    name: String,
    size: u64,
    origin: Origin,
}

enum Origin {
    Ready(NcaData),
    /// A zip member, read through the zip until it is resolved.
    Member(String),
}

/// Where a readable NCA's bytes are.
#[derive(Clone)]
enum NcaData {
    /// A loose file, opened only while it is read so a dump of hundreds
    /// of NCAs never holds more than one descriptor for them.
    Path(PathBuf),
    /// An offset into a file every NCA of the dump shares: the zip, the
    /// inflate scratch, or a `.dnsp`.
    Shared(Arc<File>, u64),
}

impl NcaData {
    fn open(&self) -> io::Result<(Arc<File>, u64)> {
        match self {
            Self::Path(path) => Ok((Arc::new(File::open(path)?), 0)),
            Self::Shared(file, offset) => Ok((file.clone(), *offset)),
        }
    }
}

/// Lists the NCAs of the firmware folder or `.zip` at `input` without
/// reading them: recursive in a folder, skipping OS junk files and
/// archive junk such as `__MACOSX` copies.
///
/// # Errors
/// Fails with [`NxError::NotFirmware`] when `input` is neither a folder
/// nor a `.zip` or holds no NCA, [`NxError::InvalidFirmwareNcaName`] for
/// an NCA not named as in a dump (32 hex digits, optionally `.cnmt`, then
/// `.nca`), [`NxError::DuplicateEntryName`] for two NCAs whose names
/// differ at most in case, [`NxError::Cancelled`] when `cancel` fires,
/// or on I/O and zip errors.
pub(crate) fn list_firmware(input: &Path, cancel: &CancelToken) -> NxResult<FirmwareListing> {
    let mut ncas = if input.is_dir() {
        let paths = collect_files_with_exts(input, &["nca"], None, cancel).map_err(|err| {
            if cancel.is_cancelled() {
                NxError::from(Cancelled)
            } else {
                err.into()
            }
        })?;
        paths
            .into_iter()
            .map(|path| {
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                Ok(ListedNca {
                    name,
                    size: path.metadata()?.len(),
                    origin: Origin::Ready(NcaData::Path(path)),
                })
            })
            .collect::<NxResult<Vec<_>>>()?
    } else if has_ext(input, "zip") {
        let members = list_members(input).map_err(io::Error::other)?;
        let mut ncas = Vec::new();
        for member in members {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            if !has_ext(Path::new(&member.name), "nca") {
                continue;
            }
            ncas.push(ListedNca {
                name: zip_basename(&member.name).to_string(),
                size: member.size,
                origin: Origin::Member(member.name),
            });
        }
        ncas
    } else {
        return Err(NxError::NotFirmware(input.to_path_buf()));
    };
    if ncas.is_empty() {
        return Err(NxError::NotFirmware(input.to_path_buf()));
    }

    ncas.sort_by(|a, b| a.name.cmp(&b.name));
    let mut seen = HashSet::with_capacity(ncas.len());
    for nca in &ncas {
        if !is_dump_name(&nca.name) {
            return Err(NxError::InvalidFirmwareNcaName(nca.name.clone()));
        }
        if !seen.insert(nca.name.to_ascii_lowercase()) {
            return Err(NxError::DuplicateEntryName(PathBuf::from(&nca.name)));
        }
    }
    Ok(FirmwareListing {
        input: input.to_path_buf(),
        ncas,
    })
}

/// True for `<32 hex digits>.nca` and `<32 hex digits>.cnmt.nca`, in
/// any case.
fn is_dump_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower
        .strip_suffix(".nca")
        .map(|id| id.strip_suffix(".cnmt").unwrap_or(id))
        .is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn zip_basename(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

/// True when the top level of `path` holds a regular file
/// [`is_firmware_nca`] names.
pub fn is_firmware_dir(path: &Path) -> bool {
    std::fs::read_dir(path).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_file())
                && entry.file_name().to_str().is_some_and(is_firmware_nca)
        })
    })
}

/// True for the file name of a non-junk `.nca`.
pub fn is_firmware_nca(name: &str) -> bool {
    has_ext(Path::new(name), "nca") && !is_os_junk_file(name)
}

/// The first non-junk folder by name directly below `path` that passes
/// [`is_firmware_dir`], as in a dump whose NCAs sit one level down. Only
/// the listings are read and links are not followed.
pub fn nested_firmware_dir(path: &Path) -> Option<PathBuf> {
    std::fs::read_dir(path)
        .ok()?
        .flatten()
        .filter(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_dir())
                && entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| !is_os_junk_dir(name))
        })
        .map(|entry| entry.path())
        .filter(|dir| is_firmware_dir(dir))
        .min()
}

/// True when `path` is a `.zip` holding a non-junk `.nca` member.
pub fn is_firmware_zip(path: &Path) -> bool {
    has_ext(path, "zip")
        && list_members(path).is_ok_and(|members| {
            members
                .iter()
                .any(|member| has_ext(Path::new(&member.name), "nca"))
        })
}

/// The NCAs of a firmware `.dnsp` (or any PFS0).
fn pfs0_listing(input: &Path) -> NxResult<FirmwareListing> {
    let file = Arc::new(File::open(input)?);
    let len = file.metadata()?.len();
    let pfs0 = Pfs0::read(&mut BufReader::new(&*file))?;
    let data_start = pfs0.data_section_offset;
    let ncas = pfs0
        .files
        .into_iter()
        .filter(|entry| has_ext(Path::new(&entry.name), "nca"))
        .map(|entry| {
            let start = data_start
                .checked_add(entry.data_offset)
                .filter(|start| start.checked_add(entry.size).is_some_and(|end| end <= len))
                .ok_or(NxError::OverlappingEntries)?;
            Ok(ListedNca {
                name: entry.name,
                size: entry.size,
                origin: Origin::Ready(NcaData::Shared(file.clone(), start)),
            })
        })
        .collect::<NxResult<Vec<_>>>()?;
    Ok(FirmwareListing {
        input: input.to_path_buf(),
        ncas,
    })
}

/// A dump whose NCA headers show it is firmware.
struct Dump {
    input: PathBuf,
    ncas: Vec<ListedNca>,
    /// Index of the SystemVersion NCA in `ncas`.
    version: usize,
    title_count: u32,
    decrypted: bool,
    zip: Option<ZipNcas>,
    /// Summed declared size of the compressed zip members.
    inflate_bytes: u64,
}

impl Dump {
    /// Reads every NCA header and checks the dump is firmware. Headers
    /// need only the header key and a zip member's header is streamed, so
    /// a dump that is not firmware fails before any member is inflated or
    /// any key-area key is needed.
    fn open(listing: FirmwareListing, keys: &KeySet, cancel: &CancelToken) -> NxResult<Self> {
        let FirmwareListing { input, ncas } = listing;
        let mut zip = None;
        let mut inflate_bytes = 0u64;
        let mut update_meta = false;
        let mut version = None;
        let mut title_count = 0;
        let mut decrypted = true;
        for (index, nca) in ncas.iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            if nca.size < NCA_HEADER_SIZE as u64 {
                return Err(NxError::NcaTruncated(nca.name.clone()));
            }
            let mut raw = [0u8; NCA_HEADER_SIZE];
            match &nca.origin {
                Origin::Ready(data) => {
                    let (file, offset) = data.open()?;
                    file_read_exact_at(&file, &mut raw, offset)?;
                }
                Origin::Member(member) => {
                    if opened_zip(&mut zip, &input)?.read_head(member, &mut raw)? {
                        inflate_bytes = inflate_bytes.saturating_add(nca.size);
                    }
                }
            }
            decrypted &= raw[0x200..0x204] == DNCA_MAGIC;
            if !is_plaintext_header(&raw) {
                decrypt_nca_header(&mut raw, keys.header_key()?)?;
            }
            let header = NcaHeader::parse(&raw)?;
            match (header.content_type, header.title_id) {
                (CONTENT_TYPE_META, title) => {
                    title_count += 1;
                    update_meta |= title == SYSTEM_UPDATE_TITLE;
                }
                (CONTENT_TYPE_DATA, SYSTEM_VERSION_TITLE) if version.is_none() => {
                    version = Some(index);
                }
                _ => {}
            }
        }
        let Some(version) = version.filter(|_| update_meta) else {
            return Err(NxError::NotFirmware(input));
        };
        let nca = &ncas[version];
        if nca.size > MAX_VERSION_NCA {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("SystemVersion NCA {} is larger than 16 MiB", nca.name),
            )
            .into());
        }
        Ok(Self {
            input,
            ncas,
            version,
            title_count,
            decrypted,
            zip,
            inflate_bytes,
        })
    }

    /// Makes NCA `index` readable: a stored zip member is read in place
    /// and a compressed one is inflated into the dump's scratch file.
    fn resolve(
        &mut self,
        index: usize,
        progress: &dyn ProgressReporter,
        cancel: &CancelToken,
    ) -> NxResult<NcaData> {
        let nca = &self.ncas[index];
        match &nca.origin {
            Origin::Ready(data) => Ok(data.clone()),
            Origin::Member(member) => {
                opened_zip(&mut self.zip, &self.input)?.resolve(member, nca.size, progress, cancel)
            }
        }
    }

    /// Reads the version from the SystemVersion NCA, readable at `data`.
    fn info(&self, data: &NcaData, keys: &KeySet) -> NxResult<NxFirmwareInfo> {
        let nca = &self.ncas[self.version];
        let (file, offset) = data.open()?;
        let walker = NcaWalker::open(file, offset, nca.size, keys)?;
        let sysver = read_system_version(&walker, &nca.name)?;
        let (major, minor, micro) = (sysver[0], sysver[1], sysver[2]);
        let display = &sysver[DISPLAY_VERSION];
        let end = display
            .iter()
            .position(|b| *b == 0)
            .unwrap_or(display.len());
        let version = if end == 0 {
            format!("{major}.{minor}.{micro}")
        } else {
            String::from_utf8_lossy(&display[..end]).into_owned()
        };
        Ok(NxFirmwareInfo {
            version,
            major,
            minor,
            micro,
            nca_count: self.ncas.len() as u32,
            title_count: self.title_count,
            decrypted: self.decrypted,
        })
    }
}

/// The zip a dump's members are read through, opened on first use.
fn opened_zip<'a>(zip: &'a mut Option<ZipNcas>, input: &Path) -> NxResult<&'a mut ZipNcas> {
    match zip {
        Some(zip) => Ok(zip),
        None => Ok(zip.insert(ZipNcas::open(input)?)),
    }
}

/// Fails when the temp volume cannot hold `bytes` of inflated members
/// plus the usual headroom. Carries the archive layer's
/// [`TempSpaceShortfall`] marker so callers find it in the error chain
/// as they do for a staging shortfall.
fn check_temp_space(input: &Path, bytes: u64) -> NxResult<()> {
    let dir = tempfile::env::temp_dir();
    if let Some(available) = short_of(&dir, bytes) {
        let err = anyhow::Error::new(TempSpaceShortfall).context(format!(
            "not enough space on the temp volume at {} to extract {}: need about {}, only {} free. Point TMPDIR at a larger volume or extract the archive first.",
            dir.display(),
            input.display(),
            format_bytes(bytes.saturating_add(DEFAULT_SPACE_HEADROOM)),
            format_bytes(available)
        ));
        return Err(io::Error::new(io::ErrorKind::StorageFull, err).into());
    }
    Ok(())
}

/// Fails when the volume of `output` cannot hold `bytes` plus the usual
/// headroom. Checked again after inflating: the scratch often shares
/// that volume, and the runner's free-space preflight ran before it
/// held anything.
fn check_output_space(output: &Path, bytes: u64) -> NxResult<()> {
    let dir = output
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let probe = dir.ancestors().find(|p| p.exists()).unwrap_or(dir);
    if let Some(available) = short_of(probe, bytes) {
        let message = format!(
            "not enough free space at {} after extracting the firmware zip: need about {}, only {} available",
            dir.display(),
            format_bytes(bytes.saturating_add(DEFAULT_SPACE_HEADROOM)),
            format_bytes(available)
        );
        return Err(io::Error::new(io::ErrorKind::StorageFull, message).into());
    }
    Ok(())
}

/// The free bytes at `dir` when they cannot hold `bytes` plus the usual
/// headroom.
fn short_of(dir: &Path, bytes: u64) -> Option<u64> {
    available_space(dir)
        .ok()
        .filter(|&available| space_shortfall(available, bytes, DEFAULT_SPACE_HEADROOM).is_some())
}

/// Reads zip members: headers by streaming, whole NCAs in place when
/// stored and inflated into one anonymous scratch file otherwise.
struct ZipNcas {
    archive: zip::ZipArchive<BufReader<File>>,
    file: Arc<File>,
    len: u64,
    /// The inflate scratch and the offset its next member lands at.
    scratch: Option<(Arc<File>, u64)>,
}

impl ZipNcas {
    fn open(path: &Path) -> NxResult<Self> {
        let file = Arc::new(File::open(path)?);
        let len = file.metadata()?.len();
        let mut archive =
            zip::ZipArchive::new(BufReader::new(File::open(path)?)).map_err(io::Error::from)?;
        // Members sharing data would inflate the same bytes many times over.
        if archive.has_overlapping_files().map_err(io::Error::from)? {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} has members that share compressed data", path.display()),
            )
            .into());
        }
        Ok(Self {
            archive,
            file,
            len,
            scratch: None,
        })
    }

    fn index(&self, member: &str) -> NxResult<usize> {
        self.archive
            .index_for_name(member)
            .ok_or_else(|| bad_member(member, "is missing from the zip"))
    }

    /// Streams the leading `head.len()` bytes of `member` into `head`.
    /// Returns whether the member is compressed.
    fn read_head(&mut self, member: &str, head: &mut [u8]) -> NxResult<bool> {
        let index = self.index(member)?;
        let mut entry = self.archive.by_index(index).map_err(io::Error::from)?;
        entry.read_exact(head)?;
        Ok(entry.compression() != zip::CompressionMethod::Stored)
    }

    fn resolve(
        &mut self,
        member: &str,
        size: u64,
        progress: &dyn ProgressReporter,
        cancel: &CancelToken,
    ) -> NxResult<NcaData> {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        let index = self.index(member)?;
        let entry = self.archive.by_index_raw(index).map_err(io::Error::from)?;
        if entry.encrypted() {
            return Err(bad_member(member, "is encrypted"));
        }
        if entry.compression() == zip::CompressionMethod::Stored {
            let start = entry
                .data_start()
                .ok_or_else(|| bad_member(member, "has no data offset"))?;
            if entry.compressed_size() != size
                || start.checked_add(size).is_none_or(|end| end > self.len)
            {
                return Err(bad_member(
                    member,
                    "declares a size its stored data does not have",
                ));
            }
            return Ok(NcaData::Shared(self.file.clone(), start));
        }
        drop(entry);

        let (scratch, offset) = match &mut self.scratch {
            Some(scratch) => scratch,
            None => self.scratch.insert((Arc::new(tempfile::tempfile()?), 0)),
        };
        let mut reader = self
            .archive
            .by_index(index)
            .map_err(io::Error::from)?
            .take(size.saturating_add(1));
        let mut out = BufWriter::new(&**scratch);
        let mut buf = vec![0u8; INFLATE_CHUNK];
        let mut written = 0u64;
        loop {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err.into()),
            };
            out.write_all(&buf[..n])?;
            written += n as u64;
            progress.inc(n as u64);
        }
        out.flush()?;
        if written != size {
            return Err(bad_member(
                member,
                "inflates to a different size than it declares",
            ));
        }
        let start = *offset;
        *offset += size;
        Ok(NcaData::Shared(scratch.clone(), start))
    }
}

fn bad_member(member: &str, problem: &str) -> NxError {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("zip member {member} {problem}"),
    )
    .into()
}

/// Reads the SystemVersion `file` from the RomFS of the version title;
/// it is at least [`SYSTEM_VERSION_SIZE`] long.
fn read_system_version(walker: &NcaWalker, name: &str) -> NxResult<Vec<u8>> {
    let section = walker
        .sections
        .iter()
        .find(|section| walker.header.fs_headers[section.index].fs_type == FS_TYPE_ROMFS)
        .ok_or(NxError::InvalidRomfs("SystemVersion title holds no RomFS"))?;
    let fs = &walker.header.fs_headers[section.index];
    let outside = NxError::InvalidDataLayer {
        nca: name.to_string(),
        section: section.index,
    };
    let (Some(start), Some(size)) = (fs.hash_target_offset, fs.hash_target_size) else {
        return Err(outside);
    };
    if size > MAX_VERSION_ROMFS {
        return Err(NxError::InvalidRomfs(
            "SystemVersion RomFS is larger than 1 MiB",
        ));
    }
    // CTR reads are 16-byte aligned.
    let len = size.next_multiple_of(16);
    let section_end = (section.raw_offset - walker.nca_offset()).checked_add(section.raw_size);
    if !start.is_multiple_of(16)
        || start
            .checked_add(len)
            .is_none_or(|end| end > section.raw_size)
        || section_end.is_none_or(|end| end > walker.nca_size())
    {
        return Err(outside);
    }
    let mut image = vec![0u8; len as usize];
    walker.read_section_plain(section, start, &mut image)?;
    let romfs = RomfsReader::new(&image)?;
    let file = romfs
        .find_root_file("file")?
        .ok_or(NxError::InvalidRomfs("SystemVersion title holds no `file`"))?;
    let sysver = romfs.read_file(&file)?;
    if sysver.len() < SYSTEM_VERSION_SIZE {
        return Err(NxError::InvalidRomfs(
            "SystemVersion `file` is shorter than 0x100 bytes",
        ));
    }
    Ok(sysver)
}

/// Reads the version and counts of the firmware folder, `.zip` or
/// `.dnsp` at `input`. NCAs that are already `DNCA` need no keys. Of a
/// zip, only the NCA headers and the SystemVersion NCA are inflated.
///
/// # Errors
/// Fails like [`decrypt_firmware_async`] for the input, with
/// [`NxError::MissingKey`] when an encrypted NCA needs a key `keys`
/// lacks, or on malformed NCAs, RomFS or PFS0.
pub fn read_firmware_info(
    input: &Path,
    keys: &KeySet,
    cancel: &CancelToken,
) -> NxResult<NxFirmwareInfo> {
    let listing = if input.is_file() && !has_ext(input, "zip") {
        pfs0_listing(input)?
    } else {
        list_firmware(input, cancel)?
    };
    let mut dump = Dump::open(listing, keys, cancel)?;
    let version = dump.resolve(dump.version, &NoProgress, cancel)?;
    dump.info(&version, keys)
}

/// Decrypts the firmware folder or `.zip` at `input` into the NxEmu
/// firmware `.dnsp` at `output`: a PFS0 of every NCA, sorted by name,
/// under its original name and rewritten as a plaintext `DNCA`. Writes
/// to a scratch sibling of `output` and publishes it on success, so a
/// cancelled or failed run leaves nothing behind. Returns the info of
/// the written firmware.
///
/// # Errors
/// Fails with [`NxError::NotFirmware`] when the input lacks the
/// SystemUpdate meta or the SystemVersion data title,
/// [`NxError::InvalidFirmwareNcaName`] or [`NxError::DuplicateEntryName`]
/// for a misnamed or repeated NCA, [`NxError::AlreadyDecrypted`] for a `DNCA`
/// input, [`NxError::MissingKey`] when `keys` lacks a needed key,
/// [`NxError::Cancelled`] when `cancel` fires, and on I/O, zip or NCA
/// errors, including a zip member whose data does not match its
/// declared size, a zip whose members share data, and, when `check_space`
/// is set, a temp or output volume too small for the inflated members and
/// the output.
pub async fn decrypt_firmware_async(
    input: PathBuf,
    output: PathBuf,
    keys: KeySet,
    check_space: bool,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> NxResult<NxFirmwareInfo> {
    let plan_cancel = cancel.clone();
    let plan_output = output.clone();
    let (header, total, ncas, plans, mut info) =
        spawn_blocking_with_progress(progress, move |progress| -> NxResult<_> {
            let cancel = &plan_cancel;
            let mut dump = Dump::open(list_firmware(&input, cancel)?, &keys, cancel)?;
            if dump.inflate_bytes > 0 {
                if check_space {
                    check_temp_space(&input, dump.inflate_bytes)?;
                }
                progress.start(dump.inflate_bytes, "Inflating Switch firmware zip");
            }
            let ncas = (0..dump.ncas.len())
                .map(|index| dump.resolve(index, progress, cancel))
                .collect::<NxResult<Vec<_>>>()?;
            if dump.inflate_bytes > 0 {
                progress.finish();
            }
            let info = dump.info(&ncas[dump.version], &keys)?;
            let plans = dump
                .ncas
                .iter()
                .zip(&ncas)
                .map(|(nca, data)| {
                    if cancel.is_cancelled() {
                        return Err(Cancelled.into());
                    }
                    let (file, offset) = data.open()?;
                    NcaPlainPlan::open(file, offset, nca.size, &nca.name, &keys)
                })
                .collect::<NxResult<Vec<_>>>()?;
            let specs: Vec<(String, u64)> = dump
                .ncas
                .into_iter()
                .map(|nca| (nca.name, nca.size))
                .collect();
            let header = build_header(&specs, &Pfs0LayoutHints::default())?.bytes;
            let total = specs.iter().fold(header.len() as u64, |sum, (_, size)| {
                sum.saturating_add(*size)
            });
            if check_space && dump.inflate_bytes > 0 {
                check_output_space(&plan_output, total)?;
            }
            Ok((header, total, ncas, plans, info))
        })
        .await?;
    info.decrypted = true;

    progress.start(total, "Decrypting Switch firmware");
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
            out.write_all(&header)?;
            proxy.inc(header.len() as u64);
            for (data, plan) in ncas.iter().zip(&plans) {
                let (file, offset) = data.open()?;
                plan.write_plain(&file, offset, &mut out, &proxy, Some(&cancel))?;
            }
            out.flush()?;
            Ok(info)
        },
    )
    .await
}

#[cfg(test)]
mod tests;
