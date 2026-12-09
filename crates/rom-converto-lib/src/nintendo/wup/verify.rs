//! Wii U content integrity verification.
//!
//! For NUS directories and WUD/WUX discs, every raw-mode content is decrypted
//! and its SHA-1 compared against the matching TMD content hash (the TMD
//! stores SHA-1 in the first 20 bytes of the 32-byte hash field for raw
//! contents), mirroring the per-NCA hash check in
//! [`crate::nintendo::nx::verify`].
//!
//! Hashed-mode content (TMD `HASHED` flag / FST `HashInterleaved`) is reported
//! as *skipped* rather than checked: its TMD hash covers the H3 hash tree, not
//! the content bytes, so a whole-content digest would not match. `.wua`
//! and loadiine inputs hold already-decrypted files with no TMD to verify
//! against, so they get a structural readability check only.
//!
//! `verify_nus_contents` checks a NUS title before a conversion trusts it,
//! hashed-mode content included, block by block up its hash tree.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use crate::nintendo::wup::crypto::aes_cbc_decrypt_in_place;
use crate::nintendo::wup::disc::compress::{
    build_partition_plan, content_partitions_with_index, parse_si_titles,
};
use crate::nintendo::wup::disc::partition::PartitionContentSource;
use crate::nintendo::wup::disc::{
    DiscKeySource, open_disc, parse_partition_table, resolve_disc_key,
};
use crate::nintendo::wup::error::{WupError, WupResult};
use crate::nintendo::wup::models::WupTmd;
use crate::nintendo::wup::models::tmd::TmdContentEntry;
use crate::nintendo::wup::nus::compress::prepare_nus_title;
use crate::nintendo::wup::nus::content_stream::{
    ContentBytesSource, DirectoryContentSource, HASHED_BLOCK_H0_COUNT, HASHED_BLOCK_H0_SIZE,
    HASHED_BLOCK_HASH_SIZE, HASHED_BLOCK_SIZE, raw_content_iv,
};
use crate::nintendo::wup::nus::fst_parser::{FstClusterHashMode, VirtualFs};
use crate::nintendo::wup::nus::source::NusSource;
use crate::nintendo::wup::nus::ticket_parser::TitleKey;
use crate::util::{AtomicProgress, CancelToken, Cancelled, ProgressReporter};

/// Overall verification outcome for one input.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct WupVerifyResult {
    /// Input kind: `"nus"`, `"disc"`, `"wua"`, or `"loadiine"`.
    pub kind: String,
    pub ok: bool,
    pub titles: Vec<TitleVerdict>,
}

/// Per-title hash-check outcome.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct TitleVerdict {
    pub title_id: u64,
    pub title_id_hex: String,
    pub ok: bool,
    /// Contents whose SHA-1 matched the TMD hash.
    pub verified_content: usize,
    /// Contents whose SHA-1 differed from the TMD hash.
    pub mismatched_content: usize,
    /// Contents that could not be hash-checked (hashed-mode, unknown mode,
    /// or no TMD as with `.wua`/loadiine).
    pub skipped_content: usize,
}

