//! PS3 ISO decryption: turn an encrypted disc image into a decrypted
//! ISO using the per-disc data key.
//!
//! The disc alternates plain and encrypted sector regions (see
//! [`region`]). Plain regions, including the sector 0 region table, are
//! copied byte-for-byte; encrypted regions are AES-128-CBC decrypted a
//! sector at a time. The output covers the sector span the region table
//! describes; trailing padding past it is not copied.
//!
//! CHD compression reads a PS3 ISO through [`plan_chd_source`], which
//! refuses an image that is still encrypted and can decrypt it on the fly.
//!
//! [`to_zar`] packs a disc folder, the unpacked files of a disc, into the
//! ZArchive an emulator mounts. [`extract_zar`] writes the folder back.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use log::info;

use crate::disc::cd::IO_BUFFER_SIZE;
use crate::util::iso9660::SectorSource;
use crate::util::{BYTES_PER_MB, CancelToken, Cancelled, ProgressReporter, run_scratch_write};

pub mod error;
pub mod info;

pub(crate) mod crypto;
pub(crate) mod embedded_keys;
pub(crate) mod folder;
pub(crate) mod fs;
pub(crate) mod key;
pub(crate) mod region;
pub(crate) mod sfb;
pub(crate) mod worker;

pub use error::{Ps3Error, Ps3Result};
pub use folder::{
    extract_zar, find_disc_folders, is_disc_folder, is_disc_zar, read_folder_info, to_zar,
    verify_zar,
};
pub use info::{Ps3Info, Ps3Source, read_ps3_info};
pub use key::{Ps3Key, Ps3KeySource, ps3_info_key};

use crypto::decrypt_sector;
pub use region::{Region, SECTOR_SIZE, parse_region_table};
use worker::{Ps3DecryptWork, Ps3DecryptedOut, make_ps3_decrypt_workers};

/// Sectors per chunk handed to a worker. Bounds per-item memory while
/// keeping the pool fed.
const CHUNK_SECTORS: u32 = 512;

/// Distinct byte values at or above which a sector counts as ciphertext.
/// A random 2048-byte sector hits all 256 values with overwhelming
/// probability; filesystem plaintext stays far below.
const CIPHERTEXT_DISTINCT_BYTES: usize = 250;

/// Files whose first sector starts with a fixed magic on a decrypted disc.
const MAGIC_FILES: [(&str, &[u8]); 2] = [
    ("PS3_GAME/LICDIR/LIC.DAT", b"PS3LICDA"),
    ("PS3_GAME/USRDIR/EBOOT.BIN", b"SCE"),
];

/// Magic bytes that tell a key apart on their own, as `LIC.DAT`'s do. A
/// key that only yields a shorter magic must pass the sample probe too.
const STRONG_MAGIC_LEN: usize = 8;

/// Marker a 3k3y dump of an encrypted disc carries at byte [`MARKER_AT`].
const MARKER_3K3Y: &[u8; 16] = b"Encrypted 3K BLD";
const MARKER_AT: usize = 0xF70;

/// Bytes of a 3k3y image that hold its watermark; they read as zero on the
/// disc itself.
const WATERMARK: Range<u64> = MARKER_AT as u64..0x1070;

/// Default output path for a PS3 decrypt. Input and output are both
/// `.iso`, so the default can't reuse the input's name.
pub fn derive_decrypted_path(input: &Path) -> PathBuf {
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("out");
    input.with_file_name(format!("{stem}.decrypted.iso"))
}

fn looks_like_ciphertext(sector: &[u8; SECTOR_SIZE]) -> bool {
    let mut seen = [false; 256];
    for &b in sector.iter() {
        seen[b as usize] = true;
    }
    seen.iter().filter(|s| **s).count() >= CIPHERTEXT_DISTINCT_BYTES
}

/// Whether `sector` reads as AES-CBC ciphertext: high byte diversity and
/// no repeated 16-byte block. Ciphertext repeats a block with negligible
/// odds, while zero padding and other plaintext runs always do.
fn reads_as_ciphertext(sector: &[u8; SECTOR_SIZE]) -> bool {
    let mut seen = std::collections::HashSet::with_capacity(SECTOR_SIZE / 16);
    looks_like_ciphertext(sector) && sector.as_chunks::<16>().0.iter().all(|b| seen.insert(*b))
}

/// Sectors the pre-flight probe inspects.
const PROBE_SAMPLES: usize = 8;

/// Encrypted region ends a clear image is checked at. Each one costs a
/// sector decrypt per key candidate.
const END_SAMPLES: usize = 16;

/// LBAs to probe: the first sector of each encrypted region in order,
/// then, while short of [`PROBE_SAMPLES`], evenly spaced sectors inside
/// the first encrypted region.
fn probe_sample_lbas(regions: &[Region]) -> Vec<u32> {
    let mut lbas: Vec<u32> = regions
        .iter()
        .filter(|r| !r.plain)
        .map(|r| r.start)
        .take(PROBE_SAMPLES)
        .collect();
    if let Some(first) = regions.iter().find(|r| !r.plain) {
        let span = (first.last - first.start + 1) as u64;
        for i in 1..PROBE_SAMPLES as u64 {
            if lbas.len() == PROBE_SAMPLES {
                break;
            }
            let lba = (first.start as u64 + span * i / PROBE_SAMPLES as u64).min(first.last as u64)
                as u32;
            if !lbas.contains(&lba) {
                lbas.push(lba);
            }
        }
    }
    lbas
}

/// Pre-flight check over [`PROBE_SAMPLES`] spread encrypted sectors: two
/// or more raw samples reading as plaintext (or the one sample there is,
/// when only one was taken) means the image was decrypted before, and a
/// key that leaves every sample looking like noise is the wrong key.
///
/// The test is byte diversity only, so both verdicts can still be wrong
/// in principle. A correct key looks like [`Ps3Error::KeyMismatch`] when
/// every sampled sector decrypts to compressed or re-encrypted payload
/// (PSARC, EDAT, SELF), which stays high-diversity after decryption; an
/// already-decrypted disc looks encrypted the same way, and is then
/// reported as a key mismatch rather than [`Ps3Error::AlreadyDecrypted`].
/// Both need every sample to miss ordinary filesystem plaintext at once.
/// Spreading the samples across distinct encrypted regions, and across
/// the first region when there are few, makes that unlikely: acceptance
/// needs only one low-diversity sample, and a whole disc of nothing but
/// packed payload at eight separated offsets is not a real layout.
/// Requiring at least two low-diversity raw samples before declaring the
/// disc already decrypted keeps a single anomalous sector from flipping
/// the whole verdict.
fn probe_key_against_samples<S: SectorSource>(
    src: &mut S,
    regions: &[Region],
    key: &Ps3Key,
) -> Ps3Result<()> {
    let samples = encrypted_samples(src, regions)?;
    key_decrypts_a_sample(&samples, key)
}

/// The raw sectors at `lbas`.
fn read_samples<S: SectorSource>(
    src: &mut S,
    lbas: impl IntoIterator<Item = u32>,
) -> Ps3Result<Vec<(u32, [u8; SECTOR_SIZE])>> {
    lbas.into_iter()
        .map(|lba| {
            let mut sector = [0u8; SECTOR_SIZE];
            src.read_sector(lba, &mut sector)?;
            Ok((lba, sector))
        })
        .collect()
}

