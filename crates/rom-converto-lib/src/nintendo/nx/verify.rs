//! Decrypt-only verify: walks every NCA in a container and confirms
//! each section's header decrypts and every section reads back
//! without an I/O or encryption error. Already-decrypted containers
//! (NxEmu DNSP/DXCI, plaintext `NCA3` files) pass through the same
//! walk without needing keys. This does not check the FsHeader's
//! hash tree; the result is `serde::Serialize` so the GUI can render
//! it as a table.

use std::fs::File;
use std::io::{BufReader, Seek, SeekFrom};
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::nintendo::nup::{NupError, NupReader};
use crate::nintendo::nx::container::{ContainerKind, detect_container, xci_root_partitions};
use crate::nintendo::nx::error::{NxError, NxResult};
use crate::nintendo::nx::keys::{KeySet, load_keyset};
use crate::nintendo::nx::models::hfs0 as hfs0_mod;
use crate::nintendo::nx::models::pfs0 as pfs0_mod;
use crate::nintendo::nx::models::ticket::Ticket;
use crate::nintendo::nx::ncz::ncz_to_nca;
use crate::nintendo::nx::walker::NcaWalker;
use crate::nintendo::nxar::{NxReader, NxarError, VerifyTarget};
use crate::util::fs::has_ext;
use crate::util::positional_reader::PositionalReader;
use crate::util::pread::file_read_exact_at;
use crate::util::{CancelToken, Cancelled, ProgressReporter, derive_output_stem};

/// AES block size; section reads decrypt in whole blocks.
const AES_BLOCK_SIZE: usize = 16;
/// Bytes read from the head of each section to prove it decrypts.
const SECTION_PROBE_LEN: usize = 0x10000;

/// Outcome of verifying every NCA in one Switch container.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct NxVerifyResult {
    pub kind: String,
    pub ok: bool,
    pub ncas: Vec<NcaVerdict>,
}

/// Decrypt-only verify result for a single NCA (or NCZ, decompressed
/// first): whether its header decrypted and every present section
/// could be read back without error.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct NcaVerdict {
    pub name: String,
    pub partition: Option<String>,
    pub ok: bool,
    pub mismatched_sections: usize,
}

/// Verifies a Switch container: lists its PFS0/HFS0 entries, merges
/// any bundled tickets into `keys` so rights-protected NCAs can be
/// opened, then decrypts and reads back every NCA/NCZ section.
pub fn verify_container(
    input: &Path,
    keys: &KeySet,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> NxResult<NxVerifyResult> {
    check_cancel(cancel)?;
    match input
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("nup") => return verify_nup(input, progress, cancel),
        Some("nx") => return verify_nxar(input, progress, cancel),
        _ => {}
    }
    let kind = detect_container(input)?;
    progress.start(0, "Verifying Switch container");
    let in_file = Arc::new(File::open(input)?);

    let entries = match kind {
        ContainerKind::Nsp | ContainerKind::Nsz => list_pfs0_entries(input, cancel)?,
        ContainerKind::Xci | ContainerKind::Xcz => list_xci_entries(input, cancel)?,
    };

    // Title-rights NCAs need a titlekey looked up by rights_id. The
    // external title.keys is optional; tickets shipped inside the
    // container are merged in here so those NCAs can be opened.
    let mut keys = keys.clone();
    for entry in &entries {
        check_cancel(cancel)?;
        if !entry.name.to_ascii_lowercase().ends_with(".tik") {
            continue;
        }
        let mut buf = vec![0u8; entry.size as usize];
        file_read_exact_at(&in_file, &mut buf, entry.abs_offset)?;
        if let Some(ticket) = Ticket::parse(&buf).ok().filter(|t| !t.personalized) {
            keys.title_keys
                .insert(ticket.rights_id, ticket.encrypted_title_key);
        }
    }

    let nca_entries: Vec<_> = entries
        .into_iter()
        .filter(|e| {
            let lower = e.name.to_ascii_lowercase();
            lower.ends_with(".nca") || lower.ends_with(".ncz")
        })
        .collect();
    let nca_total = nca_entries.len();

    let mut ncas = Vec::new();
    let mut overall_ok = true;
    for (i, entry) in nca_entries.iter().enumerate() {
        check_cancel(cancel)?;
        progress.set_phase(&format!("Verifying NCA ({}/{})", i + 1, nca_total));
        let verdict = verify_one(&in_file, entry, &keys, progress, cancel)?;
        if !verdict.ok {
            overall_ok = false;
        }
        ncas.push(verdict);
    }

    progress.finish();
    Ok(NxVerifyResult {
        kind: format!("{kind:?}"),
        ok: overall_ok,
        ncas,
    })
}