/// Verifies `input`. A disc image is decrypted with the key `key`
/// resolves.
///
/// # Errors
/// Returns an error if `cancel` fires, the input type is unrecognized,
/// or the input cannot be read.
pub fn verify_wup(
    input: &Path,
    key: &DiscKeySource,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<WupVerifyResult> {
    check_cancel(cancel)?;
    if input.is_file() {
        let ext = input
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        return match ext.as_str() {
            "wua" => structural_verdict(input, "wua", cancel),
            "wud" | "wux" => verify_disc(input, key, progress, cancel),
            other => Err(anyhow!(
                "wup verify: unsupported file type .{other}; expected .wua, .wud, or .wux"
            )),
        };
    }
    if is_loadiine_dir(input) {
        return structural_verdict(input, "loadiine", cancel);
    }
    verify_nus(input, progress, cancel)
}

/// Async, cancellable version of [`verify_wup`].
///
/// # Errors
/// See [`verify_wup`].
pub async fn verify_wup_async(
    input: PathBuf,
    key: DiscKeySource,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<WupVerifyResult> {
    check_cancel(&cancel)?;
    let total = tokio::fs::metadata(&input)
        .await
        .map(|m| m.len())
        .unwrap_or(0);
    progress.start(total, "Verifying Wii U content");

    let bytes_done = Arc::new(AtomicU64::new(0));
    let proxy = AtomicProgress {
        counter: bytes_done.clone(),
    };
    let cancel_bg = cancel.clone();

    let mut handle = tokio::task::spawn_blocking(move || -> Result<WupVerifyResult> {
        verify_wup(&input, &key, &proxy, &cancel_bg)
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
            }
        }
    }
    let remaining = bytes_done.swap(0, Ordering::Relaxed);
    if remaining > 0 {
        progress.inc(remaining);
    }
    progress.finish();
    check_cancel(&cancel)?;
    Ok(result)
}

/// How the contents of one title compare with their TMD hashes.
#[derive(Default)]
struct ContentCheck {
    verified: usize,
    /// The ids of the contents whose hash differs.
    mismatched: Vec<u32>,
    /// Contents in an unknown hash mode, or with no TMD entry.
    skipped: usize,
}

fn verify_title_contents(
    tmd: &WupTmd,
    fs: &VirtualFs,
    title_key: &TitleKey,
    source: &mut dyn ContentBytesSource,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<(usize, usize, usize)> {
    let check = check_title_contents(tmd, fs, title_key, source, false, progress, cancel)?;
    Ok((check.verified, check.mismatched.len(), check.skipped))
}

/// Checks each content `fs` holds against its TMD hash. Hashed-mode
/// content is checked only with `hashed`, and skipped otherwise.
fn check_title_contents(
    tmd: &WupTmd,
    fs: &VirtualFs,
    title_key: &TitleKey,
    source: &mut dyn ContentBytesSource,
    hashed: bool,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<ContentCheck> {
    let mut check = ContentCheck::default();
    for (cluster_index, cluster) in fs.clusters.iter().enumerate() {
        check_cancel(cancel)?;
        let Some(tmd_entry) = tmd.content_by_index(cluster_index as u16) else {
            check.skipped += 1;
            continue;
        };
        let matches = match cluster.hash_mode {
            FstClusterHashMode::Raw | FstClusterHashMode::RawStream => Some(raw_content_matches(
                tmd_entry,
                cluster_index as u16,
                title_key,
                source,
                cancel,
            )?),
            FstClusterHashMode::HashInterleaved if hashed => Some(hashed_content_matches(
                tmd_entry, title_key, source, progress, cancel,
            )?),
            FstClusterHashMode::HashInterleaved | FstClusterHashMode::Unknown(_) => None,
        };
        match matches {
            Some(true) => check.verified += 1,
            Some(false) => check.mismatched.push(tmd_entry.content_id),
            None => check.skipped += 1,
        }
        progress.inc(tmd_entry.size);
    }
    Ok(check)
}

/// Whether the SHA-1 of the decrypted raw-mode content `entry` matches its
/// TMD hash.
fn raw_content_matches(
    entry: &TmdContentEntry,
    cluster_index: u16,
    title_key: &TitleKey,
    source: &mut dyn ContentBytesSource,
    cancel: &CancelToken,
) -> Result<bool> {
    let mut hasher = Sha1::new();
    let mut iv = raw_content_iv(cluster_index);
    let mut remaining = entry.size;
    source
        .visit_encrypted_content(entry.content_id, &mut |encrypted| {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            if !encrypted.len().is_multiple_of(16) {
                return Err(WupError::AesError(format!(
                    "raw content length {} is not a multiple of 16",
                    encrypted.len()
                )));
            }
            let next_iv: [u8; 16] = encrypted[encrypted.len() - 16..]
                .try_into()
                .expect("chunk is at least one AES block");
            aes_cbc_decrypt_in_place(&title_key.0, &iv, encrypted)?;
            let take = remaining.min(encrypted.len() as u64) as usize;
            hasher.update(&encrypted[..take]);
            remaining -= take as u64;
            iv = next_iv;
            Ok(())
        })
        .with_context(|| format!("read/decrypt content {}", entry.content_id))?;
    check_cancel(cancel)?;
    let digest: [u8; 20] = hasher.finalize().into();
    Ok(digest == entry.hash[..20])
}

/// Bytes in one H0, H1 or H2 table: 16 SHA-1 hashes.
const HASH_TABLE_SIZE: usize = HASHED_BLOCK_H0_COUNT * HASHED_BLOCK_H0_SIZE;
/// Blocks under one H3 hash: 16 blocks per H1 hash, 16 H1 per H2, 16 H2 per H3.
const H3_GROUP_BLOCKS: u64 = 16 * 16 * 16;

/// Whether the hashed-mode content `entry` matches its TMD hash. Each
/// 64 KiB block opens with a hash area holding the H0 table of its
/// 16-block group (the SHA-1 of each block's data), the H1 table of its
/// 256-block group (the SHA-1 of each H0 table) and the H2 table of its
/// 4096-block group (the SHA-1 of each H1 table). The TMD hash is the
/// SHA-1 of the H3 table, which holds the SHA-1 of each H2 table.
fn hashed_content_matches(
    entry: &TmdContentEntry,
    title_key: &TitleKey,
    source: &mut dyn ContentBytesSource,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<bool> {
    let mut block = vec![0u8; HASHED_BLOCK_SIZE];
    let mut filled = 0;
    let mut index = 0;
    let mut matches = true;
    let mut h2 = [0u8; HASH_TABLE_SIZE];
    let mut h3 = Vec::new();
    let mut remaining = entry.size;
    source
        .visit_encrypted_content(entry.content_id, &mut |encrypted| {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            let take = remaining.min(encrypted.len() as u64) as usize;
            remaining -= take as u64;
            let mut encrypted = &encrypted[..take];
            while !encrypted.is_empty() {
                let n = (HASHED_BLOCK_SIZE - filled).min(encrypted.len());
                block[filled..filled + n].copy_from_slice(&encrypted[..n]);
                filled += n;
                encrypted = &encrypted[n..];
                if filled == HASHED_BLOCK_SIZE {
                    matches &=
                        hashed_block_matches(&mut block, index, title_key, &mut h2, &mut h3)?;
                    index += 1;
                    filled = 0;
                }
            }
            Ok(())
        })
        .with_context(|| format!("read/decrypt content {}", entry.content_id))?;
    check_cancel(cancel)?;
    if !matches || filled != 0 || remaining != 0 {
        return Ok(false);
    }
    let h3 = h3_check(&h3, &entry.hash[..20], index, || {
        source.h3_table(entry.content_id)
    })?;
    if h3 == H3Check::Unconfirmed {
        progress.warn(&format!(
            "content {:08x}: its H3 hash step could not be confirmed without its .h3 file",
            entry.content_id
        ));
    }
    Ok(h3 != H3Check::Mismatch)
}

/// How the H3 step of a hashed content's check came out.
#[derive(Debug, PartialEq, Eq)]
enum H3Check {
    Matches,
    /// Every block passed, but nothing vouches for the H3 table.
    Unconfirmed,
    Mismatch,
}

/// Checks `computed`, the H3 table built from a content's `blocks` blocks,
/// against the TMD hash `tmd_hash`. Failing that, the dump's own H3 table
/// from `dump_h3` stands in when the TMD hash vouches for it and its whole
/// entries start with every computed one: a dump may list more entries
/// than one per 4096 blocks, and those are trusted through the TMD.
fn h3_check(
    computed: &[u8],
    tmd_hash: &[u8],
    blocks: u64,
    dump_h3: impl FnOnce() -> WupResult<Option<Vec<u8>>>,
) -> WupResult<H3Check> {
    let sha1 = |bytes: &[u8]| -> [u8; 20] { Sha1::digest(bytes).into() };
    if sha1(computed) == tmd_hash {
        return Ok(H3Check::Matches);
    }
    Ok(match dump_h3()? {
        Some(table)
            if sha1(&table) == tmd_hash
                && table.len().is_multiple_of(HASHED_BLOCK_H0_SIZE)
                && table.starts_with(computed) =>
        {
            H3Check::Matches
        }
        // An exact multiple of 4096 blocks is where a dump's H3 table may
        // hold an entry the blocks do not give, and only its .h3 shows it.
        None if blocks > 0 && blocks.is_multiple_of(H3_GROUP_BLOCKS) => H3Check::Unconfirmed,
        _ => H3Check::Mismatch,
    })
}

/// Decrypts `block`, the `index`th block of a hashed-mode content, checks
/// its data and its H0 and H1 tables up its hash area, and folds its H2
/// table into `h3` with [`fold_h2`].
fn hashed_block_matches(
    block: &mut [u8],
    index: u64,
    title_key: &TitleKey,
    h2: &mut [u8; HASH_TABLE_SIZE],
    h3: &mut Vec<u8>,
) -> WupResult<bool> {
    let (hashes, data) = block.split_at_mut(HASHED_BLOCK_HASH_SIZE);
    aes_cbc_decrypt_in_place(&title_key.0, &[0; 16], hashes)?;
    let table = |level: usize| &hashes[level * HASH_TABLE_SIZE..(level + 1) * HASH_TABLE_SIZE];
    let entry = |level: usize, n: u64| {
        let at = (n % HASHED_BLOCK_H0_COUNT as u64) as usize * HASHED_BLOCK_H0_SIZE;
        &table(level)[at..at + HASHED_BLOCK_H0_SIZE]
    };
    let iv: [u8; 16] = entry(0, index)[..16]
        .try_into()
        .expect("an H0 hash is 20 bytes");
    aes_cbc_decrypt_in_place(&title_key.0, &iv, data)?;
    let sha1 = |bytes: &[u8]| -> [u8; 20] { Sha1::digest(bytes).into() };
    let matches = sha1(data) == entry(0, index)
        && sha1(table(0)) == entry(1, index / 16)
        && sha1(table(1)) == entry(2, index / 256);
    Ok(fold_h2(table(2), index, H3_GROUP_BLOCKS, h2, h3) && matches)
}

/// Folds `table`, the H2 table block `index` carries, into the H3 table
/// `h3`, one entry per `group` blocks. The first block of a group adds the
/// SHA-1 of its table and keeps the table in `h2`; every later block of the
/// group must carry the same table.
fn fold_h2(
    table: &[u8],
    index: u64,
    group: u64,
    h2: &mut [u8; HASH_TABLE_SIZE],
    h3: &mut Vec<u8>,
) -> bool {
    if index.is_multiple_of(group) {
        h2.copy_from_slice(table);
        h3.extend_from_slice(&<[u8; 20]>::from(Sha1::digest(table)));
        true
    } else {
        h2[..] == *table
    }
}

/// Checks each content of the NUS title in `dir` against its TMD hash once
/// the title key decrypts its file table, so a wrong derived key fails as
/// that rather than as a mismatch.
///
/// # Errors
/// The title key and file table errors of [`prepare_nus_title`], a content
/// read error, [`Cancelled`], or the first content whose hash differs.
pub(crate) fn verify_nus_contents(
    dir: &Path,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<()> {
    let plan = prepare_nus_title(dir)?;
    let total = plan
        .tmd
        .contents
        .iter()
        .map(|content| content.size)
        .fold(0, u64::saturating_add);
    progress.start(total, "Verifying Wii U content");
    let mut source = DirectoryContentSource::with_resolver(plan.layout.content.clone());
    let check = check_title_contents(
        &plan.tmd,
        &plan.fs,
        &plan.title_key,
        &mut source,
        true,
        progress,
        cancel,
    )?;
    progress.finish();
    match check.mismatched.first() {
        Some(id) => Err(anyhow!(
            "content {id:08x} does not match its TMD hash: the dump is corrupt"
        )),
        None => Ok(()),
    }
}

fn verify_nus(
    dir: &Path,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<WupVerifyResult> {
    check_cancel(cancel)?;
    let src = NusSource::open(dir).map_err(|e| anyhow!("wup verify: open NUS: {e}"))?;
    let title_id = src.tmd().title_id;
    let tmd = src.tmd().clone();
    let title_key = src.title_key();
    let fs = src
        .virtual_fs()
        .map_err(|e| anyhow!("wup verify: load FST: {e}"))?;
    let mut content_source = src.content_source();

    let (verified, mismatched, skipped) =
        verify_title_contents(&tmd, &fs, &title_key, &mut content_source, progress, cancel)?;
    let ok = mismatched == 0;
    Ok(WupVerifyResult {
        kind: "nus".to_string(),
        ok,
        titles: vec![TitleVerdict {
            title_id,
            title_id_hex: format!("{:016X}", title_id),
            ok,
            verified_content: verified,
            mismatched_content: mismatched,
            skipped_content: skipped,
        }],
    })
}

fn verify_disc(
    path: &Path,
    key: &DiscKeySource,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<WupVerifyResult> {
    check_cancel(cancel)?;
    let mut disc = open_disc(path).map_err(|e| anyhow!("wup verify: open disc: {e}"))?;
    let key = resolve_disc_key(&mut *disc, key).map_err(|e| anyhow!("wup verify: {e}"))?;
    let table = parse_partition_table(&mut *disc, &key)
        .map_err(|e| anyhow!("wup verify: partition table: {e}"))?;
    let si = table
        .find_si()
        .cloned()
        .ok_or_else(|| anyhow!("wup verify: disc has no SI partition"))?;
    let si_titles = parse_si_titles(&mut *disc, &si, &key)
        .map_err(|e| anyhow!("wup verify: SI titles: {e}"))?;

    let content_partitions: Vec<_> = content_partitions_with_index(&table)
        .map(|(i, p)| (i, p.clone()))
        .collect();
    let mut titles = Vec::new();
    let mut overall = true;

    for (toc_index, partition) in &content_partitions {
        check_cancel(cancel)?;
        let Some(plan) = build_partition_plan(&mut *disc, partition, *toc_index, &si_titles)
            .map_err(|e| anyhow!("wup verify: plan {}: {e}", partition.name))?
        else {
            continue;
        };
        let title_id = plan.title_id;
        let mut source = PartitionContentSource::new(&mut *disc, plan.locations);
        let (verified, mismatched, skipped) = verify_title_contents(
            &plan.tmd,
            &plan.fs,
            &plan.title_key,
            &mut source,
            progress,
            cancel,
        )?;
        let ok = mismatched == 0;
        overall &= ok;
        titles.push(TitleVerdict {
            title_id,
            title_id_hex: format!("{:016X}", title_id),
            ok,
            verified_content: verified,
            mismatched_content: mismatched,
            skipped_content: skipped,
        });
    }

    if titles.is_empty() {
        return Err(anyhow!(
            "wup verify: disc has no verifiable content partitions"
        ));
    }
    Ok(WupVerifyResult {
        kind: "disc".to_string(),
        ok: overall,
        titles,
    })
}

/// `.wua` / loadiine inputs hold already-decrypted files with no TMD to hash
/// against, so verification is a structural readability check: the title
/// parses, but no content hashes are compared.
fn structural_verdict(
    path: &Path,
    kind_label: &str,
    cancel: &CancelToken,
) -> Result<WupVerifyResult> {
    check_cancel(cancel)?;
    // `.wua` and loadiine inputs are never decrypted, so no key is needed.
    let info = crate::nintendo::wup::info::read_info(path, &DiscKeySource::default())
        .map_err(|e| anyhow!("wup verify: parse {kind_label}: {e}"))?;
    check_cancel(cancel)?;
    let mut titles: Vec<TitleVerdict> = info
        .bundled_titles
        .iter()
        .map(|b| TitleVerdict {
            title_id: b.title_id,
            title_id_hex: b.title_id_hex.clone(),
            ok: true,
            verified_content: 0,
            mismatched_content: 0,
            skipped_content: 0,
        })
        .collect();
    if titles.is_empty() {
        titles.push(TitleVerdict {
            title_id: info.title_id,
            title_id_hex: info.title_id_hex.clone(),
            ok: true,
            verified_content: 0,
            mismatched_content: 0,
            skipped_content: 0,
        });
    }
    Ok(WupVerifyResult {
        kind: format!("{kind_label} (structural; content hashes not checked)"),
        ok: true,
        titles,
    })
}

fn check_cancel(cancel: &CancelToken) -> Result<()> {
    if cancel.is_cancelled() {
        return Err(Cancelled.into());
    }
    Ok(())
}

fn is_loadiine_dir(dir: &Path) -> bool {
    dir.join("code/app.xml").is_file()
        && dir.join("meta/meta.xml").is_file()
        && dir.join("code/cos.xml").is_file()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nintendo::wup::models::tmd::{TmdContentEntry, TmdContentFlags};
    use crate::nintendo::wup::nus::content_stream::decrypt_raw_content;
    use crate::nintendo::wup::nus::fst_parser::{FstCluster, VirtualFile};
    use crate::util::NoProgress;

    struct MemSource {
        bytes: Vec<u8>,
        content_id: u32,
    }
    impl ContentBytesSource for MemSource {
        fn encrypted_content_len(
            &mut self,
            content_id: u32,
        ) -> crate::nintendo::wup::WupResult<u64> {
            assert_eq!(content_id, self.content_id);
            Ok(self.bytes.len() as u64)
        }

        fn read_encrypted_range(
            &mut self,
            content_id: u32,
            offset: u64,
            output: &mut [u8],
        ) -> crate::nintendo::wup::WupResult<()> {
            assert_eq!(content_id, self.content_id);
            let start = usize::try_from(offset)
                .map_err(|_| crate::nintendo::wup::error::WupError::InvalidFst)?;
            let end = start
                .checked_add(output.len())
                .ok_or(crate::nintendo::wup::error::WupError::InvalidFst)?;
            output.copy_from_slice(
                self.bytes
                    .get(start..end)
                    .ok_or(crate::nintendo::wup::error::WupError::InvalidFst)?,
            );
            Ok(())
        }
    }

    struct CancellingSource {
        cancel: CancelToken,
    }

    impl ContentBytesSource for CancellingSource {
        fn encrypted_content_len(&mut self, _: u32) -> crate::nintendo::wup::WupResult<u64> {
            Ok(32)
        }

        fn read_encrypted_range(
            &mut self,
            _: u32,
            _: u64,
            output: &mut [u8],
        ) -> crate::nintendo::wup::WupResult<()> {
            output.fill(0);
            Ok(())
        }

        fn visit_encrypted_content(
            &mut self,
            _: u32,
            visitor: &mut dyn FnMut(&mut [u8]) -> crate::nintendo::wup::WupResult<()>,
        ) -> crate::nintendo::wup::WupResult<()> {
            visitor(&mut [0u8; 16])?;
            self.cancel.cancel();
            visitor(&mut [0u8; 16])
        }
    }

    fn fs_with_one_cluster(hash_mode: FstClusterHashMode) -> VirtualFs {
        VirtualFs {
            offset_factor: 1,
            hash_is_disabled: false,
            clusters: vec![FstCluster {
                offset: 0,
                size: 64,
                owner_title_id: 0,
                group_id: 0,
                hash_mode,
            }],
            files: vec![VirtualFile {
                path: "code/app.xml".to_string(),
                cluster_index: 0,
                file_offset: 0,
                file_size: 64,
                is_shared: false,
            }],
        }
    }

    fn tmd_with_one_content(hash: [u8; 32]) -> WupTmd {
        WupTmd {
            signature_type: 0,
            tmd_version: 1,
            title_id: 0x0005_0000_1010_1000,
            title_type: 0,
            group_id: 0,
            access_rights: 0,
            title_version: 0,
            boot_index: 0,
            content_info_hash: [0u8; 32],
            contents: vec![TmdContentEntry {
                content_id: 7,
                index: 0,
                flags: TmdContentFlags::ENCRYPTED,
                size: 64,
                hash,
            }],
        }
    }

    #[test]
    fn raw_content_matching_tmd_hash_verifies() {
        let key = TitleKey([0x42u8; 16]);
        let encrypted = vec![0u8; 64];
        let decrypted = decrypt_raw_content(encrypted.clone(), &key, 0).unwrap();
        let mut hash = [0u8; 32];
        let digest: [u8; 20] = Sha1::digest(&decrypted).into();
        hash[..20].copy_from_slice(&digest);

        let fs = fs_with_one_cluster(FstClusterHashMode::Raw);
        let tmd = tmd_with_one_content(hash);
        let mut src = MemSource {
            bytes: encrypted,
            content_id: 7,
        };
        let (v, m, s) =
            verify_title_contents(&tmd, &fs, &key, &mut src, &NoProgress, &CancelToken::new())
                .unwrap();
        assert_eq!((v, m, s), (1, 0, 0));
    }

    #[test]
    fn raw_content_wrong_tmd_hash_mismatches() {
        let key = TitleKey([0x42u8; 16]);
        let encrypted = vec![0u8; 64];
        let fs = fs_with_one_cluster(FstClusterHashMode::Raw);
        let tmd = tmd_with_one_content([0xFFu8; 32]);
        let mut src = MemSource {
            bytes: encrypted,
            content_id: 7,
        };
        let (v, m, s) =
            verify_title_contents(&tmd, &fs, &key, &mut src, &NoProgress, &CancelToken::new())
                .unwrap();
        assert_eq!((v, m, s), (0, 1, 0));
    }

    #[test]
    fn hashed_mode_content_is_skipped_not_failed() {
        let key = TitleKey([0x42u8; 16]);
        let fs = fs_with_one_cluster(FstClusterHashMode::HashInterleaved);
        let tmd = tmd_with_one_content([0u8; 32]);
        let mut src = MemSource {
            bytes: vec![0u8; 64],
            content_id: 7,
        };
        let (v, m, s) =
            verify_title_contents(&tmd, &fs, &key, &mut src, &NoProgress, &CancelToken::new())
                .unwrap();
        assert_eq!((v, m, s), (0, 0, 1));
    }

    /// Hands its bytes out in chunks that straddle the 64 KiB blocks.
    struct ChunkedSource(Vec<u8>);

    impl ContentBytesSource for ChunkedSource {
        fn encrypted_content_len(&mut self, _: u32) -> crate::nintendo::wup::WupResult<u64> {
            Ok(self.0.len() as u64)
        }

        fn read_encrypted_range(
            &mut self,
            _: u32,
            _: u64,
            _: &mut [u8],
        ) -> crate::nintendo::wup::WupResult<()> {
            unreachable!("the verifier visits the content")
        }

        fn visit_encrypted_content(
            &mut self,
            _: u32,
            visitor: &mut dyn FnMut(&mut [u8]) -> crate::nintendo::wup::WupResult<()>,
        ) -> crate::nintendo::wup::WupResult<()> {
            self.0.chunks_mut(0x3000).try_for_each(visitor)
        }
    }

    /// The 32-byte TMD hash field over the H3 table `h3`.
    fn tmd_hash(h3: &[u8]) -> [u8; 32] {
        let mut hash = [0u8; 32];
        hash[..20].copy_from_slice(&<[u8; 20]>::from(Sha1::digest(h3)));
        hash
    }

    /// A hashed-mode content of `blocks` blocks under `key` and its H3
    /// table.
    fn hashed_content(key: &TitleKey, blocks: usize) -> (Vec<u8>, Vec<u8>) {
        let sha1 = |bytes: &[u8]| -> [u8; 20] { Sha1::digest(bytes).into() };
        let tables = |hashes: Vec<[u8; 20]>| -> Vec<Vec<u8>> {
            hashes
                .chunks(HASHED_BLOCK_H0_COUNT)
                .map(|hashes| {
                    let mut table = hashes.concat();
                    table.resize(HASH_TABLE_SIZE, 0);
                    table
                })
                .collect()
        };
        let data: Vec<Vec<u8>> = (0..blocks)
            .map(|block| {
                (0..HASHED_BLOCK_SIZE - HASHED_BLOCK_HASH_SIZE)
                    .map(|i| (i * 7 + block) as u8)
                    .collect()
            })
            .collect();
        let h0 = tables(data.iter().map(|data| sha1(data)).collect());
        let h1 = tables(h0.iter().map(|table| sha1(table)).collect());
        let h2 = tables(h1.iter().map(|table| sha1(table)).collect());
        let h3: Vec<u8> = h2.iter().flat_map(|table| sha1(table)).collect();

        let mut content = Vec::with_capacity(blocks * HASHED_BLOCK_SIZE);
        for (block, mut data) in data.into_iter().enumerate() {
            let mut hashes = [
                h0[block / 16].as_slice(),
                &h1[block / 256],
                &h2[block / 4096],
            ]
            .concat();
            hashes.resize(HASHED_BLOCK_HASH_SIZE, 0);
            let at = block % HASHED_BLOCK_H0_COUNT * HASHED_BLOCK_H0_SIZE;
            let iv: [u8; 16] = hashes[at..at + 16].try_into().unwrap();
            crate::util::aes::aes128_cbc_encrypt_nopad(&key.0, &iv, &mut data).unwrap();
            crate::util::aes::aes128_cbc_encrypt_nopad(&key.0, &[0; 16], &mut hashes).unwrap();
            content.extend(hashes);
            content.extend(data);
        }
        (content, h3)
    }

    /// Checks the hashed content 7 that `tmd` lists, hashed-mode included.
    fn check_hashed(
        tmd: &WupTmd,
        source: &mut dyn ContentBytesSource,
        key: &TitleKey,
    ) -> (usize, usize, usize) {
        let check = check_title_contents(
            tmd,
            &fs_with_one_cluster(FstClusterHashMode::HashInterleaved),
            key,
            source,
            true,
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap();
        (check.verified, check.mismatched.len(), check.skipped)
    }

    fn verify_hashed(content: Vec<u8>, hash: [u8; 32], key: &TitleKey) -> (usize, usize, usize) {
        let mut tmd = tmd_with_one_content(hash);
        tmd.contents[0].size = content.len() as u64;
        check_hashed(&tmd, &mut ChunkedSource(content), key)
    }

    #[test]
    fn hashed_content_verifies_up_its_hash_tree() {
        let key = TitleKey([0x42u8; 16]);
        // 17 blocks reach a second H0 table.
        let (content, h3) = hashed_content(&key, 17);
        assert_eq!(verify_hashed(content, tmd_hash(&h3), &key), (1, 0, 0));
    }

    #[test]
    fn hashed_content_verifies_into_a_second_h1_table() {
        let key = TitleKey([0x42u8; 16]);
        // Block 256 opens a second H1 table and reads H2 entry 1.
        let (mut content, h3) = hashed_content(&key, 257);
        assert_eq!(
            verify_hashed(content.clone(), tmd_hash(&h3), &key),
            (1, 0, 0)
        );
        content[256 * HASHED_BLOCK_SIZE + HASHED_BLOCK_HASH_SIZE + 0x100] ^= 1;
        assert_eq!(verify_hashed(content, tmd_hash(&h3), &key), (0, 1, 0));
    }

    #[test]
    fn hashed_content_with_a_flipped_data_byte_mismatches() {
        let key = TitleKey([0x42u8; 16]);
        let (mut content, h3) = hashed_content(&key, 17);
        content[16 * HASHED_BLOCK_SIZE + HASHED_BLOCK_HASH_SIZE + 0x100] ^= 1;
        assert_eq!(verify_hashed(content, tmd_hash(&h3), &key), (0, 1, 0));
    }

    #[test]
    fn hashed_content_with_a_flipped_hash_area_byte_mismatches() {
        let key = TitleKey([0x42u8; 16]);
        let (mut content, h3) = hashed_content(&key, 17);
        // The H2 table of block 1, which no other block reads.
        content[HASHED_BLOCK_SIZE + 2 * HASH_TABLE_SIZE + 4] ^= 1;
        assert_eq!(verify_hashed(content, tmd_hash(&h3), &key), (0, 1, 0));
    }

    #[test]
    fn h2_tables_fold_into_one_h3_entry_per_group() {
        let table = |byte: u8| [byte; HASH_TABLE_SIZE];
        let fold = |tables: &[[u8; HASH_TABLE_SIZE]]| {
            let mut h2 = [0u8; HASH_TABLE_SIZE];
            let mut h3 = Vec::new();
            let agree = (0u64..)
                .zip(tables)
                .map(|(index, table)| fold_h2(table, index, 2, &mut h2, &mut h3))
                .collect::<Vec<_>>();
            (agree, h3)
        };
        let entry = |byte: u8| <[u8; 20]>::from(Sha1::digest(table(byte)));

        let (agree, h3) = fold(&[table(1), table(1), table(2), table(2)]);
        assert_eq!(agree, [true; 4]);
        assert_eq!(h3, [entry(1), entry(2)].concat());
        let (agree, _) = fold(&[table(1), table(1), table(2), table(3)]);
        assert_eq!(agree, [true, true, true, false]);
    }

    #[test]
    fn a_dump_h3_table_with_an_extra_entry_stands_in_only_when_it_agrees() {
        // Exactly 4096 blocks give one computed H3 entry; the dump lists a
        // second one, and the TMD hash covers the dump's table.
        let entry = |byte: u8| -> [u8; 20] { Sha1::digest([byte; HASH_TABLE_SIZE]).into() };
        let computed = entry(1).to_vec();
        let dump = [entry(1), entry(0)].concat();
        let hash = tmd_hash(&dump);
        let check = |dump: Option<Vec<u8>>, hash: &[u8; 32]| {
            h3_check(&computed, &hash[..20], 4096, || Ok(dump)).unwrap()
        };

        assert_eq!(check(Some(dump.clone()), &hash), H3Check::Matches);
        let disagrees = [entry(2), entry(0)].concat();
        assert_eq!(
            check(Some(disagrees.clone()), &tmd_hash(&disagrees)),
            H3Check::Mismatch
        );
        let ragged = [dump.as_slice(), &[0]].concat();
        assert_eq!(
            check(Some(ragged.clone()), &tmd_hash(&ragged)),
            H3Check::Mismatch
        );
    }

    #[test]
    fn without_its_h3_file_only_an_exact_multiple_of_4096_blocks_goes_unconfirmed() {
        let computed = <[u8; 20]>::from(Sha1::digest([1u8; HASH_TABLE_SIZE])).to_vec();
        let hash = tmd_hash(&[computed.as_slice(), &[0; 20]].concat());
        let check = |blocks: u64, dump: Option<Vec<u8>>| {
            h3_check(&computed, &hash[..20], blocks, || Ok(dump)).unwrap()
        };

        assert_eq!(check(4096, None), H3Check::Unconfirmed);
        assert_eq!(check(8192, None), H3Check::Unconfirmed);
        assert_eq!(check(4095, None), H3Check::Mismatch);
        assert_eq!(check(4097, None), H3Check::Mismatch);
        assert_eq!(check(0, None), H3Check::Mismatch);
        assert_eq!(check(4096, Some(vec![0xEE; 40])), H3Check::Mismatch);
    }

    /// Checks the hashed content 7 in `dir` against `hash`, the dump's
    /// `00000007.h3` included.
    fn verify_hashed_in(dir: &Path, hash: [u8; 32], key: &TitleKey) -> (usize, usize, usize) {
        let mut tmd = tmd_with_one_content(hash);
        tmd.contents[0].size = std::fs::metadata(dir.join("00000007.app")).unwrap().len();
        check_hashed(&tmd, &mut DirectoryContentSource::new(dir), key)
    }

    #[test]
    fn a_dump_h3_file_with_an_extra_entry_lets_its_content_verify() {
        let key = TitleKey([0x42u8; 16]);
        let dir = tempfile::tempdir().unwrap();
        let (content, h3) = hashed_content(&key, 2);
        std::fs::write(dir.path().join("00000007.app"), content).unwrap();
        let dump = [h3.as_slice(), &[0; 20]].concat();
        std::fs::write(dir.path().join("00000007.h3"), &dump).unwrap();

        assert_eq!(
            verify_hashed_in(dir.path(), tmd_hash(&dump), &key),
            (1, 0, 0)
        );
        std::fs::remove_file(dir.path().join("00000007.h3")).unwrap();
        assert_eq!(
            verify_hashed_in(dir.path(), tmd_hash(&dump), &key),
            (0, 1, 0)
        );
    }

    #[test]
    fn a_corrupt_dump_h3_file_does_not_fail_a_content_its_blocks_vouch_for() {
        let key = TitleKey([0x42u8; 16]);
        let dir = tempfile::tempdir().unwrap();
        let (content, h3) = hashed_content(&key, 2);
        std::fs::write(dir.path().join("00000007.app"), content).unwrap();
        std::fs::write(dir.path().join("00000007.h3"), [0xEE; 20]).unwrap();

        assert_eq!(verify_hashed_in(dir.path(), tmd_hash(&h3), &key), (1, 0, 0));
    }

    #[test]
    fn a_short_hashed_content_mismatches() {
        let key = TitleKey([0x42u8; 16]);
        let (mut content, h3) = hashed_content(&key, 2);
        let size = content.len() as u64;
        content.truncate(HASHED_BLOCK_SIZE);
        let mut tmd = tmd_with_one_content(tmd_hash(&h3));
        tmd.contents[0].size = size;
        assert_eq!(
            check_hashed(&tmd, &mut ChunkedSource(content), &key),
            (0, 1, 0)
        );
    }

    #[test]
    fn raw_content_stops_between_streamed_chunks() {
        let cancel = CancelToken::new();
        let mut source = CancellingSource {
            cancel: cancel.clone(),
        };
        let result = verify_title_contents(
            &tmd_with_one_content([0u8; 32]),
            &fs_with_one_cluster(FstClusterHashMode::Raw),
            &TitleKey([0u8; 16]),
            &mut source,
            &NoProgress,
            &cancel,
        );
        assert!(matches!(
            result.unwrap_err().downcast_ref::<WupError>(),
            Some(WupError::Cancelled(_))
        ));
    }
}
