//! Trims the padding at the end of GBA and DS cartridge ROMs, and restores it.
//!
//! A trimmed ROM ends in a 12-byte footer that records the removed padding, so
//! untrimming it gives back the original byte for byte. A ROM trimmed without
//! a footer is padded to a guessed size instead.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use log::info;

use crate::disc::cd::IO_BUFFER_SIZE;
use crate::nintendo::agb::NINTENDO_LOGO;
use crate::util::bytes::u32_le;
use crate::util::hash::CRC32;
use crate::util::{BYTES_PER_MB, CancelToken, Cancelled, ProgressReporter, run_scratch_write};

pub mod error;

#[cfg(test)]
pub(crate) mod test_fixtures;

pub use error::{TrimError, TrimResult};

/// The extensions of the ROMs this module trims and restores.
pub const TRIM_EXTS: &[&str] = &["gba", "nds", "dsi"];

/// The largest cartridge, a 4 Gbit DS chip.
const MAX_ROM_BYTES: u64 = 512 * 1024 * 1024;

/// Bytes of a cartridge header up to the end of the DSi data size.
const HEADER_LEN: usize = 0x214;

/// The logo checksum at 0x15C of a DS header.
const DS_LOGO_CHECKSUM: [u8; 2] = [0x56, 0xCF];

/// Trims cut at a multiple of this. Real data can end in padding bytes, such
/// as the last byte of a Download Play signature, and the footer must not sit
/// where a loader reads that data.
const CUT_ALIGNMENT: u64 = 512;

/// Start of a restore footer. The fill byte, the 40-bit padding length and the
/// CRC-32 of everything before it follow, little endian.
const FOOTER_MAGIC: &[u8] = b"RW";

/// Start of the older footer, with the same fields after it. It is only read.
const LEGACY_FOOTER_MAGIC: &[u8] = b"RWT\x01";

/// Bytes in the footer a trim writes.
const FOOTER_LEN: u64 = 12;

/// How a trimmed ROM becomes its full-size form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Restore {
    /// Leading bytes of the trimmed file that belong to the ROM; a footer
    /// starts after them.
    pub data_len: u64,
    /// Size of the restored ROM, at least `data_len`.
    pub restored_len: u64,
    /// Byte the ROM is padded with.
    pub fill: u8,
    /// Whether a footer recorded the size and fill, rather than a guess.
    pub from_footer: bool,
    /// Size of the data a DS header describes; 0 with a footer or without
    /// such a header.
    pub used_len: u64,
}

impl Restore {
    /// Whether the ROM ends before the data its header describes, so that
    /// padding it may stand in for missing data.
    pub fn is_incomplete(&self) -> bool {
        self.used_len > self.data_len
    }
}

/// The sizes a cartridge header gives, 0 for one it does not give.
#[derive(Default)]
struct HeaderSizes {
    used: u64,
    capacity: u64,
}

/// Finds how to restore a trimmed ROM: from its footer, else by guessing the
/// chip size. `None` means the ROM already has its full size.
///
/// # Errors
/// Errors when the ROM cannot be read, is no GBA or DS cartridge, or is or
/// would become larger than any cartridge.
pub fn detect_restore<R: Read + Seek>(rom: &mut R) -> TrimResult<Option<Restore>> {
    let len = rom_len(rom)?;
    if let Some(restore) = read_footer(rom, len)? {
        return Ok(Some(restore));
    }
    let sizes = read_header_sizes(rom, len)?;
    let restore = Restore {
        data_len: len,
        restored_len: len.next_power_of_two().max(sizes.capacity),
        fill: 0xFF,
        from_footer: false,
        used_len: sizes.used,
    };
    let full_size = restore.restored_len == len && !restore.is_incomplete();
    Ok((!full_size).then_some(restore))
}