/// A verdict row for one failing file, block or media record of a `.nup`
/// or `.nx` archive.
fn failure_row(name: String, partition: Option<String>) -> NcaVerdict {
    NcaVerdict {
        name,
        partition,
        ok: false,
        mismatched_sections: 1,
    }
}

fn input_name(input: &Path) -> String {
    input
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

/// Whether `input` is a `.nup` or `.nx` (maybe inside an archive wrapper).
/// They hold decrypted content, so they verify without keys.
pub fn is_nx_archive(input: &Path) -> bool {
    let stem = Path::new(derive_output_stem(input.file_name().unwrap_or_default()));
    has_ext(stem, "nup") || has_ext(stem, "nx")
}

/// Keys for verifying `input`: none for a `.nup` or `.nx`, else `prod.keys`
/// from `explicit` or the first one in `dirs` (see [`load_keyset`]).
pub fn verify_keys(input: &Path, explicit: Option<&Path>, dirs: &[PathBuf]) -> NxResult<KeySet> {
    if is_nx_archive(input) {
        return Ok(KeySet::default());
    }
    load_keyset(explicit, dirs)
}

/// Hashes every file of a `.nup`; a structure too damaged to open is one
/// failing row.
fn verify_nup(
    input: &Path,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> NxResult<NxVerifyResult> {
    let reader = match NupReader::open(File::open(input)?) {
        Ok(reader) => reader,
        Err(NupError::Io(e)) => return Err(e.into()),
        Err(e) => {
            return Ok(NxVerifyResult {
                kind: "Nup".to_string(),
                ok: false,
                ncas: vec![failure_row(format!("{}: {e}", input_name(input)), None)],
            });
        }
    };
    let report = reader.verify(progress, cancel)?;
    Ok(NxVerifyResult {
        kind: "Nup".to_string(),
        ok: report.failures.is_empty(),
        ncas: report
            .failures
            .into_iter()
            .map(|f| {
                failure_row(
                    format!("{}: {}", f.path, f.error),
                    f.package.map(|p| format!("package {p}")),
                )
            })
            .collect(),
    })
}

/// Hashes every media payload, block and file of an `.nx`; a structure too
/// damaged to open is one failing row.
fn verify_nxar(
    input: &Path,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> NxResult<NxVerifyResult> {
    let reader = match NxReader::open(File::open(input)?) {
        Ok(reader) => reader,
        Err(NxarError::Io(e)) => return Err(e.into()),
        Err(NxarError::Cancelled(c)) => return Err(c.into()),
        Err(e) => {
            return Ok(NxVerifyResult {
                kind: "Nx".to_string(),
                ok: false,
                ncas: vec![failure_row(format!("{}: {e}", input_name(input)), None)],
            });
        }
    };
    let report = reader.verify(progress, cancel)?;
    Ok(NxVerifyResult {
        kind: "Nx".to_string(),
        ok: report.ok(),
        ncas: report
            .failures
            .into_iter()
            .map(|f| {
                let target = match f.target {
                    VerifyTarget::Media(m) => format!("media {}", m.0),
                    VerifyTarget::Block(b) => format!("block {b}"),
                    VerifyTarget::File { file, path } => {
                        path.unwrap_or_else(|| format!("file {}", file.0))
                    }
                };
                failure_row(format!("{target}: {}", f.reason), None)
            })
            .collect(),
    })
}

/// Runs [`verify_container`] on a blocking task and polls
/// it every 100ms to forward its progress and phase-label updates to
/// `progress` without blocking the async runtime.
pub async fn verify_container_async(
    input: PathBuf,
    keys: KeySet,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> NxResult<NxVerifyResult> {
    check_cancel(&cancel)?;
    let total = tokio::fs::metadata(&input).await?.len();
    progress.start(total, "Verifying Switch container");

    let bytes_done = Arc::new(AtomicU64::new(0));
    let bytes_done_bg = bytes_done.clone();
    let phase = Arc::new(Mutex::new(String::new()));
    let proxy = AtomicProgress {
        counter: bytes_done_bg,
        phase: phase.clone(),
    };
    let cancel_bg = cancel.clone();

    let publish_phase = || {
        let label = std::mem::take(&mut *phase.lock().expect("phase mutex poisoned"));
        if !label.is_empty() {
            progress.set_phase(&label);
        }
    };

    let mut handle = tokio::task::spawn_blocking(move || -> NxResult<NxVerifyResult> {
        verify_container(&input, &keys, &proxy, &cancel_bg)
    });

    let result;
    loop {
        match tokio::time::timeout(std::time::Duration::from_millis(100), &mut handle).await {
            Ok(r) => {
                result = r??;
                break;
            }
            Err(_) => {
                let delta = bytes_done.swap(0, Ordering::Relaxed);
                if delta > 0 {
                    progress.inc(delta);
                }
                publish_phase();
            }
        }
    }
    let remaining = bytes_done.swap(0, Ordering::Relaxed);
    if remaining > 0 {
        progress.inc(remaining);
    }
    publish_phase();
    progress.finish();
    check_cancel(&cancel)?;
    Ok(result)
}

struct AtomicProgress {
    counter: Arc<AtomicU64>,
    phase: Arc<Mutex<String>>,
}

impl ProgressReporter for AtomicProgress {
    fn start(&self, _: u64, _: &str) {}
    fn inc(&self, delta: u64) {
        self.counter.fetch_add(delta, Ordering::Relaxed);
    }
    fn finish(&self) {}
    fn set_phase(&self, label: &str) {
        *self.phase.lock().expect("phase mutex poisoned") = label.to_string();
    }
}

#[derive(Debug, Clone)]
struct Entry {
    name: String,
    partition: Option<String>,
    abs_offset: u64,
    size: u64,
}

fn list_pfs0_entries(path: &Path, cancel: &CancelToken) -> NxResult<Vec<Entry>> {
    check_cancel(cancel)?;
    let mut reader = BufReader::new(File::open(path)?);
    let pfs0 = pfs0_mod::Pfs0::read(&mut reader)?;
    pfs0.files
        .into_iter()
        .map(|f| {
            Ok(Entry {
                name: f.name,
                partition: None,
                abs_offset: pfs0
                    .data_section_offset
                    .checked_add(f.data_offset)
                    .ok_or(NxError::OverlappingEntries)?,
                size: f.size,
            })
        })
        .collect()
}

fn list_xci_entries(path: &Path, cancel: &CancelToken) -> NxResult<Vec<Entry>> {
    check_cancel(cancel)?;
    let hfs0_off = {
        let mut probe = File::open(path)?;
        crate::nintendo::nx::container::read_xci_hfs0_offset(&mut probe)?
    };
    let mut reader = BufReader::new(File::open(path)?);
    reader.seek(SeekFrom::Start(hfs0_off))?;
    let root = hfs0_mod::Hfs0::read(&mut reader)?;
    let mut out = Vec::new();
    for (root_entry, _, sub) in xci_root_partitions(&mut reader, &root)? {
        check_cancel(cancel)?;
        for f in sub.files {
            out.push(Entry {
                name: f.name,
                partition: Some(root_entry.name.clone()),
                abs_offset: sub
                    .data_section_offset
                    .checked_add(f.data_offset)
                    .ok_or(NxError::OverlappingEntries)?,
                size: f.size,
            });
        }
    }
    Ok(out)
}

fn verify_one(
    in_file: &Arc<File>,
    entry: &Entry,
    keys: &KeySet,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> NxResult<NcaVerdict> {
    check_cancel(cancel)?;
    let lower = entry.name.to_ascii_lowercase();
    if lower.ends_with(".ncz") {
        let mut reader = PositionalReader::new(in_file.clone(), entry.abs_offset, entry.size);
        let mut decoded = tempfile::NamedTempFile::new()?;
        ncz_to_nca(&mut reader, &mut decoded, progress, cancel)?;
        check_cancel(cancel)?;
        let size = decoded.as_file().metadata()?.len();
        check_nca_file(
            Arc::new(decoded.reopen()?),
            0,
            size,
            &entry.name,
            &entry.partition,
            keys,
            cancel,
        )
    } else {
        progress.inc(entry.size);
        check_nca_file(
            in_file.clone(),
            entry.abs_offset,
            entry.size,
            &entry.name,
            &entry.partition,
            keys,
            cancel,
        )
    }
}

fn check_nca_file(
    file: Arc<File>,
    offset: u64,
    size: u64,
    name: &str,
    partition: &Option<String>,
    keys: &KeySet,
    cancel: &CancelToken,
) -> NxResult<NcaVerdict> {
    check_cancel(cancel)?;
    let walker = NcaWalker::open(file, offset, size, keys);
    let walker = match walker {
        Ok(w) => w,
        Err(_) => {
            return Ok(NcaVerdict {
                name: name.into(),
                partition: partition.clone(),
                ok: false,
                mismatched_sections: 0,
            });
        }
    };

    // The probe decrypts whole AES blocks, so the buffer is padded up
    // to the block size; one allocation covers every section.
    let mut buf = vec![0u8; SECTION_PROBE_LEN.next_multiple_of(AES_BLOCK_SIZE)];
    let mut read_failures = 0usize;
    for section in &walker.sections {
        check_cancel(cancel)?;
        let len = section.raw_size;
        if len == 0 {
            continue;
        }
        let probe_len =
            (len.min(SECTION_PROBE_LEN as u64) as usize).next_multiple_of(AES_BLOCK_SIZE);
        if walker
            .read_section_plain(section, 0, &mut buf[..probe_len])
            .is_err()
        {
            read_failures += 1;
        }
    }

    Ok(NcaVerdict {
        name: name.into(),
        partition: partition.clone(),
        ok: read_failures == 0,
        mismatched_sections: read_failures,
    })
}

fn check_cancel(cancel: &CancelToken) -> NxResult<()> {
    if cancel.is_cancelled() {
        return Err(Cancelled.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nintendo::nx::constants::NCA_HEADER_SIZE;
    use crate::nintendo::nx::crypto::aes_xts::decrypt_nca_header;
    use crate::nintendo::nx::decrypt::decrypt_container;
    use crate::nintendo::nx::models::cnmt::CNMT_CONTENT_TYPE_PROGRAM;
    use crate::nintendo::nx::models::pfs0::{Pfs0LayoutHints, build_header};
    use crate::nintendo::nx::test_fixtures::{
        TEST_HEADER_KEY, build_meta_nca, build_test_nsp, build_test_xci, synthetic_keyset,
    };
    use crate::util::NoProgress;
    use std::io::{Read, Seek, Write};

    #[derive(Default)]
    struct PhaseRecorder {
        phases: Mutex<Vec<String>>,
    }

    impl ProgressReporter for PhaseRecorder {
        fn start(&self, _: u64, _: &str) {}
        fn inc(&self, _: u64) {}
        fn finish(&self) {}
        fn set_phase(&self, label: &str) {
            self.phases.lock().unwrap().push(label.to_string());
        }
    }

    fn write_nsp(path: &Path, files: &[(&str, &[u8])]) {
        let specs: Vec<(String, u64)> = files
            .iter()
            .map(|(n, b)| (n.to_string(), b.len() as u64))
            .collect();
        let hdr = build_header(&specs, &Pfs0LayoutHints::default()).unwrap();
        let mut out = hdr.bytes;
        for (_, bytes) in files {
            out.extend_from_slice(bytes);
        }
        std::fs::write(path, out).unwrap();
    }

    #[test]
    fn verify_labels_per_nca_phases() {
        let dir = tempfile::tempdir().unwrap();
        let nsp = dir.path().join("two.nsp");
        write_nsp(
            &nsp,
            &[("a.nca", b"not-a-real-nca"), ("b.nca", b"also-not-real")],
        );

        let keys = KeySet::default();
        let recorder = PhaseRecorder::default();
        verify_container(&nsp, &keys, &recorder, &CancelToken::new()).unwrap();

        let phases = recorder.phases.lock().unwrap();
        assert_eq!(
            *phases,
            vec![
                "Verifying NCA (1/2)".to_string(),
                "Verifying NCA (2/2)".to_string(),
            ]
        );
    }

    #[test]
    fn decrypted_containers_verify_without_keys() {
        let nca = build_meta_nca(
            0x0100_0000_0000_4000,
            1,
            CNMT_CONTENT_TYPE_PROGRAM,
            &[[0x42; 16]],
        );
        let name = "0000000000000000000000000000000c.cnmt.nca".to_string();
        let dir = tempfile::tempdir().unwrap();
        let nsp = dir.path().join("game.nsp");
        let nsp_bytes = build_test_nsp(&[(name.clone(), nca.clone())]);
        std::fs::write(&nsp, &nsp_bytes).unwrap();
        let xci = dir.path().join("game.xci");
        std::fs::write(&xci, build_test_xci(&[(name, nca.clone())])).unwrap();
        let dnsp = dir.path().join("game.dnsp");
        let dxci = dir.path().join("game.dxci");
        let keys = synthetic_keyset();
        decrypt_container(&nsp, &dnsp, &keys, &NoProgress, None).unwrap();
        decrypt_container(&xci, &dxci, &keys, &NoProgress, None).unwrap();

        // A plaintext NCA3: the XTS-decrypted header (still `NCA3`)
        // over the decrypted sections.
        let plain = dir.path().join("plain.nsp");
        let mut bytes = std::fs::read(&dnsp).unwrap();
        let nca_start = nsp_bytes.len() - nca.len();
        let mut header = [0u8; NCA_HEADER_SIZE];
        header.copy_from_slice(&nca[..NCA_HEADER_SIZE]);
        decrypt_nca_header(&mut header, &TEST_HEADER_KEY).unwrap();
        bytes[nca_start..nca_start + NCA_HEADER_SIZE].copy_from_slice(&header);
        std::fs::write(&plain, bytes).unwrap();

        let no_keys = KeySet::default();
        for (path, kind) in [(&dnsp, "Nsp"), (&dxci, "Xci"), (&plain, "Nsp")] {
            let result =
                verify_container(path, &no_keys, &NoProgress, &CancelToken::new()).unwrap();
            assert_eq!(result.kind, kind);
            assert!(result.ok, "{}", path.display());
            assert_eq!(result.ncas.len(), 1);
        }
    }
    fn save(mut file: File, path: &Path) {
        file.rewind().unwrap();
        std::io::copy(&mut file, &mut File::create(path).unwrap()).unwrap();
    }

    fn flip(path: &Path, offset: u64) {
        let mut f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        let mut byte = [0u8];
        f.seek(SeekFrom::Start(offset)).unwrap();
        f.read_exact(&mut byte).unwrap();
        f.seek(SeekFrom::Start(offset)).unwrap();
        f.write_all(&[byte[0] ^ 0xff]).unwrap();
    }

    fn write_nup(path: &Path) {
        use crate::nintendo::nup::TreeNode;
        use crate::nintendo::nup::{NupKind, NupPackageSpec, NupWriter};

        let data = (0..4096u32)
            .map(|i| (i * 31 % 251) as u8)
            .collect::<Vec<_>>();
        let spec = NupPackageSpec {
            title_id: 0x0100_0000_0000_1000,
            version: 0,
            kind: NupKind::Base,
            standalone: false,
            meta: Vec::new(),
            tree: vec![TreeNode {
                path: "exefs/main".to_string(),
                size: Some(data.len() as u64),
            }],
        };
        let (mut writer, ids) =
            NupWriter::create(tempfile::tempfile().unwrap(), vec![spec], 3).unwrap();
        for (_, id) in ids.into_iter().flatten() {
            writer
                .write_file(id, &mut data.as_slice(), &CancelToken::new())
                .unwrap();
        }
        save(writer.finish().unwrap(), path);
    }

    fn verify_path(path: &Path) -> NxVerifyResult {
        verify_container(path, &KeySet::default(), &NoProgress, &CancelToken::new()).unwrap()
    }

    #[test]
    fn nup_verify_passes_a_good_file_and_fails_a_flipped_byte() {
        let dir = tempfile::tempdir().unwrap();
        let nup = dir.path().join("game.nup");
        write_nup(&nup);
        let good = verify_path(&nup);
        assert_eq!(good.kind, "Nup");
        assert!(good.ok && good.ncas.is_empty(), "{good:?}");

        flip(&nup, std::fs::metadata(&nup).unwrap().len() - 1);
        let bad = verify_path(&nup);
        assert!(!bad.ok);
        assert_eq!(bad.ncas.len(), 1, "{bad:?}");
        assert!(bad.ncas[0].name.starts_with("exefs/main"), "{bad:?}");
    }

    #[test]
    fn nx_verify_passes_a_good_file_and_fails_a_flipped_byte() {
        let dir = tempfile::tempdir().unwrap();
        let nx = dir.path().join("game.nx");
        save(crate::nintendo::nxar::write::tests::sample().0, &nx);
        let good = verify_path(&nx);
        assert_eq!(good.kind, "Nx");
        assert!(good.ok && good.ncas.is_empty(), "{good:?}");

        flip(&nx, 8192 + 100);
        let bad = verify_path(&nx);
        assert!(!bad.ok);
        assert!(
            bad.ncas.iter().any(|r| r.name.starts_with("block ")),
            "{bad:?}"
        );
        assert!(
            bad.ncas.iter().any(|r| r.name.contains("exefs/main")),
            "{bad:?}"
        );
    }

    #[test]
    fn a_truncated_archive_is_one_failing_row() {
        let dir = tempfile::tempdir().unwrap();
        let nup = dir.path().join("cut.nup");
        write_nup(&nup);
        let len = std::fs::metadata(&nup).unwrap().len();
        File::options()
            .write(true)
            .open(&nup)
            .unwrap()
            .set_len(len - 8)
            .unwrap();
        let result = verify_path(&nup);
        assert!(!result.ok);
        assert_eq!(result.ncas.len(), 1);
    }

    #[test]
    fn verify_keys_reads_prod_keys_beside_the_input() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("prod.keys"),
            format!("master_key_00 = {}\n", "11".repeat(16)),
        )
        .unwrap();
        let input = dir.path().join("game.nsp");
        let keys =
            verify_keys(&input, None, &crate::nintendo::nx::keys_dirs(Some(&input))).unwrap();
        assert_eq!(keys.master_key(0).unwrap(), &[0x11; 16]);
    }
}
