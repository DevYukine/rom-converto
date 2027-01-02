//! Builds an installable 3DS Virtual Console title (CIA) from a GBA ROM. The
//! title runs the ROM on the console's GBA hardware, through AGB_FIRM.

mod error;
mod home_menu;
mod ncch;
mod rom;

pub use error::{GbaToCiaError, GbaToCiaResult};
pub use rom::{GbaSaveType, parse_title_id};

use std::fs::File;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use binrw::BinWrite;
use log::info;
use sha2::{Digest, Sha256};

use self::home_menu::{build_banner, build_smdh, load_picture};
use self::ncch::{EXHEADER, Ncch, TitleSpec, save_data_size};
use self::rom::{GbaRom, image_len};
use super::cci_to_cia::build_cia_preamble;
use crate::nintendo::ctr::models::cia::MetaData;
use crate::nintendo::ctr::models::title_metadata::{ContentChunkRecord, ContentType};
use crate::nintendo::ctr::util::check_cancel;
use crate::util::bytes::u32_le;
use crate::util::maker_codes::lookup_maker;
use crate::util::{
    AtomicProgress, CancelToken, ProgressReporter, derive_output_stem, run_scratch_write,
    spawn_blocking_with_progress,
};

const ICON_PNG: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../resources/ctr_gba_vc/icon.png"
));

const BANNER_PNG: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../resources/ctr_gba_vc/banner.png"
));

/// Bytes hashed or written between two checks for a cancel.
const CHUNK_LEN: usize = 1024 * 1024;

/// At least the size of everything in the CIA besides the ROM. The
/// banner, about 110 KiB, is the largest part of it.
const OVERHEAD: u64 = 256 * 1024;

/// What [`gba_to_cia`] should not take from the ROM or its defaults.
#[derive(Debug, Clone, Default)]
pub struct GbaToCiaOptions {
    /// The save hardware to emulate. `None` detects it.
    pub save_type: Option<GbaSaveType>,
    /// Whether to emulate a clock. `None` detects it.
    pub rtc: Option<bool>,
    /// The name the HOME Menu shows, one that [`parse_title`] accepts. `None`
    /// uses the input file's name.
    pub title: Option<String>,
    /// The title ID, one that [`parse_title_id`] accepts. `None` derives it
    /// from the ROM content.
    pub title_id: Option<u64>,
    /// PNG or JPEG for the HOME Menu icon. `None` uses a built-in picture.
    pub icon: Option<PathBuf>,
    /// PNG or JPEG for the HOME Menu banner. `None` uses a built-in picture.
    pub banner: Option<PathBuf>,
}

/// Cleans up a title for the HOME Menu: a space for each control character, and
/// no whitespace around it.
///
/// # Errors
/// Returns [`GbaToCiaError::EmptyTitle`] when nothing is left.
pub fn parse_title(text: &str) -> GbaToCiaResult<String> {
    match text.replace(char::is_control, " ").trim() {
        "" => Err(GbaToCiaError::EmptyTitle),
        title => Ok(title.to_string()),
    }
}

/// Default output path: the input with a `.cia` extension.
pub fn derive_gba_cia_path(input: &Path) -> PathBuf {
    input.with_extension("cia")
}

/// Upper bound for the size of the CIA built from a ROM of `rom_len` bytes,
/// for free space checks.
pub fn gba_cia_size(rom_len: u64) -> u64 {
    image_len(rom_len) + OVERHEAD
}