/// Finds where to cut the padding off a full-size ROM.
fn detect_padding<R: Read + Seek>(rom: &mut R, cancel: &CancelToken) -> TrimResult<Restore> {
    let len = rom_len(rom)?;
    if read_footer(rom, len)?.is_some() {
        return Err(TrimError::AlreadyTrimmed);
    }
    let sizes = read_header_sizes(rom, len)?;

    let mut last = [0u8];
    rom.seek(SeekFrom::Start(len - 1))?;
    rom.read_exact(&mut last)?;
    let [fill] = last;
    if !matches!(fill, 0x00 | 0xFF) {
        return Err(TrimError::NothingToTrim);
    }

    let mut data_end = len;
    let mut block = vec![0u8; IO_BUFFER_SIZE];
    while data_end > 0 {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        let n = data_end.min(block.len() as u64) as usize;
        data_end -= n as u64;
        rom.seek(SeekFrom::Start(data_end))?;
        rom.read_exact(&mut block[..n])?;
        if let Some(last_data) = block[..n].iter().rposition(|&byte| byte != fill) {
            data_end += last_data as u64 + 1;
            break;
        }
    }

    let data_len = data_end
        .next_multiple_of(CUT_ALIGNMENT)
        .max(sizes.used)
        .min(len);
    if len - data_len <= FOOTER_LEN {
        return Err(TrimError::NothingToTrim);
    }
    Ok(Restore {
        data_len,
        restored_len: len,
        fill,
        from_footer: false,
        used_len: sizes.used,
    })
}

fn rom_len<R: Seek>(rom: &mut R) -> TrimResult<u64> {
    let len = rom.seek(SeekFrom::End(0))?;
    if len > MAX_ROM_BYTES {
        return Err(TrimError::TooLarge(len));
    }
    Ok(len)
}

/// Reads the restore footer at the end of a `len`-byte ROM. One whose magic or
/// checksum does not match is ROM data, not a footer.
fn read_footer<R: Read + Seek>(rom: &mut R, len: u64) -> TrimResult<Option<Restore>> {
    for magic in [LEGACY_FOOTER_MAGIC, FOOTER_MAGIC] {
        let pad_at = magic.len() + 1;
        let crc_at = pad_at + 5;
        let mut footer = vec![0u8; crc_at + 4];
        let Some(data_len) = len.checked_sub(footer.len() as u64) else {
            continue;
        };
        rom.seek(SeekFrom::Start(data_len))?;
        rom.read_exact(&mut footer)?;
        if !footer.starts_with(magic)
            || u32_le(&footer, crc_at) != CRC32.checksum(&footer[..crc_at])
        {
            continue;
        }
        let mut pad_len = [0u8; 8];
        pad_len[..5].copy_from_slice(&footer[pad_at..crc_at]);
        let restored_len = data_len + u64::from_le_bytes(pad_len);
        if restored_len > MAX_ROM_BYTES {
            return Err(TrimError::TooLarge(restored_len));
        }
        return Ok(Some(Restore {
            data_len,
            restored_len,
            fill: footer[magic.len()],
            from_footer: true,
            used_len: 0,
        }));
    }
    Ok(None)
}

/// The footer recording `pad_len` removed bytes of `fill`.
fn footer(fill: u8, pad_len: u64) -> Vec<u8> {
    let mut footer = FOOTER_MAGIC.to_vec();
    footer.push(fill);
    footer.extend_from_slice(&pad_len.to_le_bytes()[..5]);
    let crc = CRC32.checksum(&footer);
    footer.extend_from_slice(&crc.to_le_bytes());
    footer
}

/// Identifies the cartridge by its logo and reads the sizes in its header. A
/// GBA header has none.
fn read_header_sizes<R: Read + Seek>(rom: &mut R, len: u64) -> TrimResult<HeaderSizes> {
    let mut header = [0u8; HEADER_LEN];
    rom.seek(SeekFrom::Start(0))?;
    rom.read_exact(&mut header[..len.min(HEADER_LEN as u64) as usize])?;

    // https://dsibrew.org/wiki/DSi_cartridge_header
    if header[0xC0..0x15C] == NINTENDO_LOGO && header[0x15C..0x15E] == DS_LOGO_CHECKSUM {
        let mut used = u32_le(&header, 0x80);
        if header[0x12] != 0 {
            used = used.max(u32_le(&header, 0x210));
        }
        let capacity = match header[0x14] {
            code @ 0..=12 => (128 * 1024u64) << code,
            _ => 0,
        };
        return Ok(HeaderSizes {
            used: used.into(),
            capacity,
        });
    }
    // https://problemkaputt.de/gbatek.htm#gbacartridges
    if header[0x04..0xA0] == NINTENDO_LOGO {
        return Ok(HeaderSizes::default());
    }
    Err(TrimError::UnknownCartridge)
}