/// The raw probe samples of `regions`' encrypted sectors that read as
/// ciphertext, or [`Ps3Error::AlreadyDecrypted`] when the samples read as
/// plaintext.
fn encrypted_samples<S: SectorSource>(
    src: &mut S,
    regions: &[Region],
) -> Ps3Result<Vec<(u32, [u8; SECTOR_SIZE])>> {
    let samples = read_samples(src, probe_sample_lbas(regions))?;
    let low_diversity_raw = samples
        .iter()
        .filter(|(_, sector)| !looks_like_ciphertext(sector))
        .count();
    // A single anomalous raw sector isn't enough to call the whole disc
    // decrypted, unless it's the only sample taken.
    if samples.is_empty()
        || low_diversity_raw >= 2
        || (samples.len() == 1 && low_diversity_raw == 1)
    {
        return Err(Ps3Error::AlreadyDecrypted);
    }
    Ok(ciphertext_only(samples))
}

/// The `samples` that read as ciphertext. Only these can tell a key:
/// CBC-decrypting repeated plaintext blocks, such as zero padding, also
/// yields repeated blocks.
fn ciphertext_only(mut samples: Vec<(u32, [u8; SECTOR_SIZE])>) -> Vec<(u32, [u8; SECTOR_SIZE])> {
    samples.retain(|(_, sector)| reads_as_ciphertext(sector));
    samples
}

/// Accepts `key` once it turns one of `samples`, which read as ciphertext
/// (see [`ciphertext_only`]), into plaintext.
fn key_decrypts_a_sample(samples: &[(u32, [u8; SECTOR_SIZE])], key: &Ps3Key) -> Ps3Result<()> {
    for &(lba, mut sector) in samples {
        decrypt_sector(&key.0, lba, &mut sector);
        if !reads_as_ciphertext(&sector) {
            return Ok(());
        }
    }
    Err(Ps3Error::KeyMismatch)
}

/// Reads and parses the sector 0 region table of `file`.
fn read_region_table(file: &File) -> Ps3Result<(Vec<Region>, u32)> {
    let mut src = file;
    let mut sector0 = [0u8; SECTOR_SIZE];
    src.read_sector(0, &mut sector0)?;
    parse_region_table(&sector0)
}

/// Checks that `file` covers the `total_sectors` span of its region table.
/// Trailing padding past that span is allowed and ignored.
fn check_table_span(file: &File, total_sectors: u32) -> Ps3Result<()> {
    let input_size = file.metadata()?.len();
    let expected_size = total_sectors as u64 * SECTOR_SIZE as u64;
    if input_size < expected_size {
        return Err(Ps3Error::InvalidRegionTable(format!(
            "input size {input_size} is smaller than the region table total {expected_size} (total_sectors={total_sectors})"
        )));
    }
    Ok(())
}

/// The region holding `lba`, or `None` past the region table span.
fn region_of(regions: &[Region], lba: u32) -> Option<&Region> {
    regions.get(regions.partition_point(|r| r.last < lba))
}

/// Plans a CHD compress of the PS3 ISO at `path`. `Ok(None)` means the
/// image compresses as is; otherwise the reader yields the decrypted disc.
/// `key` says where to look for the disc key, beside `path` when `None`.
/// `decrypt` requests decryption; without it an image that needs
/// decrypting is refused. The first key candidate that passes the checks
/// below is used.
///
/// An unmarked image without a valid region table has nothing to decrypt and
/// compresses as is. A file in [`MAGIC_FILES`] whose first sector lies in an
/// encrypted region is clear when it carries its magic and encrypted when it
/// reads as ciphertext. One that does neither was replaced, such as an
/// `EBOOT.BIN` swapped for a plain ELF, or damaged, and the disc is never
/// decrypted over it. Unless a file is clear or encrypted, the byte-diversity
/// probe of the encrypted regions decides. A key must restore the magic of
/// every encrypted file and, unless one of them is [`STRONG_MAGIC_LEN`] bytes
/// long, also pass the probe. The 3k3y marker is a separate signal that needs
/// no key, only the watermark zeroed. When an image reads as clear, no key
/// candidate may decrypt a first or last sector of an encrypted region into
/// plaintext, and a marked one keeps its watermark when those sectors are
/// missing or look encrypted and no candidate can check them.
///
/// # Errors
/// Returns [`Ps3Error::StillEncrypted`] for an encrypted image, or a marked
/// one without a valid table, without `decrypt`, [`Ps3Error::PartlyDecrypted`]
/// when the magic files disagree with each other or with the probe, or a clear
/// image still holds ciphertext, [`Ps3Error::InvalidRegionTable`] when a
/// marked image has no valid table, [`Ps3Error::KeyMissing`] when a key is
/// needed and none is found, [`Ps3Error::KeyMismatch`] (or
/// [`Ps3Error::KeyNotInFile`] for a `--key` file) when every key leaves a
/// magic file without its magic or no probe sample turns into plaintext, and
/// key file or I/O errors.
pub(crate) fn plan_chd_source(
    path: &Path,
    key: Option<&Ps3KeySource>,
    decrypt: bool,
) -> Ps3Result<Option<Ps3DiscReader>> {
    let mut file = File::open(path)?;
    let mut src = &file;

    let mut sector = [0u8; SECTOR_SIZE];
    let marker_at = MARKER_AT % SECTOR_SIZE;
    let marked = src
        .read_sector((MARKER_AT / SECTOR_SIZE) as u32, &mut sector)
        .is_ok()
        && sector[marker_at..marker_at + MARKER_3K3Y.len()] == *MARKER_3K3Y;

    let (regions, total_sectors) = match read_region_table(&file) {
        Ok(table) => table,
        Err(Ps3Error::InvalidRegionTable(_)) if !marked => return Ok(None),
        Err(Ps3Error::InvalidRegionTable(_)) if !decrypt => {
            return Err(Ps3Error::StillEncrypted);
        }
        Err(e) => return Err(e),
    };

    let mut clear = false;
    let mut replaced = false;
    let mut encrypted = Vec::new();
    for (file_path, magic) in MAGIC_FILES {
        let Some(lba) = fs::file_start_lba(&mut src, file_path).ok().flatten() else {
            continue;
        };
        if region_of(&regions, lba).is_some_and(|r| !r.plain)
            && src.read_sector(lba, &mut sector).is_ok()
        {
            if sector.starts_with(magic) {
                clear = true;
            } else if reads_as_ciphertext(&sector) {
                encrypted.push((lba, sector, magic));
            } else {
                replaced = true;
            }
        }
    }
    // Decrypting every encrypted region would garble the clear file.
    if (clear || replaced) && !encrypted.is_empty() {
        return Err(Ps3Error::PartlyDecrypted);
    }
    let samples = if clear {
        None
    } else {
        match encrypted_samples(&mut &file, &regions) {
            Ok(samples)
                if !replaced
                    && (encrypted.is_empty()
                        || samples.len() == probe_sample_lbas(&regions).len()) =>
            {
                Some(samples)
            }
            Err(Ps3Error::AlreadyDecrypted) if encrypted.is_empty() => None,
            // Decrypting would garble the replaced file or the sectors the
            // samples found clear.
            Ok(_) | Err(Ps3Error::AlreadyDecrypted) => return Err(Ps3Error::PartlyDecrypted),
            Err(e) => return Err(e),
        }
    };
    let needs_key = !encrypted.is_empty() || samples.is_some();

    // A marked image that reads as clear, such as a 3k3y dump after `ps3
    // decrypt`, needs no key, but still gets the end check below.
    if !decrypt {
        if needs_key {
            return Err(Ps3Error::StillEncrypted);
        }
        if !marked {
            return Ok(None);
        }
    }
    let key_source = key
        .cloned()
        .unwrap_or_else(|| Ps3KeySource::new(path, path, None));
    let candidates = key::candidates(&key_source, key::title_id(&file).as_deref())?;
    let key = if !needs_key {
        // A disc decrypted only part of the way would otherwise lose the
        // rest, and with a marker its watermark, to a clear verdict. Where
        // a sequential decrypt stopped, a region's last sector is still
        // encrypted, and so is every region after it, so the last regions
        // are enough to sample.
        let ends = regions
            .iter()
            .rev()
            .filter(|r| !r.plain)
            .flat_map(|r| [r.start, r.last])
            .take(END_SAMPLES);
        let samples = read_samples(&mut &file, ends).map(ciphertext_only);
        if let Ok(samples) = &samples
            && key::pick(&key_source, &candidates, |key| {
                key_decrypts_a_sample(samples, key).is_ok()
            })
            .is_ok()
        {
            return Err(Ps3Error::PartlyDecrypted);
        }
        // The watermark holds the 3k3y key data, so it is zeroed only once
        // a key meant for this disc found no partial decrypt or the ends
        // read as plaintext; another disc's key proves nothing here. Ends
        // that look encrypted with no such key may be packed payload or
        // regions still encrypted, so the image then compresses as is,
        // watermark included.
        // So does an image cut off before its ends.
        let checked = samples.is_ok_and(|samples| {
            samples.is_empty() || candidates.iter().any(|candidate| candidate.targeted)
        });
        if !marked || !checked {
            return Ok(None);
        }
        None
    } else {
        // EBOOT.BIN's magic alone lets about one wrong key in 2^24 through.
        let strong_magic = encrypted
            .iter()
            .any(|&(_, _, magic)| magic.len() >= STRONG_MAGIC_LEN);
        Some(
            key::pick(&key_source, &candidates, |key| {
                encrypted.iter().all(|&(lba, mut sector, magic)| {
                    decrypt_sector(&key.0, lba, &mut sector);
                    sector.starts_with(magic)
                }) && (strong_magic
                    || samples
                        .as_deref()
                        .is_some_and(|samples| key_decrypts_a_sample(samples, key).is_ok()))
            })?
            .key,
        )
    };

    let size = match key {
        Some(_) => {
            check_table_span(&file, total_sectors)?;
            total_sectors as u64 * SECTOR_SIZE as u64
        }
        // A clear image loses nothing past a table that ends too early.
        None => file.metadata()?.len(),
    };
    file.rewind()?;
    Ok(Some(Ps3DiscReader {
        inner: BufReader::with_capacity(IO_BUFFER_SIZE, file),
        regions,
        key,
        marked,
        size,
        pos: 0,
        sector: [0; SECTOR_SIZE],
    }))
}