/// Builds a Virtual Console CIA at `output` from the GBA ROM at `input`,
/// overwriting an existing file. Guesses about the ROM are reported as
/// warnings before the write starts.
///
/// # Errors
/// Fails with a [`GbaToCiaError`] when the input is no GBA ROM, or an option
/// or image cannot be used. Also fails on I/O errors and when cancelled, and
/// leaves `output` untouched then.
pub async fn gba_to_cia(
    input: &Path,
    output: &Path,
    options: &GbaToCiaOptions,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<()> {
    let job_input = input.to_path_buf();
    let job_options = options.clone();
    let job_cancel = cancel.clone();
    let title = spawn_blocking_with_progress(progress, move |progress| {
        prepare(&job_input, &job_options, progress, &job_cancel)
    })
    .await?;

    // The content is read twice, for its hash and for the write.
    progress.start(2 * title.content.size(), "Converting GBA ROM to CIA");
    run_scratch_write(
        output,
        true,
        progress,
        &cancel,
        move |file, bytes_done, cancel| {
            let progress = AtomicProgress {
                counter: bytes_done,
            };
            title.write(file, &progress, &cancel)
        },
    )
    .await?;

    info!(
        "Converted GBA ROM to CIA: {} -> {}",
        input.display(),
        output.display()
    );
    Ok(())
}

/// A title ready to be hashed and written.
struct PreparedTitle {
    title_id: u64,
    save_data_size: u32,
    content: Ncch,
    meta: Vec<u8>,
}

/// Reads the ROM and images, settles every option, and lays out the title.
fn prepare(
    input: &Path,
    options: &GbaToCiaOptions,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<PreparedTitle> {
    let file_name = input.file_name().unwrap_or_default();
    let name = match &options.title {
        Some(title) => parse_title(title)?,
        None => parse_title(&derive_output_stem(file_name).to_string_lossy())?,
    };
    let icon = load_picture(options.icon.as_deref(), ICON_PNG, home_menu::ICON)?;
    let banner = load_picture(options.banner.as_deref(), BANNER_PNG, home_menu::BANNER)?;

    let warn = |message: &str| {
        progress.warn(&format!("{}: {message}", file_name.to_string_lossy()));
    };
    let mut file = File::open(input).with_context(|| format!("opening {}", input.display()))?;
    let rom = GbaRom::read(&mut file, &warn)?;
    let save_type = match options.save_type {
        Some(save_type) => save_type,
        None => rom.detect_save_type(&warn),
    };
    let clock = rom.resolve_clock(options.rtc, save_type, &warn)?;
    let title_id = options.title_id.unwrap_or(rom.title_id);
    info!(
        "{}: title ID {title_id:016X}, save type {}, clock {}",
        file_name.to_string_lossy(),
        save_type.as_str(),
        if clock { "on" } else { "off" }
    );

    let publisher = lookup_maker(&rom.maker_code).unwrap_or_default();
    let smdh = build_smdh(&name, publisher, &icon);
    let content = Ncch::build(
        rom,
        &TitleSpec {
            title_id,
            save_type,
            clock,
            banner: &build_banner(&banner),
            smdh: &smdh,
        },
        cancel,
    )?;

    let meta_data = MetaData {
        dependency_list: EXHEADER[0x40..0x1C0].to_vec(),
        reserved1: vec![0; 0x180],
        core_version: u32_le(EXHEADER, 0x208),
        reserved2: vec![0; 0xFC],
        icon_data: smdh,
    };
    let mut meta = Vec::with_capacity(MetaData::SERIALIZED_LEN);
    meta_data.write(&mut Cursor::new(&mut meta))?;

    Ok(PreparedTitle {
        title_id,
        save_data_size: save_data_size(save_type),
        content,
        meta,
    })
}

impl PreparedTitle {
    fn write(
        &self,
        mut out: File,
        progress: &dyn ProgressReporter,
        cancel: &CancelToken,
    ) -> Result<()> {
        let mut content_hash = Sha256::new();
        for_each_chunk(&self.content.parts(), cancel, |chunk| {
            content_hash.update(chunk);
            progress.inc(chunk.len() as u64);
            Ok(())
        })?;
        let preamble = build_cia_preamble(
            self.title_id,
            self.save_data_size,
            vec![ContentChunkRecord {
                content_id: 0,
                content_index: 0,
                content_type: ContentType(0),
                content_size: self.content.size(),
                hash: content_hash.finalize().to_vec(),
            }],
            self.meta.len() as u32,
        )?;

        out.write_all(&preamble)?;
        for_each_chunk(&self.content.parts(), cancel, |chunk| {
            out.write_all(chunk)?;
            progress.inc(chunk.len() as u64);
            Ok(())
        })?;
        // The content ends on a 0x200 boundary, so the meta data needs no
        // padding before it.
        out.write_all(&self.meta)?;
        Ok(())
    }
}

/// Hands `parts` to `sink` in chunks, with a check for a cancel before each.
fn for_each_chunk(
    parts: &[&[u8]],
    cancel: &CancelToken,
    mut sink: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    for chunk in parts.iter().flat_map(|part| part.chunks(CHUNK_LEN)) {
        check_cancel(cancel)?;
        sink(chunk)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use binrw::{BinRead, Endian};

    use super::*;
    use crate::nintendo::agb::tests::fixture;
    use crate::nintendo::ctr::info::{CtrFormat, read_info};
    use crate::nintendo::ctr::models::cia::CiaFile;
    use crate::nintendo::ctr::seed::SeedSource;
    use crate::nintendo::ctr::verify::{CtrVerifyOptions, CtrVerifyResult, verify_cia, verify_ctr};
    use crate::runner::RecordingProgress;
    use crate::runner::models::ProgressEvent;
    use crate::util::{Cancelled, NoProgress};

    /// Writes a 3000-byte ROM linked with the save library `tag` to `dir`.
    fn write_rom(dir: &Path, tag: &str) -> PathBuf {
        let mut rom = fixture();
        rom.extend_from_slice(tag.as_bytes());
        rom.resize(3000, 0x5A);
        let path = dir.join("Test Game.gba");
        std::fs::write(&path, rom).unwrap();
        path
    }

    #[tokio::test]
    async fn the_cia_reads_back_and_verifies() {
        let dir = tempfile::tempdir().unwrap();
        let input = write_rom(dir.path(), "FLASH1M_V103");
        let output = derive_gba_cia_path(&input);
        let options = GbaToCiaOptions::default();
        gba_to_cia(&input, &output, &options, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        let info = read_info(&output, &SeedSource::default()).unwrap();
        assert_eq!(info.format, CtrFormat::Cia);
        assert_eq!(info.product_code, "CTR-N-ATRP");
        let titles = info.smdh.unwrap().titles;
        let english = titles.iter().find(|t| t.language == "English").unwrap();
        assert_eq!(english.short_description, "Test Game");
        assert_eq!(english.publisher, "Nintendo");

        let hashes = CtrVerifyOptions {
            verify_content_hashes: true,
        };
        let cancel = CancelToken::new();
        let verified = verify_cia(&output, &hashes, &NoProgress, &cancel)
            .await
            .unwrap();
        assert_eq!(verified.content_hashes_valid, Some(true));
        assert_eq!(verified.title_id, info.title_id);

        let bytes = std::fs::read(&output).unwrap();
        assert!(bytes.len() as u64 <= gba_cia_size(3000));
        let cia = CiaFile::read_options(&mut Cursor::new(&bytes), Endian::Little, ()).unwrap();
        assert_eq!(cia.tmd.header.save_data_size, 0x4_0400);
        let meta = cia.meta_data.unwrap();
        assert!(meta.dependency_list == EXHEADER[0x40..0x1C0]);
        assert_eq!(meta.icon_data[..4], *b"SMDH");

        let content = dir.path().join("content.cxi");
        std::fs::write(&content, &cia.content_data).unwrap();
        let CtrVerifyResult::Ncsd(ncch) = verify_ctr(&content, &hashes, &NoProgress, &cancel)
            .await
            .unwrap()
        else {
            panic!("content 0 is not an NCCH");
        };
        let partition = &ncch.partitions[0];
        assert_eq!(partition.exheader_hash_valid, Some(true));
        assert_eq!(partition.exefs_hash_valid, Some(true));
        assert_eq!(partition.romfs_hash_valid, Some(true));
    }

    #[tokio::test]
    async fn guesses_are_reported_before_the_write_and_progress_adds_up() {
        let dir = tempfile::tempdir().unwrap();
        let input = write_rom(dir.path(), "");
        let output = dir.path().join("game.cia");
        let options = GbaToCiaOptions::default();
        let progress = RecordingProgress::default();
        gba_to_cia(&input, &output, &options, &progress, CancelToken::new())
            .await
            .unwrap();

        let (mut total, mut advanced) = (0, 0);
        let mut warnings = Vec::new();
        for event in progress.take_events() {
            match event {
                ProgressEvent::Warn { message } => {
                    assert_eq!(total, 0, "warned after the start: {message}");
                    warnings.push(message);
                }
                ProgressEvent::Start { total: size, .. } => total = size,
                ProgressEvent::Advance { delta, .. } => advanced += delta,
                _ => {}
            }
        }
        assert!(total > 0);
        assert_eq!(advanced, total);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].starts_with("Test Game.gba: "), "{warnings:?}");
        assert!(warnings[0].contains("--save-type"), "{warnings:?}");
    }

    #[tokio::test]
    async fn a_blank_title_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let input = write_rom(dir.path(), "SRAM_V113");
        let output = dir.path().join("game.cia");
        let options = GbaToCiaOptions {
            title: Some(" \t".to_string()),
            ..Default::default()
        };
        let err = gba_to_cia(&input, &output, &options, &NoProgress, CancelToken::new())
            .await
            .unwrap_err();
        assert!(matches!(
            err.downcast_ref::<GbaToCiaError>(),
            Some(GbaToCiaError::EmptyTitle)
        ));
        assert!(!output.exists());
    }

    #[test]
    fn a_title_keeps_only_what_the_home_menu_can_show() {
        assert_eq!(parse_title(" My\tGame\0\n").unwrap(), "My Game");
        for blank in ["", " \t", "\0", " \0 "] {
            assert!(
                matches!(parse_title(blank), Err(GbaToCiaError::EmptyTitle)),
                "{blank:?}"
            );
        }
    }

    /// Cancels the run when the write starts.
    struct CancelOnStart(CancelToken);

    impl ProgressReporter for CancelOnStart {
        fn start(&self, _: u64, _: &str) {
            self.0.cancel();
        }
        fn inc(&self, _: u64) {}
        fn finish(&self) {}
    }

    #[tokio::test]
    async fn a_cancelled_run_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let input = write_rom(dir.path(), "SRAM_V113");
        let output = dir.path().join("game.cia");
        let options = GbaToCiaOptions::default();

        let cancel = CancelToken::new();
        cancel.cancel();
        let before = gba_to_cia(&input, &output, &options, &NoProgress, cancel).await;
        let cancel = CancelToken::new();
        let progress = CancelOnStart(cancel.clone());
        let during = gba_to_cia(&input, &output, &options, &progress, cancel).await;

        for result in [before, during] {
            let err = result.unwrap_err();
            assert!(Cancelled::in_chain(&err), "{err:#}");
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn the_size_estimate_stops_at_the_largest_rom() {
        let largest = gba_cia_size(32 * 1024 * 1024);
        assert!(largest > 32 * 1024 * 1024);
        assert_eq!(gba_cia_size(u64::MAX), largest);
    }
}