/// Default output path for a trim: `.trimmed` before the extension.
pub fn derive_trimmed_path(input: &Path) -> PathBuf {
    crate::util::with_tag(input, "trimmed")
}

/// Default output path for an untrim: `.untrimmed` before the extension.
pub fn derive_untrimmed_path(input: &Path) -> PathBuf {
    crate::util::with_tag(input, "untrimmed")
}

/// Writes `input` to `output` without its trailing padding, plus a footer that
/// [`untrim_rom`] restores it from.
///
/// # Errors
/// Errors when the ROM is already trimmed, has no padding worth trimming, is
/// no GBA or DS cartridge or larger than any, when `output` exists without
/// `force`, on I/O failures, and when cancelled.
pub async fn trim_rom(
    progress: &dyn ProgressReporter,
    input: PathBuf,
    output: PathBuf,
    force: bool,
    cancel: CancelToken,
) -> TrimResult<()> {
    rewrite_rom(progress, input, output, force, cancel, false).await
}

/// Writes `input` to `output` at its full size: the exact original when it has
/// a restore footer, else padded to a guessed size, with a warning.
///
/// # Errors
/// Errors when the ROM already has its full size or ends before the data its
/// header describes, like [`detect_restore`], when `output` exists without
/// `force`, on I/O failures, and when cancelled.
pub async fn untrim_rom(
    progress: &dyn ProgressReporter,
    input: PathBuf,
    output: PathBuf,
    force: bool,
    cancel: CancelToken,
) -> TrimResult<()> {
    rewrite_rom(progress, input, output, force, cancel, true).await
}