/// Whether the PS3 ISO at `path` compresses to CHD without decrypting it.
/// Only a partly decrypted 3k3y image takes a disc key from `key` to tell.
///
/// # Errors
/// The refusals of [`plan_chd_source`] without `decrypt`:
/// [`Ps3Error::StillEncrypted`], [`Ps3Error::PartlyDecrypted`], and key file
/// or I/O errors.
pub(crate) fn check_decrypted(path: &Path, key: &Ps3KeySource) -> Ps3Result<()> {
    plan_chd_source(path, Some(key), false).map(drop)
}

/// Sequential reader over a PS3 ISO that yields the disc as a decrypted
/// image: encrypted regions decrypted and the stream cut at the region table
/// span when a key is in play, and the 3k3y watermark zeroed.
pub(crate) struct Ps3DiscReader {
    inner: BufReader<File>,
    regions: Vec<Region>,
    key: Option<Ps3Key>,
    marked: bool,
    size: u64,
    pos: u64,
    /// The sector under `pos` when a read stopped inside it.
    sector: [u8; SECTOR_SIZE],
}

impl Ps3DiscReader {
    /// Bytes the reader yields in total.
    pub(crate) fn size(&self) -> u64 {
        self.size
    }

    fn fix_sector(&self, lba: u32, sector: &mut [u8; SECTOR_SIZE]) {
        if let Some(key) = &self.key
            && region_of(&self.regions, lba).is_some_and(|r| !r.plain)
        {
            decrypt_sector(&key.0, lba, sector);
        }
        if self.marked {
            let start = lba as u64 * SECTOR_SIZE as u64;
            let lo = WATERMARK.start.max(start);
            let hi = WATERMARK.end.min(start + SECTOR_SIZE as u64);
            if lo < hi {
                sector[(lo - start) as usize..(hi - start) as usize].fill(0);
            }
        }
    }
}

impl Read for Ps3DiscReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.size || out.is_empty() {
            return Ok(0);
        }
        let lba = (self.pos / SECTOR_SIZE as u64) as u32;
        let at = (self.pos % SECTOR_SIZE as u64) as usize;
        let n = if at == 0 && out.len() >= SECTOR_SIZE {
            let left = ((self.size - self.pos) / SECTOR_SIZE as u64) as usize;
            let n = (out.len() / SECTOR_SIZE).min(left) * SECTOR_SIZE;
            self.inner.read_exact(&mut out[..n])?;
            let (sectors, _) = out[..n].as_chunks_mut::<SECTOR_SIZE>();
            for (i, sector) in sectors.iter_mut().enumerate() {
                self.fix_sector(lba + i as u32, sector);
            }
            n
        } else {
            if at == 0 {
                let mut sector = [0u8; SECTOR_SIZE];
                self.inner.read_exact(&mut sector)?;
                self.fix_sector(lba, &mut sector);
                self.sector = sector;
            }
            let n = (SECTOR_SIZE - at).min(out.len());
            out[..n].copy_from_slice(&self.sector[at..at + n]);
            n
        };
        self.pos += n as u64;
        Ok(n)
    }
}

#[derive(Debug, Clone, Copy)]
struct Chunk {
    start_lba: u32,
    sectors: u32,
    plain: bool,
}

/// Split the regions into worker chunks of at most [`CHUNK_SECTORS`]
/// sectors, never straddling a region boundary.
///
/// The `r.last - lba + 1` and `lba += sectors` arithmetic cannot
/// overflow: [`parse_region_table`] rejects a region ending at
/// `u32::MAX`.
fn build_chunks(regions: &[Region]) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    for r in regions {
        let mut lba = r.start;
        while lba <= r.last {
            let remaining = r.last - lba + 1;
            let sectors = remaining.min(CHUNK_SECTORS);
            chunks.push(Chunk {
                start_lba: lba,
                sectors,
                plain: r.plain,
            });
            lba += sectors;
        }
    }
    chunks
}