async fn rewrite_rom(
    progress: &dyn ProgressReporter,
    input: PathBuf,
    output: PathBuf,
    force: bool,
    cancel: CancelToken,
    untrim: bool,
) -> TrimResult<()> {
    let preexisting = tokio::fs::metadata(&output).await.is_ok();
    if preexisting && !force {
        return Err(TrimError::OutputAlreadyExists);
    }

    let scan_path = input.clone();
    let scan_cancel = cancel.clone();
    let restore = tokio::task::spawn_blocking(move || -> TrimResult<Restore> {
        let mut rom = File::open(&scan_path)?;
        if !untrim {
            return detect_padding(&mut rom, &scan_cancel);
        }
        let restore = detect_restore(&mut rom)?.ok_or(TrimError::NotTrimmed)?;
        if restore.is_incomplete() {
            return Err(TrimError::Incomplete(restore.used_len));
        }
        Ok(restore)
    })
    .await??;
    if untrim && !restore.from_footer {
        progress.warn(&format!(
            "{} has no restore footer; the size it is padded to is a guess",
            input.file_name().unwrap_or_default().to_string_lossy()
        ));
    }

    let pad_len = restore.restored_len - restore.data_len;
    let output_len = restore.data_len + if untrim { pad_len } else { FOOTER_LEN };
    let output_mb = output_len as f64 / BYTES_PER_MB;
    let verb = if untrim { "Untrimming" } else { "Trimming" };
    progress.start(output_len, &format!("{verb} ROM (~{output_mb:.2} MB)"));

    let source = input.clone();
    run_scratch_write(
        &output,
        force,
        progress,
        &cancel,
        move |mut out, bytes_done, cancel| -> TrimResult<()> {
            let tail: Box<dyn Read> = if untrim {
                Box::new(std::io::repeat(restore.fill).take(pad_len))
            } else {
                Box::new(std::io::Cursor::new(footer(restore.fill, pad_len)))
            };
            let mut reader = File::open(&source)?.take(restore.data_len).chain(tail);

            let mut chunk = vec![0u8; IO_BUFFER_SIZE];
            let mut remaining = output_len;
            while remaining > 0 {
                if cancel.is_cancelled() {
                    return Err(Cancelled.into());
                }
                let n = remaining.min(chunk.len() as u64) as usize;
                reader.read_exact(&mut chunk[..n])?;
                out.write_all(&chunk[..n])?;
                bytes_done.fetch_add(n as u64, Ordering::Relaxed);
                remaining -= n as u64;
            }
            Ok(())
        },
    )
    .await?;

    info!(
        "{} ROM: {output_mb:.2} MB from {}",
        if untrim { "Untrimmed" } else { "Trimmed" },
        input.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::test_fixtures::{ds_rom, gba_rom};
    use super::*;
    use crate::runner::RecordingProgress;
    use crate::runner::models::ProgressEvent;
    use crate::util::NoProgress;
    use std::io::Cursor;

    const KIB: usize = 1024;

    /// Runs one rewrite over `rom` on disk and returns the output bytes.
    async fn rewrite(
        rom: &[u8],
        untrim: bool,
        progress: &dyn ProgressReporter,
    ) -> TrimResult<Vec<u8>> {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.rom");
        let output = dir.path().join("out.rom");
        std::fs::write(&input, rom).unwrap();
        let result = rewrite_rom(
            progress,
            input,
            output.clone(),
            false,
            CancelToken::new(),
            untrim,
        )
        .await;
        assert_eq!(result.is_ok(), output.exists());
        result.map(|()| std::fs::read(output).unwrap())
    }

    async fn trim(rom: &[u8]) -> TrimResult<Vec<u8>> {
        rewrite(rom, false, &NoProgress).await
    }

    async fn untrim(rom: &[u8]) -> TrimResult<Vec<u8>> {
        rewrite(rom, true, &NoProgress).await
    }

    fn detect(rom: &[u8]) -> TrimResult<Option<Restore>> {
        detect_restore(&mut Cursor::new(rom))
    }

    fn legacy_footer(fill: u8, pad_len: u64) -> Vec<u8> {
        let mut footer = b"RWT\x01".to_vec();
        footer.push(fill);
        footer.extend_from_slice(&pad_len.to_le_bytes()[..5]);
        footer.extend_from_slice(&CRC32.checksum(&footer).to_le_bytes());
        footer
    }

    /// Data ends at 3000, yet the cut sits at the next 512-byte boundary:
    /// bytes after 3000 may be data that happens to equal the padding.
    #[tokio::test]
    async fn trim_then_untrim_restores_every_byte() {
        let mut dsi = ds_rom(64 * KIB, 3000, 0xFF, 5000, 0);
        dsi[0x12] = 0x02;
        dsi[0x210..0x214].copy_from_slice(&9000u32.to_le_bytes());
        for (name, rom, data_len) in [
            ("0xFF tail", gba_rom(64 * KIB, 3000, 0xFF), 3072),
            ("0x00 tail", gba_rom(64 * KIB, 3000, 0x00), 3072),
            ("odd size", gba_rom(50_001, 3000, 0xFF), 3072),
            (
                "padding inside the used size",
                ds_rom(64 * KIB, 3000, 0xFF, 5000, 0),
                5000,
            ),
            ("DSi used size", dsi, 9000),
        ] {
            let trimmed = trim(&rom).await.unwrap();
            assert_eq!(trimmed.len(), data_len + 12, "{name}");
            assert_eq!(trimmed[..data_len], rom[..data_len], "{name}");
            assert!(untrim(&trimmed).await.unwrap() == rom, "{name}");
        }
    }

    /// The scan finds data that ends more than one read block before the end.
    #[tokio::test]
    async fn padding_longer_than_a_read_block_is_trimmed() {
        let rom = gba_rom(2 * IO_BUFFER_SIZE + 100, 3000, 0xFF);
        let trimmed = trim(&rom).await.unwrap();
        assert_eq!(trimmed.len(), 3072 + 12);
        assert!(untrim(&trimmed).await.unwrap() == rom);
    }

    #[tokio::test]
    async fn the_footer_has_the_documented_layout() {
        let trimmed = trim(&gba_rom(64 * KIB, 3000, 0xFF)).await.unwrap();
        let footer = &trimmed[3072..];
        let pad_len = (64 * KIB - 3072) as u64;
        assert_eq!(footer[..3], [b'R', b'W', 0xFF]);
        assert_eq!(footer[3..8], pad_len.to_le_bytes()[..5]);
        assert_eq!(u32_le(footer, 8), CRC32.checksum(&footer[..8]));
    }

    /// Both layouts restore, and neither needs a cartridge header.
    #[tokio::test]
    async fn both_footer_layouts_restore() {
        for footer in [footer(0x00, 100), legacy_footer(0x00, 100)] {
            let mut rom = b"no cartridge header".to_vec();
            let mut expected = rom.clone();
            expected.resize(rom.len() + 100, 0x00);
            rom.extend_from_slice(&footer);
            assert_eq!(untrim(&rom).await.unwrap(), expected);
            assert!(matches!(trim(&rom).await, Err(TrimError::AlreadyTrimmed)));
        }
    }

    #[test]
    fn a_footer_with_a_bad_checksum_is_ignored() {
        for footer in [footer(0x00, 100), legacy_footer(0x00, 100)] {
            let mut rom = gba_rom(1000, 1000, 0xFF);
            rom.extend_from_slice(&footer);
            *rom.last_mut().unwrap() ^= 1;
            assert_eq!(
                detect(&rom).unwrap(),
                Some(Restore {
                    data_len: rom.len() as u64,
                    restored_len: 1024,
                    fill: 0xFF,
                    from_footer: false,
                    used_len: 0,
                })
            );
        }
    }

    #[tokio::test]
    async fn a_footer_asking_for_more_than_a_cartridge_is_refused() {
        for (pad_len, fits) in [
            (MAX_ROM_BYTES - 1000, true),
            (MAX_ROM_BYTES - 999, false),
            ((1 << 40) - 1, false),
        ] {
            for footer in [footer(0xFF, pad_len), legacy_footer(0xFF, pad_len)] {
                let mut rom = gba_rom(1000, 1000, 0xFF);
                rom.extend_from_slice(&footer);
                assert_eq!(detect(&rom).is_ok(), fits, "{pad_len}");
                if !fits {
                    assert!(matches!(untrim(&rom).await, Err(TrimError::TooLarge(_))));
                }
            }
        }
    }

    #[tokio::test]
    async fn an_input_larger_than_a_cartridge_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.gba");
        let output = dir.path().join("out.gba");
        let mut file = File::create(&input).unwrap();
        file.write_all(&gba_rom(1000, 1000, 0xFF)).unwrap();
        file.set_len(MAX_ROM_BYTES + 1).unwrap();
        drop(file);
        for untrim in [false, true] {
            let err = rewrite_rom(
                &NoProgress,
                input.clone(),
                output.clone(),
                false,
                CancelToken::new(),
                untrim,
            )
            .await
            .unwrap_err();
            assert!(matches!(err, TrimError::TooLarge(_)), "{err}");
            assert!(!output.exists());
        }
    }

    #[test]
    fn a_ds_rom_without_a_footer_grows_to_its_chip_size() {
        let restored = |len: usize, capacity: u8| {
            detect(&ds_rom(len, len, 0xFF, 0x1000, capacity))
                .unwrap()
                .map(|restore| restore.restored_len as usize)
        };
        assert_eq!(restored(100 * KIB, 3), Some(1024 * KIB));
        assert_eq!(restored(128 * KIB, 3), Some(1024 * KIB));
        assert_eq!(restored(100 * KIB, 12), Some(MAX_ROM_BYTES as usize));
        // A chip smaller than the file, or a code no chip has, is no guide.
        assert_eq!(restored(300 * KIB, 0), Some(512 * KIB));
        assert_eq!(restored(100 * KIB, 13), Some(128 * KIB));
        assert_eq!(restored(100 * KIB, 0xFF), Some(128 * KIB));
        assert_eq!(restored(128 * KIB, 0), None);
    }

    /// Such a ROM is still detected, for a caller that can check the guess,
    /// but never untrimmed, not even one that already has its chip's size.
    #[tokio::test]
    async fn a_ds_rom_shorter_than_its_data_is_incomplete() {
        let complete = ds_rom(100 * KIB, 100 * KIB, 0xFF, 100 * KIB as u32, 3);
        assert_eq!(untrim(&complete).await.unwrap().len(), 1024 * KIB);
        for (len, used, capacity, restored_len) in [
            (100 * KIB, 100 * KIB as u32 + 1, 3, 1024 * KIB),
            (100 * KIB, u32::MAX, 3, 1024 * KIB),
            (128 * KIB, 200 * KIB as u32, 0, 128 * KIB),
        ] {
            let rom = ds_rom(len, len, 0xFF, used, capacity);
            let restore = detect(&rom).unwrap().unwrap();
            assert!(restore.is_incomplete());
            assert_eq!(restore.restored_len, restored_len as u64);
            assert!(matches!(
                untrim(&rom).await,
                Err(TrimError::Incomplete(size)) if size == u64::from(used)
            ));
        }
    }

    /// Only a guessed size is warned about.
    #[tokio::test]
    async fn untrimming_without_a_footer_warns_that_the_size_is_a_guess() {
        let warnings = |progress: &RecordingProgress| -> Vec<String> {
            progress
                .take_events()
                .into_iter()
                .filter_map(|event| match event {
                    ProgressEvent::Warn { message } => Some(message),
                    _ => None,
                })
                .collect()
        };
        let progress = RecordingProgress::default();
        let rom = gba_rom(100 * KIB, 100 * KIB, 0xFF);
        let mut expected = rom.clone();
        expected.resize(128 * KIB, 0xFF);
        assert!(rewrite(&rom, true, &progress).await.unwrap() == expected);
        let warned = warnings(&progress);
        assert_eq!(warned.len(), 1, "{warned:?}");
        assert!(warned[0].starts_with("game.rom "), "{warned:?}");

        let trimmed = trim(&gba_rom(128 * KIB, 3000, 0xFF)).await.unwrap();
        rewrite(&trimmed, true, &progress).await.unwrap();
        assert!(warnings(&progress).is_empty());
    }

    #[tokio::test]
    async fn a_trim_that_would_not_shrink_the_file_is_refused() {
        // The data ends at 1000, so the cut sits at 1024.
        let nothing = trim(&gba_rom(1024 + 12, 1000, 0xFF)).await;
        assert!(matches!(nothing, Err(TrimError::NothingToTrim)));
        let trimmed = trim(&gba_rom(1024 + 13, 1000, 0xFF)).await.unwrap();
        assert_eq!(trimmed.len(), 1024 + 12);

        let full = trim(&gba_rom(4 * KIB, 4 * KIB, 0xFF)).await;
        assert!(matches!(full, Err(TrimError::NothingToTrim)));
        // A dump cut inside its own data has only data left.
        let short = trim(&ds_rom(4 * KIB, 1000, 0xFF, u32::MAX, 0)).await;
        assert!(matches!(short, Err(TrimError::NothingToTrim)));
    }

    #[tokio::test]
    async fn a_full_size_rom_is_not_untrimmed() {
        let full = untrim(&gba_rom(4 * KIB, 1000, 0xFF)).await;
        assert!(matches!(full, Err(TrimError::NotTrimmed)));
    }

    #[tokio::test]
    async fn other_files_are_no_cartridges() {
        let mut bad_logo = gba_rom(3000, 1000, 0xFF);
        bad_logo[0x10] ^= 0xFF;
        let mut bad_checksum = ds_rom(3000, 1000, 0xFF, 0, 0);
        bad_checksum[0x15C] = 0;
        for rom in [bad_logo, bad_checksum, vec![0xFF; 16], Vec::new()] {
            assert!(matches!(trim(&rom).await, Err(TrimError::UnknownCartridge)));
            assert!(matches!(
                untrim(&rom).await,
                Err(TrimError::UnknownCartridge)
            ));
        }
    }

    #[tokio::test]
    async fn an_existing_output_is_kept_without_force() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.gba");
        let output = derive_trimmed_path(&input);
        std::fs::write(&input, gba_rom(64 * KIB, 3000, 0xFF)).unwrap();
        std::fs::write(&output, b"existing").unwrap();
        let run = |force| {
            trim_rom(
                &NoProgress,
                input.clone(),
                output.clone(),
                force,
                CancelToken::new(),
            )
        };

        assert!(matches!(
            run(false).await,
            Err(TrimError::OutputAlreadyExists)
        ));
        assert_eq!(std::fs::read(&output).unwrap(), b"existing");
        run(true).await.unwrap();
        assert_eq!(std::fs::read(&output).unwrap().len(), 3072 + 12);
    }
}