/// Decrypt a PS3 ISO with the first disc key from `key` that turns a
/// sampled encrypted sector into plaintext (with `skip_probe`, the key
/// meant for this disc), observing `cancel` at every chunk boundary. On
/// cancel the partial output is removed and a pre-existing overwrite
/// target is left untouched (the writer targets a sibling temp file that
/// is renamed into place only on success). Returns the key file the key
/// came from, `None` for the embedded table.
///
/// # Errors
/// Key lookup errors such as [`Ps3Error::AlreadyDecrypted`],
/// [`Ps3Error::KeyMissing`] and [`Ps3Error::KeyMismatch`], region table
/// and I/O errors, and [`Cancelled`].
pub async fn decrypt_ps3_iso(
    progress: &dyn ProgressReporter,
    input_path: PathBuf,
    output_path: PathBuf,
    key: Ps3KeySource,
    force: bool,
    // Escape hatch for probe false positives on discs whose sampled sectors are all packed payload.
    skip_probe: bool,
    cancel: CancelToken,
) -> Ps3Result<Option<PathBuf>> {
    let preexisting = tokio::fs::metadata(&output_path).await.is_ok();
    if preexisting && !force {
        return Err(Ps3Error::OutputAlreadyExists);
    }

    let peek_path = input_path.clone();
    let (regions, total_sectors, (key, key_file)) = tokio::task::spawn_blocking(move || {
        let file = File::open(&peek_path)?;
        let (regions, total_sectors) = read_region_table(&file)?;
        check_table_span(&file, total_sectors)?;
        let key = key::resolve_ps3_key(&file, &regions, &key, skip_probe)?;
        Ps3Result::Ok((regions, total_sectors, key))
    })
    .await??;
    let expected_size = total_sectors as u64 * SECTOR_SIZE as u64;

    let total_mb = expected_size as f64 / BYTES_PER_MB;
    progress.start(
        expected_size,
        &format!("Decrypting PS3 ISO ({total_sectors} sectors, ~{total_mb:.2} MB)"),
    );

    let chunks = build_chunks(&regions);
    let input_owned = input_path.clone();
    run_scratch_write(
        &output_path,
        force,
        progress,
        &cancel,
        move |out_file, bytes_done, cancel| -> Ps3Result<()> {
            use crate::util::worker_pool::{Pool, drive, parallelism};

            let in_file = std::fs::File::open(&input_owned)?;
            let mut reader = std::io::BufReader::with_capacity(IO_BUFFER_SIZE, in_file);
            let mut writer = std::io::BufWriter::with_capacity(IO_BUFFER_SIZE, out_file);

            let workers = make_ps3_decrypt_workers(parallelism(), key.0);
            let pool: Pool<Ps3DecryptWork, Ps3DecryptedOut, Ps3Error> = Pool::spawn(workers);

            let total = chunks.len() as u64;
            let result = drive(
                &pool,
                total,
                parallelism() * 2,
                |seq| -> Ps3Result<Ps3DecryptWork> {
                    if cancel.is_cancelled() {
                        return Err(Cancelled.into());
                    }
                    let chunk = chunks[seq as usize];
                    let mut bytes = vec![0u8; chunk.sectors as usize * SECTOR_SIZE];
                    reader.read_exact(&mut bytes)?;
                    Ok(Ps3DecryptWork {
                        start_lba: chunk.start_lba,
                        plain: chunk.plain,
                        bytes,
                    })
                },
                |_seq, out: Ps3DecryptedOut| -> Ps3Result<()> {
                    let len = out.bytes.len() as u64;
                    writer.write_all(&out.bytes)?;
                    bytes_done.fetch_add(len, Ordering::Relaxed);
                    Ok(())
                },
            );
            pool.shutdown();
            result?;

            writer.flush()?;
            Ok(())
        },
    )
    .await?;

    info!(
        "Decrypted: {:.2} MB PS3 ISO from {}",
        total_mb,
        input_path.display()
    );
    Ok(key_file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::NoProgress;
    use crypto::{decrypt_sector, encrypt_sector};
    use fs::tests::{EBOOT_LBA, LIC_LBA, build_ps3_game_iso};

    #[test]
    fn region_table_parses_plain_enc_plain() {
        let mut sector0 = vec![0u8; SECTOR_SIZE];
        sector0[0..4].copy_from_slice(&2u32.to_be_bytes());
        for (i, v) in [1u32, 4, 4].iter().enumerate() {
            let off = 0x0C + i * 4;
            sector0[off..off + 4].copy_from_slice(&v.to_be_bytes());
        }

        let (regions, total) = parse_region_table(&sector0).unwrap();
        assert_eq!(
            regions,
            vec![
                Region {
                    start: 0,
                    last: 1,
                    plain: true
                },
                Region {
                    start: 2,
                    last: 3,
                    plain: false
                },
                Region {
                    start: 4,
                    last: 4,
                    plain: true
                },
            ]
        );
        assert_eq!(total, 5);
    }

    /// Sector 0 for `N` plain regions with the given raw table entries.
    fn region_table_sector(n: u32, entries: &[u32]) -> Vec<u8> {
        let mut sector0 = vec![0u8; SECTOR_SIZE];
        sector0[0..4].copy_from_slice(&n.to_be_bytes());
        for (i, v) in entries.iter().enumerate() {
            let off = 0x0C + i * 4;
            sector0[off..off + 4].copy_from_slice(&v.to_be_bytes());
        }
        sector0
    }

    /// A 5-sector image: plain 0..=1, encrypted 2..=3, plain 4. Returns
    /// the image plus the plaintext of the two encrypted sectors.
    fn synthetic_image(key: &Ps3Key) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let mut image = region_table_sector(2, &[1, 4, 4]);
        image.resize(5 * SECTOR_SIZE, 0);
        for (i, b) in image[SECTOR_SIZE..2 * SECTOR_SIZE].iter_mut().enumerate() {
            *b = (i % 251) as u8;
        }
        for (i, b) in image[4 * SECTOR_SIZE..5 * SECTOR_SIZE]
            .iter_mut()
            .enumerate()
        {
            *b = (i % 97) as u8;
        }
        // Low byte diversity so the decrypted sectors read as plaintext.
        let plain2: Vec<u8> = (0..SECTOR_SIZE).map(|i| (i % 16) as u8).collect();
        let plain3: Vec<u8> = (0..SECTOR_SIZE).map(|i| (i % 7) as u8).collect();
        image[2 * SECTOR_SIZE..3 * SECTOR_SIZE].copy_from_slice(&plain2);
        image[3 * SECTOR_SIZE..4 * SECTOR_SIZE].copy_from_slice(&plain3);
        encrypt_sector(&key.0, 2, &mut image[2 * SECTOR_SIZE..3 * SECTOR_SIZE]);
        encrypt_sector(&key.0, 3, &mut image[3 * SECTOR_SIZE..4 * SECTOR_SIZE]);
        (image, plain2, plain3)
    }

    /// A high-diversity sector, standing in for compressed or already
    /// encrypted payload that stays ciphertext-like after decryption.
    fn noisy_sector(seed: u64) -> Vec<u8> {
        let mut state = seed | 1;
        (0..SECTOR_SIZE)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u8
            })
            .collect()
    }

    /// An 18-sector image: plain 0, encrypted 1..=16, plain 17. `fill`
    /// supplies each encrypted sector's plaintext by LBA; the sectors are
    /// left as plaintext unless `key` is given.
    fn spread_image(key: Option<&Ps3Key>, fill: impl Fn(u32) -> Vec<u8>) -> Vec<u8> {
        let mut image = region_table_sector(2, &[0, 17, 17]);
        image.resize(18 * SECTOR_SIZE, 0);
        for lba in 1..=16u32 {
            let off = lba as usize * SECTOR_SIZE;
            image[off..off + SECTOR_SIZE].copy_from_slice(&fill(lba));
            if let Some(key) = key {
                encrypt_sector(&key.0, lba, &mut image[off..off + SECTOR_SIZE]);
            }
        }
        image
    }

    #[test]
    fn probe_samples_spread_across_the_first_encrypted_region() {
        let (regions, _) = parse_region_table(&region_table_sector(2, &[0, 17, 17])).unwrap();
        assert_eq!(probe_sample_lbas(&regions), vec![1, 3, 5, 7, 9, 11, 13, 15]);
    }

    #[test]
    fn probe_samples_dedupe_tiny_encrypted_regions() {
        let one_sector = [
            Region {
                start: 0,
                last: 4,
                plain: true,
            },
            Region {
                start: 5,
                last: 5,
                plain: false,
            },
        ];
        assert_eq!(probe_sample_lbas(&one_sector), vec![5]);

        let two_sector = [
            Region {
                start: 0,
                last: 9,
                plain: true,
            },
            Region {
                start: 10,
                last: 11,
                plain: false,
            },
        ];
        assert_eq!(probe_sample_lbas(&two_sector), vec![10, 11]);
    }

    #[test]
    fn probe_samples_cap_at_eight_across_many_encrypted_regions() {
        let regions: Vec<Region> = (0..10u32)
            .map(|i| Region {
                start: i,
                last: i,
                plain: false,
            })
            .collect();
        assert_eq!(probe_sample_lbas(&regions), vec![0, 1, 2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn region_table_rejects_entry_ending_at_last_sector() {
        let sector0 = region_table_sector(1, &[u32::MAX]);
        assert!(matches!(
            parse_region_table(&sector0),
            Err(Ps3Error::InvalidRegionTable(_))
        ));
    }

    #[test]
    fn region_table_rejects_non_monotonic_entry() {
        // Plain 0..=5, then an encrypted entry that ends at sector 2.
        let sector0 = region_table_sector(2, &[5, 3, 10]);
        assert!(matches!(
            parse_region_table(&sector0),
            Err(Ps3Error::InvalidRegionTable(_))
        ));
    }

    #[test]
    fn sector_encrypt_decrypt_round_trips() {
        let key = [0x24u8; 16];
        let mut data = [0u8; SECTOR_SIZE];
        let mut state = 0x1234_5678_9ABC_DEF0u64;
        for b in data.iter_mut() {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            *b = state as u8;
        }
        let original = data;

        encrypt_sector(&key, 7, &mut data);
        assert_ne!(data, original);
        decrypt_sector(&key, 7, &mut data);
        assert_eq!(data, original);
    }

    #[tokio::test]
    async fn full_pipeline_decrypts_encrypted_regions_only() {
        let key = Ps3Key([0x24u8; 16]);
        let (image, plain2, plain3) = synthetic_image(&key);

        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.iso");
        let output = dir.path().join("game.dec.iso");
        std::fs::write(&input, &image).unwrap();

        let source = dkey_source(&input, &key);
        let key_file = decrypt_ps3_iso(
            &NoProgress,
            input.clone(),
            output.clone(),
            source,
            false,
            false,
            CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(key_file, Some(input.with_extension("dkey")));

        let out = std::fs::read(&output).unwrap();
        assert_eq!(out.len(), image.len());
        // Plain regions copied verbatim.
        assert_eq!(out[0..2 * SECTOR_SIZE], image[0..2 * SECTOR_SIZE]);
        assert_eq!(out[4 * SECTOR_SIZE..], image[4 * SECTOR_SIZE..]);
        // Encrypted regions now hold the known plaintext.
        assert_eq!(out[2 * SECTOR_SIZE..3 * SECTOR_SIZE], plain2[..]);
        assert_eq!(out[3 * SECTOR_SIZE..4 * SECTOR_SIZE], plain3[..]);
    }

    #[test]
    fn read_ps3_info_leaves_encryption_undetermined_without_a_key() {
        let key = Ps3Key([0x24u8; 16]);
        let (image, _, _) = synthetic_image(&key);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.iso");
        std::fs::write(&path, &image).unwrap();

        // No PARAM.SFO to key the embedded database on and no sibling
        // .dkey, so there is nothing to probe with.
        let source = Ps3KeySource {
            basis: path.clone(),
            ..Default::default()
        };
        let info = read_ps3_info(&path, &source).unwrap();
        assert_eq!(info.encrypted, None);
    }

    #[test]
    fn read_ps3_info_probes_every_listed_key_for_the_verdict() {
        let key = Ps3Key([0x24u8; 16]);
        let (image, _, _) = synthetic_image(&key);
        let dir = tempfile::tempdir().unwrap();
        let path = write_iso(dir.path(), &image);
        // The entry labeled for the disc is wrong; the unlabeled one fits.
        std::fs::write(
            dir.path().join("ps3_disc.keys"),
            format!("game = {}\n{}\n", "99".repeat(16), hex::encode(key.0)),
        )
        .unwrap();
        let source = Ps3KeySource {
            basis: path.clone(),
            dirs: vec![dir.path().to_path_buf()],
            ..Default::default()
        };

        assert_eq!(read_ps3_info(&path, &source).unwrap().encrypted, Some(true));
        assert_eq!(key::ps3_info_key(&path, &source).unwrap(), key);
    }

    #[tokio::test]
    async fn probe_encrypted_tells_the_encrypted_image_from_its_decrypted_output() {
        let key = Ps3Key([0x24u8; 16]);
        let (image, _, _) = synthetic_image(&key);
        let (regions, _) = parse_region_table(&image[..SECTOR_SIZE]).unwrap();

        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.iso");
        let output = dir.path().join("game.decrypted.iso");
        std::fs::write(&input, &image).unwrap();

        assert_eq!(
            info::probe_encrypted(&mut &File::open(&input).unwrap(), &regions, Some(&key)),
            Some(true)
        );

        let source = dkey_source(&input, &key);
        decrypt_ps3_iso(
            &NoProgress,
            input,
            output.clone(),
            source,
            false,
            false,
            CancelToken::new(),
        )
        .await
        .unwrap();

        assert_eq!(
            info::probe_encrypted(&mut &File::open(&output).unwrap(), &regions, Some(&key)),
            Some(false)
        );
    }

    #[tokio::test]
    async fn trailing_padding_is_ignored() {
        let key = Ps3Key([0x24u8; 16]);
        let (mut image, plain2, _) = synthetic_image(&key);
        image.extend(std::iter::repeat_n(0xAAu8, 4096));

        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.iso");
        let output = dir.path().join("game.decrypted.iso");
        std::fs::write(&input, &image).unwrap();

        let source = dkey_source(&input, &key);
        decrypt_ps3_iso(
            &NoProgress,
            input,
            output.clone(),
            source,
            false,
            false,
            CancelToken::new(),
        )
        .await
        .unwrap();

        let out = std::fs::read(&output).unwrap();
        assert_eq!(out.len(), 5 * SECTOR_SIZE);
        assert_eq!(out[2 * SECTOR_SIZE..3 * SECTOR_SIZE], plain2[..]);
    }

    #[tokio::test]
    async fn plaintext_first_encrypted_sector_reports_already_decrypted() {
        let mut image = region_table_sector(2, &[1, 4, 4]);
        image.resize(5 * SECTOR_SIZE, 0);

        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.iso");
        std::fs::write(&input, &image).unwrap();

        let source = dkey_source(&input, &Ps3Key([0x24u8; 16]));
        let err = decrypt_ps3_iso(
            &NoProgress,
            input,
            dir.path().join("game.decrypted.iso"),
            source,
            false,
            false,
            CancelToken::new(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, Ps3Error::AlreadyDecrypted));
    }

    #[tokio::test]
    async fn image_without_encrypted_regions_reports_already_decrypted() {
        let mut image = region_table_sector(1, &[1]);
        image.resize(2 * SECTOR_SIZE, 0);

        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.iso");
        std::fs::write(&input, &image).unwrap();

        let source = dkey_source(&input, &Ps3Key([0x24u8; 16]));
        let err = decrypt_ps3_iso(
            &NoProgress,
            input,
            dir.path().join("game.decrypted.iso"),
            source,
            false,
            false,
            CancelToken::new(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, Ps3Error::AlreadyDecrypted));
    }

    #[tokio::test]
    async fn wrong_key_reports_key_mismatch_across_every_sample() {
        let key = Ps3Key([0x24u8; 16]);
        let image = spread_image(Some(&key), |lba| {
            if lba % 2 == 1 {
                (0..SECTOR_SIZE).map(|i| (i % 16) as u8).collect()
            } else {
                noisy_sector(lba as u64)
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.iso");
        let output = dir.path().join("game.decrypted.iso");
        std::fs::write(&input, &image).unwrap();

        let source = dkey_source(&input, &Ps3Key([0x99u8; 16]));
        let err = decrypt_ps3_iso(
            &NoProgress,
            input,
            output.clone(),
            source,
            false,
            false,
            CancelToken::new(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, Ps3Error::KeyMismatch));
        assert!(!output.exists());
    }

    #[tokio::test]
    async fn correct_key_accepted_when_most_samples_look_compressed() {
        let key = Ps3Key([0x24u8; 16]);
        let plain9: Vec<u8> = (0..SECTOR_SIZE).map(|i| (i % 16) as u8).collect();
        let image = spread_image(Some(&key), |lba| {
            if lba == 9 {
                (0..SECTOR_SIZE).map(|i| (i % 16) as u8).collect()
            } else {
                noisy_sector(lba as u64)
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.iso");
        let output = dir.path().join("game.decrypted.iso");
        std::fs::write(&input, &image).unwrap();

        let source = dkey_source(&input, &key);
        decrypt_ps3_iso(
            &NoProgress,
            input,
            output.clone(),
            source,
            false,
            false,
            CancelToken::new(),
        )
        .await
        .unwrap();

        let out = std::fs::read(&output).unwrap();
        assert_eq!(out.len(), 18 * SECTOR_SIZE);
        assert_eq!(out[9 * SECTOR_SIZE..10 * SECTOR_SIZE], plain9[..]);
        assert_eq!(
            out[SECTOR_SIZE..2 * SECTOR_SIZE],
            noisy_sector(1)[..],
            "encrypted region decrypted with the accepted key"
        );
    }

    #[tokio::test]
    async fn already_decrypted_detected_past_compressed_leading_samples() {
        let image = spread_image(None, |lba| {
            if lba < 9 {
                noisy_sector(lba as u64)
            } else {
                (0..SECTOR_SIZE).map(|i| (i % 16) as u8).collect()
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.iso");
        std::fs::write(&input, &image).unwrap();

        let source = dkey_source(&input, &Ps3Key([0x24u8; 16]));
        let err = decrypt_ps3_iso(
            &NoProgress,
            input,
            dir.path().join("game.decrypted.iso"),
            source,
            false,
            false,
            CancelToken::new(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, Ps3Error::AlreadyDecrypted));
    }

    const KEY: [u8; 16] = [0x24; 16];

    fn write_iso(dir: &Path, image: &[u8]) -> PathBuf {
        let path = dir.join("game.iso");
        std::fs::write(&path, image).unwrap();
        path
    }

    fn write_dkey(iso: &Path, key: &[u8; 16]) {
        std::fs::write(iso.with_extension("dkey"), hex::encode(key)).unwrap();
    }

    /// A key source that finds `key` in the `.dkey` beside `iso`.
    fn dkey_source(iso: &Path, key: &Ps3Key) -> Ps3KeySource {
        write_dkey(iso, &key.0);
        Ps3KeySource {
            basis: iso.to_path_buf(),
            ..Default::default()
        }
    }

    fn mark_3k3y(image: &mut [u8]) {
        image[MARKER_AT..MARKER_AT + MARKER_3K3Y.len()].copy_from_slice(MARKER_3K3Y);
        image[MARKER_AT + MARKER_3K3Y.len()..WATERMARK.end as usize].fill(0xA5);
    }

    fn plan(path: &Path, decrypt: bool) -> Ps3Result<Option<Ps3DiscReader>> {
        let key = Ps3KeySource {
            basis: path.to_path_buf(),
            ..Default::default()
        };
        plan_chd_source(path, Some(&key), decrypt)
    }

    fn read_in_chunks(mut reader: Ps3DiscReader, chunk: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let mut buf = vec![0u8; chunk];
        loop {
            match reader.read(&mut buf).unwrap() {
                0 => return out,
                n => out.extend_from_slice(&buf[..n]),
            }
        }
    }

    #[test]
    fn clear_image_compresses_as_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_iso(dir.path(), &build_ps3_game_iso(None));

        assert!(plan(&path, false).unwrap().is_none());
        assert!(plan(&path, true).unwrap().is_none());
    }

    #[test]
    fn encrypted_image_needs_decrypt_and_reads_back_clear_up_to_the_table_span() {
        let plain = build_ps3_game_iso(None);
        let mut image = build_ps3_game_iso(Some(&KEY));
        image.extend(std::iter::repeat_n(0xAAu8, 2 * SECTOR_SIZE));
        let dir = tempfile::tempdir().unwrap();
        let path = write_iso(dir.path(), &image);

        assert!(matches!(plan(&path, false), Err(Ps3Error::StillEncrypted)));

        write_dkey(&path, &KEY);
        let reader = plan(&path, true).unwrap().expect("decrypting reader");
        assert_eq!(reader.size(), plain.len() as u64);
        assert_eq!(read_in_chunks(reader, 4096), plain);
    }

    #[test]
    fn marked_encrypted_image_zeroes_the_watermark_at_any_read_size() {
        let plain = build_ps3_game_iso(None);
        let mut image = build_ps3_game_iso(Some(&KEY));
        mark_3k3y(&mut image);
        let dir = tempfile::tempdir().unwrap();
        let path = write_iso(dir.path(), &image);
        write_dkey(&path, &KEY);
        assert!(matches!(plan(&path, false), Err(Ps3Error::StillEncrypted)));

        for chunk in [1, 1000, SECTOR_SIZE, 3001, 4096, 7 * SECTOR_SIZE + 5] {
            let reader = plan(&path, true).unwrap().expect("decrypting reader");
            assert!(read_in_chunks(reader, chunk) == plain, "chunk {chunk}");
        }
    }

    #[test]
    fn marked_clear_image_needs_no_key() {
        // Plaintext past the magic, so the region ends read as plaintext.
        let mut plain = build_ps3_game_iso(None);
        let files = LIC_LBA as usize * SECTOR_SIZE..(LIC_LBA as usize + 2) * SECTOR_SIZE;
        for sector in plain[files].chunks_mut(SECTOR_SIZE) {
            for (i, b) in sector[8..].iter_mut().enumerate() {
                *b = (i % 16) as u8;
            }
        }
        let mut image = plain.clone();
        mark_3k3y(&mut image);
        let dir = tempfile::tempdir().unwrap();
        let path = write_iso(dir.path(), &image);

        // Without --decrypt too: a 3k3y dump keeps its marker through
        // `ps3 decrypt`.
        for decrypt in [false, true] {
            let reader = plan(&path, decrypt)
                .unwrap()
                .expect("watermark-zeroing reader");
            assert!(read_in_chunks(reader, 3001) == plain, "decrypt {decrypt}");
        }
    }

    #[test]
    fn wrong_key_fails_the_magic_check() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_iso(dir.path(), &build_ps3_game_iso(Some(&KEY)));
        write_dkey(&path, &[0x99; 16]);

        assert!(matches!(plan(&path, true), Err(Ps3Error::KeyMismatch)));
    }

    #[test]
    fn clear_image_without_a_table_or_with_a_trimmed_tail_compresses_as_is() {
        let dir = tempfile::tempdir().unwrap();
        let mut image = build_ps3_game_iso(None);
        image.truncate(image.len() - SECTOR_SIZE);
        let path = write_iso(dir.path(), &image);
        assert!(plan(&path, false).unwrap().is_none());

        image[..SECTOR_SIZE].fill(0);
        let path = write_iso(dir.path(), &image);
        assert!(plan(&path, true).unwrap().is_none());

        mark_3k3y(&mut image);
        let path = write_iso(dir.path(), &image);
        assert!(matches!(plan(&path, false), Err(Ps3Error::StillEncrypted)));
        assert!(matches!(
            plan(&path, true),
            Err(Ps3Error::InvalidRegionTable(_))
        ));
    }

    #[test]
    fn partly_decrypted_image_is_refused() {
        let plain = build_ps3_game_iso(None);
        let mut image = build_ps3_game_iso(Some(&KEY));
        let lic = LIC_LBA as usize * SECTOR_SIZE..(LIC_LBA as usize + 1) * SECTOR_SIZE;
        image[lic.clone()].copy_from_slice(&plain[lic]);
        let dir = tempfile::tempdir().unwrap();
        let path = write_iso(dir.path(), &image);
        write_dkey(&path, &KEY);

        assert!(matches!(plan(&path, true), Err(Ps3Error::PartlyDecrypted)));
    }

    #[test]
    fn encrypted_magic_files_in_a_clear_region_are_refused() {
        // The magic files are still encrypted, the ten zero sectors after
        // them in the same region are not.
        let mut image = build_ps3_game_iso(Some(&KEY));
        image.resize(37 * SECTOR_SIZE, 0);
        image[..SECTOR_SIZE].copy_from_slice(&region_table_sector(2, &[23, 36, 36]));
        let dir = tempfile::tempdir().unwrap();
        let path = write_iso(dir.path(), &image);
        write_dkey(&path, &KEY);

        for decrypt in [false, true] {
            assert!(
                matches!(plan(&path, decrypt), Err(Ps3Error::PartlyDecrypted)),
                "decrypt {decrypt}"
            );
        }
    }

    #[test]
    fn one_clear_sample_beside_encrypted_magic_files_is_refused() {
        // Encrypted 24..=31, all of it sampled and all but sector 30 still
        // ciphertext.
        let mut image = build_ps3_game_iso(Some(&KEY));
        image.resize(33 * SECTOR_SIZE, 0);
        image[..SECTOR_SIZE].copy_from_slice(&region_table_sector(2, &[23, 32, 32]));
        for lba in (26..=31).filter(|lba| *lba != 30) {
            let at = lba as usize * SECTOR_SIZE;
            encrypt_sector(&KEY, lba, &mut image[at..at + SECTOR_SIZE]);
        }
        let dir = tempfile::tempdir().unwrap();
        let path = write_iso(dir.path(), &image);
        write_dkey(&path, &KEY);
        assert!(matches!(plan(&path, true), Err(Ps3Error::PartlyDecrypted)));

        let at = 30 * SECTOR_SIZE;
        encrypt_sector(&KEY, 30, &mut image[at..at + SECTOR_SIZE]);
        let path = write_iso(dir.path(), &image);
        assert!(plan(&path, true).unwrap().is_some());
    }

    #[test]
    fn a_magic_file_replaced_by_plaintext_reads_as_clear() {
        let replace_eboot = |image: &mut [u8]| {
            let at = EBOOT_LBA as usize * SECTOR_SIZE;
            image[at..at + SECTOR_SIZE].fill(0);
            image[at..at + 4].copy_from_slice(b"\x7FELF");
        };
        let dir = tempfile::tempdir().unwrap();
        let mut image = build_ps3_game_iso(None);
        replace_eboot(&mut image);
        let path = write_iso(dir.path(), &image);
        write_dkey(&path, &KEY);
        for decrypt in [false, true] {
            assert!(plan(&path, decrypt).unwrap().is_none(), "decrypt {decrypt}");
        }

        // Beside a LIC.DAT that is still encrypted, decrypting would garble it.
        let mut image = build_ps3_game_iso(Some(&KEY));
        replace_eboot(&mut image);
        let path = write_iso(dir.path(), &image);
        assert!(matches!(plan(&path, true), Err(Ps3Error::PartlyDecrypted)));

        // Encrypted 25..=32 from EBOOT.BIN on, LIC.DAT outside of it: the
        // rest of the region tells that the disc is still encrypted.
        let mut image = build_ps3_game_iso(None);
        image.resize(34 * SECTOR_SIZE, 0);
        image[..SECTOR_SIZE].copy_from_slice(&region_table_sector(2, &[24, 33, 33]));
        for lba in 26..=32 {
            let at = lba as usize * SECTOR_SIZE;
            encrypt_sector(&KEY, lba, &mut image[at..at + SECTOR_SIZE]);
        }
        replace_eboot(&mut image);
        let path = write_iso(dir.path(), &image);
        for decrypt in [false, true] {
            assert!(
                matches!(plan(&path, decrypt), Err(Ps3Error::PartlyDecrypted)),
                "decrypt {decrypt}"
            );
        }
    }

    #[test]
    fn marked_clear_image_keeps_its_length_and_its_watermark_when_cut_off() {
        // Plain 0..=23, clear 24..=25 (the magic files), plain 26, encrypted
        // 27..=28, plain 29.
        let mut image = build_ps3_game_iso(None);
        image.resize(30 * SECTOR_SIZE, 0);
        image[..SECTOR_SIZE].copy_from_slice(&region_table_sector(3, &[23, 26, 26, 29, 29]));
        mark_3k3y(&mut image);
        let dir = tempfile::tempdir().unwrap();

        // The CHD writer refuses an unaligned length.
        image.extend([0; 100]);
        let path = write_iso(dir.path(), &image);
        write_dkey(&path, &KEY);
        let reader = plan(&path, true)
            .unwrap()
            .expect("watermark-zeroing reader");
        assert_eq!(reader.size(), image.len() as u64);

        // Cut off inside the last encrypted region, its end cannot be checked.
        image.truncate(28 * SECTOR_SIZE);
        let path = write_iso(dir.path(), &image);
        for decrypt in [false, true] {
            assert!(plan(&path, decrypt).unwrap().is_none(), "decrypt {decrypt}");
        }
    }

    #[test]
    fn marked_clear_image_is_read_past_a_table_that_ends_early() {
        let mut plain = build_ps3_game_iso(None);
        plain[..SECTOR_SIZE].copy_from_slice(&region_table_sector(1, &[3]));
        let mut image = plain.clone();
        mark_3k3y(&mut image);
        let dir = tempfile::tempdir().unwrap();
        let path = write_iso(dir.path(), &image);

        let reader = plan(&path, false)
            .unwrap()
            .expect("watermark-zeroing reader");
        assert_eq!(reader.size(), plain.len() as u64);
        assert!(read_in_chunks(reader, 4096) == plain);
    }

    #[test]
    fn clear_magic_files_with_a_still_encrypted_region_are_refused() {
        // Plain 0..=23, clear 24..=25 (the magic files), plain 26, a zero
        // sector 27 and a tail of packed data and zero padding at 28, plain
        // 29. Neither the zero sector nor the high-diversity tail may vote.
        let mut image = build_ps3_game_iso(None);
        image.resize(30 * SECTOR_SIZE, 0);
        image[..SECTOR_SIZE].copy_from_slice(&region_table_sector(3, &[23, 26, 26, 29, 29]));
        let at = 28 * SECTOR_SIZE;
        // 840 bytes of this seed read as 251 distinct raw but 246 after a
        // CBC decrypt, which byte diversity alone took for plaintext.
        image[at..at + 840].copy_from_slice(&noisy_sector(1)[..840]);
        let dir = tempfile::tempdir().unwrap();
        let path = write_iso(dir.path(), &image);
        write_dkey(&path, &KEY);
        assert!(plan(&path, true).unwrap().is_none());

        // Decrypted up to sector 27; the region's last sector is not.
        encrypt_sector(&KEY, 28, &mut image[at..at + SECTOR_SIZE]);
        mark_3k3y(&mut image);
        let path = write_iso(dir.path(), &image);
        assert!(matches!(plan(&path, true), Err(Ps3Error::PartlyDecrypted)));
        // Without --decrypt the key search beside the image still finds it,
        // so the watermark is not zeroed away.
        assert!(matches!(plan(&path, false), Err(Ps3Error::PartlyDecrypted)));

        // Without a key nothing tells the encrypted tail from packed
        // payload, so the image compresses as is, watermark included.
        std::fs::remove_file(path.with_extension("dkey")).unwrap();
        assert!(plan(&path, true).unwrap().is_none());
        assert!(plan(&path, false).unwrap().is_none());
    }

    #[test]
    fn marked_clear_image_keeps_its_watermark_until_a_key_checks_its_ends() {
        // Plain 0..=23, clear 24..=25 (the magic files), plain 26, encrypted
        // 27..=28 ending in a sector of packed payload, plain 29.
        let mut plain = build_ps3_game_iso(None);
        plain.resize(30 * SECTOR_SIZE, 0);
        plain[..SECTOR_SIZE].copy_from_slice(&region_table_sector(3, &[23, 26, 26, 29, 29]));
        plain[28 * SECTOR_SIZE..29 * SECTOR_SIZE].copy_from_slice(&noisy_sector(1));
        let mut image = plain.clone();
        mark_3k3y(&mut image);
        let dir = tempfile::tempdir().unwrap();
        let path = write_iso(dir.path(), &image);

        for decrypt in [false, true] {
            assert!(plan(&path, decrypt).unwrap().is_none(), "decrypt {decrypt}");
        }

        // A listed key labeled for another disc proves nothing about this one.
        std::fs::write(
            dir.path().join("ps3_disc.keys"),
            format!("ZZZZ99999 = {}\n", hex::encode(KEY)),
        )
        .unwrap();
        let listed = Ps3KeySource {
            basis: path.clone(),
            dirs: vec![dir.path().to_path_buf()],
            ..Default::default()
        };
        assert!(
            plan_chd_source(&path, Some(&listed), false)
                .unwrap()
                .is_none()
        );

        // A key that finds no partial decrypt clears the image.
        write_dkey(&path, &KEY);
        for decrypt in [false, true] {
            let reader = plan(&path, decrypt)
                .unwrap()
                .expect("watermark-zeroing reader");
            assert!(read_in_chunks(reader, 4096) == plain, "decrypt {decrypt}");
        }
    }

    #[test]
    fn without_magic_files_the_probe_checks_the_key() {
        let (mut image, plain2, plain3) = synthetic_image(&Ps3Key(KEY));
        let dir = tempfile::tempdir().unwrap();
        let path = write_iso(dir.path(), &image);
        write_dkey(&path, &[0x99; 16]);
        assert!(matches!(plan(&path, true), Err(Ps3Error::KeyMismatch)));

        write_dkey(&path, &KEY);
        let reader = plan(&path, true).unwrap().expect("decrypting reader");
        image[2 * SECTOR_SIZE..3 * SECTOR_SIZE].copy_from_slice(&plain2);
        image[3 * SECTOR_SIZE..4 * SECTOR_SIZE].copy_from_slice(&plain3);
        assert!(read_in_chunks(reader, 4096) == image);

        // A zero sample decrypts to repeated blocks under any key.
        let mut image = spread_image(Some(&Ps3Key(KEY)), |_| {
            (0..SECTOR_SIZE).map(|i| (i % 16) as u8).collect()
        });
        image[SECTOR_SIZE..2 * SECTOR_SIZE].fill(0);
        let path = write_iso(dir.path(), &image);
        write_dkey(&path, &[0x99; 16]);
        assert!(matches!(plan(&path, true), Err(Ps3Error::KeyMismatch)));
    }

    #[test]
    fn without_magic_files_the_probe_decides() {
        let mut image = build_ps3_game_iso(Some(&KEY));
        let tree = &mut image[..LIC_LBA as usize * SECTOR_SIZE];
        for (from, to) in [
            (&b"LIC.DAT;1"[..], &b"LIC.BAK;1"[..]),
            (b"EBOOT.BIN", b"EBOOT.BAK"),
        ] {
            let at = tree.windows(from.len()).position(|w| w == from).unwrap();
            tree[at..at + to.len()].copy_from_slice(to);
        }
        let dir = tempfile::tempdir().unwrap();
        let path = write_iso(dir.path(), &image);
        assert!(matches!(plan(&path, false), Err(Ps3Error::StillEncrypted)));

        let (no_filesystem, _, _) = synthetic_image(&Ps3Key(KEY));
        let path = write_iso(dir.path(), &no_filesystem);
        assert!(matches!(plan(&path, false), Err(Ps3Error::StillEncrypted)));

        let clear = spread_image(None, |_| (0..SECTOR_SIZE).map(|i| (i % 16) as u8).collect());
        let path = write_iso(dir.path(), &clear);
        assert!(plan(&path, false).unwrap().is_none());
    }

    #[test]
    fn eboot_magic_alone_does_not_accept_a_key() {
        // Plain 0..=24 with LIC.DAT, encrypted 25..=26 with EBOOT.BIN and
        // a low-diversity sector, plain 27.
        let mut image = build_ps3_game_iso(None);
        image.resize(28 * SECTOR_SIZE, 0);
        image[..SECTOR_SIZE].copy_from_slice(&region_table_sector(2, &[24, 27, 27]));
        let (eboot, other) = (25 * SECTOR_SIZE, 26 * SECTOR_SIZE);
        for (i, b) in image[other..other + SECTOR_SIZE].iter_mut().enumerate() {
            *b = (i % 16) as u8;
        }
        let dir = tempfile::tempdir().unwrap();

        // The key that yields EBOOT.BIN's magic and decrypts a sample.
        let mut encrypted = image.clone();
        encrypt_sector(&KEY, 25, &mut encrypted[eboot..eboot + SECTOR_SIZE]);
        encrypt_sector(&KEY, 26, &mut encrypted[other..other + SECTOR_SIZE]);
        let path = write_iso(dir.path(), &encrypted);
        write_dkey(&path, &KEY);
        assert!(plan(&path, true).unwrap().is_some());

        // A wrong key that only yields EBOOT.BIN's magic.
        let wrong = [0x99; 16];
        encrypted[eboot..eboot + SECTOR_SIZE].copy_from_slice(&image[eboot..eboot + SECTOR_SIZE]);
        encrypt_sector(&wrong, 25, &mut encrypted[eboot..eboot + SECTOR_SIZE]);
        let path = write_iso(dir.path(), &encrypted);
        write_dkey(&path, &wrong);
        assert!(matches!(plan(&path, true), Err(Ps3Error::KeyMismatch)));
    }

    #[test]
    fn decrypted_path_forces_iso_extension() {
        assert_eq!(
            derive_decrypted_path(Path::new("/games/Disc.iso")),
            PathBuf::from("/games/Disc.decrypted.iso")
        );
    }
}
