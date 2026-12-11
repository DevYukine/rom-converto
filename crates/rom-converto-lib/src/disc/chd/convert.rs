//! Disc image to CHD compression: DVD, CD, and laserdisc writer entry points.

use crate::disc::cd::{CD_HUNK_BYTES, IO_BUFFER_SIZE, SECTOR_SIZE};
use crate::disc::chd::error::{ChdError, ChdResult};
use crate::disc::chd::gdi::{TrackChain, TrackSource, check_track_count, cue_gd_layout, gd_layout};
use crate::disc::chd::writer::ChdWriter;
use crate::disc::chd::writer::metadata::track_frames;
use crate::disc::cue::CueParser;
use crate::disc::cue::models::{CueFile, CueSheet, FileType, Index, Msf, Track, TrackType};
use crate::disc::laserdisc::avi::AviFile;
use crate::sega::katana::{GdiTrack, parse_gdi_index};
use crate::util::iso9660::{DiscKind, detect_disc_kind};
use crate::util::{
    BYTES_PER_MB, CancelToken, DREAMCAST_CHD_WARNING, ProgressReporter, dreamcast_boot_signature,
    run_scratch_write,
};
use log::{debug, info, warn};
use std::path::PathBuf;
use tokio::fs;
use tokio::io::AsyncReadExt;

use super::*;

/// Compress a 2048-byte-sector ISO (PS2 DVD, PSP UMD) to a DVD-mode
/// CHD, the equivalent of the reference DVD-mode writer's output.
pub async fn convert_iso_to_chd(
    progress: &dyn ProgressReporter,
    iso_path: PathBuf,
    output_path: PathBuf,
    opts: ChdOptions,
    cancel: CancelToken,
) -> ChdResult<()> {
    convert_iso_to_chd_with_kind(progress, iso_path, output_path, opts, None, cancel).await
}

/// DVD-mode compress with an already-detected [`DiscKind`], so the
/// auto-routing in [`convert_disc_to_chd`] does not probe twice.
pub(crate) async fn convert_iso_to_chd_with_kind(
    progress: &dyn ProgressReporter,
    iso_path: PathBuf,
    output_path: PathBuf,
    opts: ChdOptions,
    kind: Option<DiscKind>,
    cancel: CancelToken,
) -> ChdResult<()> {
    validate_chd_options(&opts, true)?;
    if fs::metadata(&output_path).await.is_ok() && !opts.force {
        return Err(ChdError::ChdFileAlreadyExists);
    }

    let iso_size = fs::metadata(&iso_path).await?.len();

    let kind = match kind {
        Some(kind) => kind,
        None => {
            let detect_path = iso_path.clone();
            tokio::task::spawn_blocking(move || detect_disc_kind(&detect_path)).await??
        }
    };
    debug!("Detected disc kind: {:?}", kind);
    if kind == DiscKind::Ps2Cd {
        warn!(
            "{:?} looks like a CD-media PS2 game; if the original disc had audio \
             tracks, convert from its bin/cue instead so they survive",
            iso_path
        );
    }

    let hunk_size = opts.hunk_size.unwrap_or(match kind {
        DiscKind::Psp => DVD_HUNK_BYTES_PSP,
        _ => DVD_HUNK_BYTES_DEFAULT,
    });

    let ps3 = if kind == DiscKind::Ps3 {
        let plan_path = iso_path.clone();
        let (key, decrypt) = (opts.ps3_key.clone(), opts.decrypt);
        tokio::task::spawn_blocking(move || {
            crate::sony::ps3::plan_chd_source(&plan_path, key.as_ref(), decrypt)
        })
        .await??
    } else {
        None
    };
    let iso_size = ps3.as_ref().map_or(iso_size, |reader| reader.size());

    let total_mb = iso_size as f64 / BYTES_PER_MB;
    progress.start(
        iso_size,
        &format!("Compressing to CHD (~{:.2} MB)", total_mb),
    );

    let iso_owned = iso_path.clone();
    let codecs = opts.codecs.clone().unwrap_or_else(default_dvd_codecs);
    let level = opts.level;
    run_scratch_write(
        &output_path,
        true,
        progress,
        &cancel,
        move |file, bytes_done, cancel| -> ChdResult<()> {
            let mut writer = ChdWriter::create_dvd(file, iso_size, hunk_size, codecs, level)?;
            match ps3 {
                Some(mut reader) => {
                    writer.compress_all_hunks_dvd(&mut reader, &bytes_done, &cancel)?
                }
                None => {
                    let iso_file = std::fs::File::open(&iso_owned)?;
                    let mut iso_reader =
                        std::io::BufReader::with_capacity(IO_BUFFER_SIZE, iso_file);
                    writer.compress_all_hunks_dvd(&mut iso_reader, &bytes_done, &cancel)?
                }
            }
            writer.finalize()?;
            Ok(())
        },
    )
    .await?;

    let chd_size = fs::metadata(&output_path).await?.len();
    let compression_ratio = (chd_size as f64 / iso_size as f64) * 100.0;
    info!(
        "Original: {:.2} MB, CHD: {:.2} MB ({:.1}% compression ratio)",
        total_mb,
        chd_size as f64 / BYTES_PER_MB,
        compression_ratio
    );
    Ok(())
}

/// The track list the reference CD writer synthesizes for a flat `.iso`
/// input: one MODE1/2048 data track starting at frame 0.
fn synth_mode1_2048_cue_sheet() -> CueSheet {
    CueSheet {
        files: vec![CueFile {
            filename: String::new(),
            file_type: FileType::Binary,
        }],
        tracks: vec![Track {
            number: 1,
            track_type: TrackType::Mode1_2048,
            indices: vec![Index {
                number: 1,
                position: Msf::from_lba(0),
            }],
            pregap: None,
            postgap: None,
            file_index: 0,
        }],
        high_density_start: None,
    }
}

/// Compress a CD-media 2048-byte-sector ISO (PS1, PS2-CD) to a
/// CD-mode CHD with a single MODE1/2048 track, the equivalent of
/// the reference CD-mode writer's output for `game.iso`.
pub async fn convert_iso_to_cd_chd(
    progress: &dyn ProgressReporter,
    iso_path: PathBuf,
    output_path: PathBuf,
    opts: ChdOptions,
    cancel: CancelToken,
) -> ChdResult<()> {
    validate_chd_options(&opts, false)?;
    if fs::metadata(&output_path).await.is_ok() && !opts.force {
        return Err(ChdError::ChdFileAlreadyExists);
    }

    let sector_data_size = TrackType::Mode1_2048.block_size() as u64;
    let iso_size = fs::metadata(&iso_path).await?.len();
    if iso_size == 0 || !iso_size.is_multiple_of(sector_data_size) {
        return Err(ChdError::IsoNotSectorAligned { size: iso_size });
    }
    let data_sectors: u32 = (iso_size / sector_data_size)
        .try_into()
        .map_err(|_| ChdError::InvalidHunkSize)?;
    let total_sectors = padded_track_frames(data_sectors);
    let cue_sheet = synth_mode1_2048_cue_sheet();

    debug!("CD-mode iso: {data_sectors} data sectors, {total_sectors} padded frames");
    let total_mb = iso_size as f64 / BYTES_PER_MB;
    progress.start(
        iso_size,
        &format!("Compressing to CHD (~{:.2} MB)", total_mb),
    );

    let iso_owned = iso_path.clone();
    let codecs = opts.codecs.clone().unwrap_or_else(default_cd_codecs);
    let level = opts.level;
    run_scratch_write(
        &output_path,
        true,
        progress,
        &cancel,
        move |file, bytes_done, cancel| -> ChdResult<()> {
            let iso_file = std::fs::File::open(&iso_owned)?;
            let mut iso_reader = std::io::BufReader::with_capacity(IO_BUFFER_SIZE, iso_file);

            let mut writer = ChdWriter::create(
                file,
                &[data_sectors],
                CD_HUNK_BYTES,
                &cue_sheet,
                codecs,
                level,
            )?;
            writer.compress_all_hunks(
                &mut iso_reader,
                sector_data_size as usize,
                &bytes_done,
                &cancel,
            )?;
            writer.finalize()?;
            Ok(())
        },
    )
    .await?;

    let chd_size = fs::metadata(&output_path).await?.len();
    let compression_ratio = (chd_size as f64 / iso_size as f64) * 100.0;
    info!(
        "Original: {:.2} MB, CHD: {:.2} MB ({:.1}% compression ratio)",
        total_mb,
        chd_size as f64 / BYTES_PER_MB,
        compression_ratio
    );
    Ok(())
}

/// Compress a laserdisc `.avi` rip to an LD-mode CHD, the equivalent of
/// the reference laserdisc writer. The `avhu` codec, per-field hunk size,
/// and field count are all derived from the AVI's own headers, so
/// `opts.codecs`, `opts.level`, and `opts.hunk_size` must be unset.
///
/// # Errors
/// Returns [`ChdError::LdRejectsOverride`] if `opts` sets a codec list,
/// compression level, or hunk size.
pub async fn convert_avi_to_chd(
    progress: &dyn ProgressReporter,
    avi_path: PathBuf,
    output_path: PathBuf,
    opts: ChdOptions,
    cancel: CancelToken,
) -> ChdResult<()> {
    if opts.codecs.is_some() {
        return Err(ChdError::LdRejectsOverride { knob: "codecs" });
    }
    if opts.level.is_some() {
        return Err(ChdError::LdRejectsOverride { knob: "level" });
    }
    if opts.hunk_size.is_some() {
        return Err(ChdError::LdRejectsOverride { knob: "hunk-size" });
    }
    if fs::metadata(&output_path).await.is_ok() && !opts.force {
        return Err(ChdError::ChdFileAlreadyExists);
    }

    let avi_size = fs::metadata(&avi_path).await?.len();
    let total_mb = avi_size as f64 / BYTES_PER_MB;
    progress.start(
        avi_size,
        &format!("Compressing to CHD (~{:.2} MB)", total_mb),
    );

    let avi_owned = avi_path.clone();
    run_scratch_write(
        &output_path,
        true,
        progress,
        &cancel,
        move |file, bytes_done, cancel| -> ChdResult<()> {
            let mut avi = AviFile::open(&avi_owned)?;
            let params = avi.ld_params()?;

            let mut writer = ChdWriter::create_ld(file, &params)?;
            writer.compress_all_hunks_ld(&mut avi, &params, &bytes_done, &cancel)?;
            writer.finalize()?;
            Ok(())
        },
    )
    .await?;

    let chd_size = fs::metadata(&output_path).await?.len();
    let compression_ratio = (chd_size as f64 / avi_size as f64) * 100.0;
    info!(
        "Original: {:.2} MB, CHD: {:.2} MB ({:.1}% compression ratio)",
        total_mb,
        chd_size as f64 / BYTES_PER_MB,
        compression_ratio
    );
    Ok(())
}

/// Read up to 64 KiB from the head of a data track for the Dreamcast
/// IP.BIN sniff. Advisory only: a missing or short file returns an empty
/// buffer rather than propagating the IO error.
async fn dreamcast_head_bytes(bin_path: &std::path::Path) -> Vec<u8> {
    const HEAD_LEN: usize = 0x10000;
    let Ok(mut file) = fs::File::open(bin_path).await else {
        return Vec::new();
    };
    let mut buf = vec![0u8; HEAD_LEN];
    match file.read(&mut buf).await {
        Ok(n) => {
            buf.truncate(n);
            buf
        }
        Err(_) => Vec::new(),
    }
}

/// Compresses a CUE/BIN CD image into a V5 CHD file at `output_path`.
/// Every FILE the cue references is ingested in order, so both a
/// single-bin image and a Redump-style one-bin-per-track set produce
/// the same CHD the reference CD writer would produce. A Redump
/// Dreamcast sheet with both `REM SINGLE-DENSITY AREA` and `REM
/// HIGH-DENSITY AREA` lines becomes a GD-ROM CHD (`CHGD` track
/// metadata) with the high-density area at LBA 45000.
///
/// # Errors
/// Returns [`ChdError::ChdFileAlreadyExists`] if the output exists and
/// `opts.force` is unset, [`ChdError::UnsupportedCueFileType`] if
/// a FILE is not `BINARY`, and [`ChdError::UnsupportedGdCue`] for a
/// GD-ROM sheet whose tracks cannot be laid out as a GD-ROM.
pub async fn convert_to_chd(
    progress: &dyn ProgressReporter,
    cue_path: PathBuf,
    output_path: PathBuf,
    opts: ChdOptions,
    cancel: CancelToken,
) -> ChdResult<()> {
    validate_chd_options(&opts, false)?;
    if fs::metadata(&output_path).await.is_ok() && !opts.force {
        return Err(ChdError::ChdFileAlreadyExists);
    }

    debug!("Parsing CUE file: {:?}", cue_path);
    let parser = CueParser::new(&cue_path);
    let cue_sheet = parser.parse().await?;

    if cue_sheet.files.is_empty() {
        return Err(ChdError::NoFileReferencedInCueSheet);
    }
    if cue_sheet.tracks.is_empty() {
        return Err(ChdError::NoTrackInCueSheet);
    }
    // WAVE/MP3/AIFF carry container headers, not raw sectors.
    if let Some(file) = cue_sheet
        .files
        .iter()
        .find(|file| !matches!(file.file_type, FileType::Binary))
    {
        return Err(ChdError::UnsupportedCueFileType {
            filename: file.filename.clone(),
        });
    }
    // The ingest reads uniform 2352-byte raw sectors; any other track
    // width would silently produce a corrupt CHD.
    if let Some(track) = cue_sheet
        .tracks
        .iter()
        .find(|t| t.track_type.block_size() != SECTOR_SIZE as u32)
    {
        return Err(ChdError::UnsupportedCueTrackWidth {
            cue_type: track.track_type.cue_string(),
        });
    }

    let cue_dir = cue_path.parent().unwrap_or(std::path::Path::new("."));
    let mut bins = Vec::with_capacity(cue_sheet.files.len());
    let mut file_sectors = Vec::with_capacity(cue_sheet.files.len());
    for (idx, file) in cue_sheet.files.iter().enumerate() {
        let bin_path = cue_dir.join(&file.filename);
        let bin_size = fs::metadata(&bin_path).await?.len();
        let sectors: u32 = (bin_size / SECTOR_SIZE as u64)
            .try_into()
            .map_err(|_| ChdError::InvalidHunkSize)?;
        debug!("BIN file {:?}: {} sectors", bin_path, sectors);
        file_sectors.push(sectors);
        // A FILE no track lands in owns no frames, so it must not be
        // streamed either or every later track would read shifted bytes.
        if cue_sheet.tracks.iter().any(|t| t.file_index == idx) {
            bins.push(TrackSource {
                path: bin_path,
                bytes: sectors as u64 * SECTOR_SIZE as u64,
                sector_width: SECTOR_SIZE,
            });
        }
    }

    let gd_tracks = match cue_sheet.high_density_start {
        Some(start) => Some(cue_gd_layout(
            &cue_sheet,
            start,
            &track_frames(&cue_sheet, &file_sectors)?,
        )?),
        None => None,
    };

    if gd_tracks.is_none() {
        let first_bin = cue_dir.join(&cue_sheet.files[cue_sheet.tracks[0].file_index].filename);
        if dreamcast_boot_signature(&dreamcast_head_bytes(&first_bin).await) {
            progress.warn(DREAMCAST_CHD_WARNING);
        }
    }

    let total_bytes: u64 = bins.iter().map(|bin| bin.bytes).sum();
    debug!("Creating CHD file: {:?}", output_path);

    let total_mb = (total_bytes as f64) / BYTES_PER_MB;
    progress.start(
        total_bytes,
        &format!("Compressing to CHD (~{:.2} MB)", total_mb),
    );

    let codecs = opts.codecs.clone().unwrap_or_else(default_cd_codecs);
    let level = opts.level;
    run_scratch_write(
        &output_path,
        true,
        progress,
        &cancel,
        move |file, bytes_done, cancel| -> ChdResult<()> {
            let mut bin_reader = TrackChain::new(bins);

            let mut writer = match &gd_tracks {
                Some(tracks) => {
                    ChdWriter::create_gdrom(file, tracks, CD_HUNK_BYTES, codecs, level)?
                }
                None => ChdWriter::create(
                    file,
                    &file_sectors,
                    CD_HUNK_BYTES,
                    &cue_sheet,
                    codecs,
                    level,
                )?,
            };

            writer.compress_all_hunks(&mut bin_reader, SECTOR_SIZE, &bytes_done, &cancel)?;
            writer.finalize()?;
            Ok(())
        },
    )
    .await?;

    log_compression(total_bytes, fs::metadata(&output_path).await?.len());
    debug!("Conversion complete");
    Ok(())
}

fn log_compression(total_bytes: u64, chd_size: u64) {
    let saved_bytes = total_bytes.saturating_sub(chd_size);
    let compression_ratio = (chd_size as f64 / total_bytes as f64) * 100.0;
    info!(
        "Original: {:.2} MB, CHD: {:.2} MB, Saved: {:.2} MB ({:.1}% compression ratio)",
        total_bytes as f64 / BYTES_PER_MB,
        chd_size as f64 / BYTES_PER_MB,
        saved_bytes as f64 / BYTES_PER_MB,
        compression_ratio
    );
}

/// Compresses a Dreamcast `.gdi` track set into a GD-ROM CHD at
/// `output_path`: `CHGD` track metadata, with the gaps between tracks
/// (including the jump to the high-density area at LBA 45000) stored
/// as zero padding, laid out as the reference writer derives them from
/// the sheet. Data tracks may use 2352- or 2048-byte sectors.
///
/// # Errors
/// Returns [`ChdError::ChdFileAlreadyExists`] if the output exists and
/// `opts.force` is unset; [`ChdError::InvalidGdi`] for a sheet that
/// cannot be parsed, disagrees with its declared count, numbers its
/// tracks out of order, starts a track beyond the LBA cap, or names a
/// file with more sectors than a CHD track can hold;
/// [`ChdError::TooManyGdiTracks`] for a sheet declaring more tracks
/// than a disc can hold; [`ChdError::GdiTrackFile`] for a track file
/// that cannot be opened or measured; [`ChdError::UnsupportedGdiTrack`]
/// for a track type the format does not define;
/// [`ChdError::EmptyGdiTrack`] for a track file shorter than one
/// sector; and [`ChdError::GdiTrackOverlap`] when a track starts
/// before the previous one ends.
pub async fn convert_gdi_to_chd(
    progress: &dyn ProgressReporter,
    gdi_path: PathBuf,
    output_path: PathBuf,
    opts: ChdOptions,
    cancel: CancelToken,
) -> ChdResult<()> {
    validate_chd_options(&opts, false)?;
    if fs::metadata(&output_path).await.is_ok() && !opts.force {
        return Err(ChdError::ChdFileAlreadyExists);
    }

    debug!("Parsing GDI sheet: {:?}", gdi_path);
    let sheet_path = gdi_path.clone();
    let index = tokio::task::spawn_blocking(move || parse_gdi_index(&sheet_path))
        .await?
        .map_err(|e| ChdError::InvalidGdi(format!("{e:#}")))?;
    // Runs once, before any track file is touched.
    check_track_count(&index)?;
    let track_paths = index.track_paths(&gdi_path);

    // Opens and measures every track before the scratch output exists,
    // so an unreadable file fails with the track it belongs to.
    let (index, track_paths, sizes) = tokio::task::spawn_blocking(move || {
        let mut sizes = Vec::with_capacity(index.tracks.len());
        for (track, path) in index.tracks.iter().zip(&track_paths) {
            let open = |e| ChdError::GdiTrackFile {
                track: track.number,
                filename: track.filename.clone(),
                error: e,
            };
            let size = std::fs::File::open(path)
                .map_err(open)?
                .metadata()
                .map_err(open)?
                .len();
            sizes.push(size);
        }
        ChdResult::Ok((index, track_paths, sizes))
    })
    .await??;

    let files: Vec<(&GdiTrack, u64)> = index
        .tracks
        .iter()
        .zip(&sizes)
        .map(|(track, size)| (track, *size))
        .collect();
    let tracks = gd_layout(&files)?;
    let sources: Vec<TrackSource> = tracks
        .iter()
        .zip(&track_paths)
        .map(|(track, path)| {
            let sector_width = track.track_type.block_size() as usize;
            debug!(
                "Track {} {}: {} sectors",
                track.number,
                path.display(),
                track.source_frames()
            );
            TrackSource {
                path: path.clone(),
                bytes: u64::from(track.source_frames()) * sector_width as u64,
                sector_width,
            }
        })
        .collect();

    // The chain widens every sector to 2352 bytes, so progress counts
    // stream bytes rather than file bytes.
    let total_bytes: u64 = tracks
        .iter()
        .map(|t| u64::from(t.source_frames()) * SECTOR_SIZE as u64)
        .sum();
    debug!("Creating CHD file: {:?}", output_path);
    let total_mb = (total_bytes as f64) / BYTES_PER_MB;
    progress.start(
        total_bytes,
        &format!("Compressing to CHD (~{:.2} MB)", total_mb),
    );

    let codecs = opts.codecs.clone().unwrap_or_else(default_cd_codecs);
    let level = opts.level;
    run_scratch_write(
        &output_path,
        true,
        progress,
        &cancel,
        move |file, bytes_done, cancel| -> ChdResult<()> {
            let mut chain = TrackChain::new(sources);
            let mut writer = ChdWriter::create_gdrom(file, &tracks, CD_HUNK_BYTES, codecs, level)?;
            writer.compress_all_hunks(&mut chain, SECTOR_SIZE, &bytes_done, &cancel)?;
            writer.finalize()?;
            Ok(())
        },
    )
    .await?;

    log_compression(total_bytes, fs::metadata(&output_path).await?.len());
    debug!("Conversion complete");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disc::chd::reader::ChdFlavor;

    use crate::util::NoProgress;
    use test_fixtures::mixed_iso;

    async fn round_trip(allow_zstd: bool, hunk_size: Option<u32>) {
        let dir = tempfile::tempdir().unwrap();
        let iso = mixed_iso(11);
        let iso_path = dir.path().join("game.iso");
        std::fs::write(&iso_path, &iso).unwrap();

        let chd_path = dir.path().join("game.chd");
        convert_iso_to_chd(
            &NoProgress,
            iso_path,
            chd_path.clone(),
            ChdOptions {
                hunk_size,
                codecs: allow_zstd.then(|| vec![ChdCodec::Zstd]),
                level: None,
                force: false,
                ps3_key: None,
                decrypt: false,
            },
            CancelToken::new(),
        )
        .await
        .unwrap();

        verify_chd(
            &NoProgress,
            chd_path.clone(),
            None,
            false,
            CancelToken::new(),
        )
        .await
        .unwrap();

        // No extension on the output: the DVD path must derive .iso.
        let out_base = dir.path().join("restored");
        extract_from_chd(
            &NoProgress,
            chd_path,
            out_base.clone(),
            None,
            CancelToken::new(),
        )
        .await
        .unwrap();
        let restored = std::fs::read(out_base.with_extension("iso")).unwrap();
        assert_eq!(restored, iso);
    }

    #[tokio::test]
    async fn dvd_chd_round_trips_with_default_codecs() {
        round_trip(false, None).await;
    }

    #[tokio::test]
    async fn dvd_chd_round_trips_with_zstd_and_psp_hunks() {
        round_trip(true, Some(2048)).await;
    }

    /// `ChdOptions.codecs = None` must resolve to the reference DVD writer's
    /// default pack, filling the header slots in that exact order.
    #[tokio::test]
    async fn dvd_chd_default_codecs_match_chdman_slots() {
        let dir = tempfile::tempdir().unwrap();
        let iso = mixed_iso(8);
        let iso_path = dir.path().join("game.iso");
        std::fs::write(&iso_path, &iso).unwrap();
        let chd_path = dir.path().join("game.chd");
        convert_iso_to_chd(
            &NoProgress,
            iso_path,
            chd_path.clone(),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();

        let header = crate::disc::chd::reader::open_chd_sync(&chd_path)
            .unwrap()
            .header;
        assert_eq!(
            header.compressors(),
            [*b"lzma", *b"zlib", *b"huff", *b"flac"]
        );
    }

    /// `ChdOptions.codecs = None` must resolve to the reference CD writer's
    /// default pack, filling the header slots in that exact order.
    #[tokio::test]
    async fn cd_chd_default_codecs_match_chdman_slots() {
        let dir = tempfile::tempdir().unwrap();
        let iso = mixed_iso(8);
        let iso_path = dir.path().join("game.iso");
        std::fs::write(&iso_path, &iso).unwrap();
        let chd_path = dir.path().join("game.chd");
        convert_iso_to_cd_chd(
            &NoProgress,
            iso_path,
            chd_path.clone(),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();

        let header = crate::disc::chd::reader::open_chd_sync(&chd_path)
            .unwrap()
            .header;
        assert_eq!(
            header.compressors(),
            [*b"cdlz", *b"cdzl", *b"cdfl", [0u8; 4]]
        );
    }

    #[tokio::test]
    async fn corrupted_dvd_chd_fails_verify_and_extract() {
        let dir = tempfile::tempdir().unwrap();
        let iso = mixed_iso(16);
        let iso_path = dir.path().join("game.iso");
        std::fs::write(&iso_path, &iso).unwrap();

        let chd_path = dir.path().join("game.chd");
        convert_iso_to_chd(
            &NoProgress,
            iso_path,
            chd_path.clone(),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();

        // Flip a byte inside the hunk data region (after the header
        // and metadata, before the trailing map).
        let mut chd = std::fs::read(&chd_path).unwrap();
        let data_start = 124 + 17;
        let mid = data_start + (chd.len() - data_start) / 2;
        chd[mid] ^= 0xFF;
        std::fs::write(&chd_path, &chd).unwrap();

        assert!(
            verify_chd(
                &NoProgress,
                chd_path.clone(),
                None,
                false,
                CancelToken::new()
            )
            .await
            .is_err()
        );
        let out = dir.path().join("restored.iso");
        assert!(
            extract_from_chd(&NoProgress, chd_path, out, None, CancelToken::new())
                .await
                .is_err()
        );
    }

    /// Cross-checks against the reference tool; set ROMCONVERTO_CHDMAN to
    /// the binary path to enable. Covers both directions: its DVD-CHD
    /// output (with its huff/flac codec set) must extract and verify here,
    /// and this crate's DVD CHD must pass its verify.
    #[tokio::test]
    async fn chdman_dvd_parity() {
        let Some(chdman) = std::env::var_os("ROMCONVERTO_CHDMAN") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let iso = mixed_iso(64);
        let iso_path = dir.path().join("game.iso");
        std::fs::write(&iso_path, &iso).unwrap();

        let their_chd = dir.path().join("their.chd");
        let status = std::process::Command::new(&chdman)
            .args(["createdvd", "-i"])
            .arg(&iso_path)
            .arg("-o")
            .arg(&their_chd)
            .status()
            .expect("run chdman createdvd");
        assert!(status.success(), "chdman createdvd failed");

        verify_chd(
            &NoProgress,
            their_chd.clone(),
            None,
            false,
            CancelToken::new(),
        )
        .await
        .unwrap();
        let restored = dir.path().join("restored.iso");
        extract_from_chd(
            &NoProgress,
            their_chd,
            restored.clone(),
            None,
            CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&restored).unwrap(), iso);

        let our_chd = dir.path().join("our.chd");
        convert_iso_to_chd(
            &NoProgress,
            iso_path,
            our_chd.clone(),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();
        let status = std::process::Command::new(&chdman)
            .args(["verify", "-i"])
            .arg(&our_chd)
            .status()
            .expect("run chdman verify");
        assert!(status.success(), "chdman rejected our DVD CHD");
    }

    use crate::util::iso9660::test_fixtures::{IsoSpec, make_iso};

    fn ps1_iso() -> Vec<u8> {
        make_iso(&IsoSpec {
            system_id: b"PLAYSTATION",
            volume_sectors: 250_000,
            root_entries: &[(b"SYSTEM.CNF;1", false)],
            file_content: b"BOOT = cdrom:\\SLUS_000.01;1\r\nTCB = 4\r\n",
        })
    }

    fn ps2_iso(volume_sectors: u32) -> Vec<u8> {
        make_iso(&IsoSpec {
            system_id: b"PLAYSTATION",
            volume_sectors,
            root_entries: &[(b"SYSTEM.CNF;1", false)],
            file_content: b"BOOT2 = cdrom0:\\SLUS_123.45;1\r\nVER = 1.00\r\n",
        })
    }

    fn cd_track_metadata(path: &std::path::Path) -> String {
        let handle = crate::disc::chd::reader::open_chd_sync(path).unwrap();
        cd_track_metadata_text(&handle.metadata).expect("CHT2 metadata present")
    }

    fn has_dvd_tag(path: &std::path::Path) -> bool {
        crate::disc::chd::reader::open_chd_sync(path)
            .unwrap()
            .flavor()
            == ChdFlavor::Dvd
    }

    async fn auto_route(iso: &[u8], dir: &std::path::Path) -> PathBuf {
        let iso_path = dir.join("game.iso");
        std::fs::write(&iso_path, iso).unwrap();
        let chd_path = dir.join("game.chd");
        convert_disc_to_chd(
            &NoProgress,
            iso_path,
            chd_path.clone(),
            None,
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();
        chd_path
    }

    #[tokio::test]
    async fn ps1_iso_routes_to_cd_chd_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let iso = ps1_iso();
        let chd_path = auto_route(&iso, dir.path()).await;

        let meta = cd_track_metadata(&chd_path);
        assert!(meta.contains("TYPE:MODE1 "), "metadata: {meta}");
        assert!(meta.contains("FRAMES:20"), "metadata: {meta}");

        verify_chd(
            &NoProgress,
            chd_path.clone(),
            None,
            false,
            CancelToken::new(),
        )
        .await
        .unwrap();

        let out_cue = dir.path().join("restored.cue");
        extract_from_chd(
            &NoProgress,
            chd_path,
            out_cue.clone(),
            None,
            CancelToken::new(),
        )
        .await
        .unwrap();
        let cue = std::fs::read_to_string(&out_cue).unwrap();
        assert!(cue.contains("MODE1/2048"), "cue: {cue}");
        assert!(cue.contains("INDEX 01 00:00:00"), "cue: {cue}");
        assert_eq!(std::fs::read(out_cue.with_extension("bin")).unwrap(), iso);
    }

    #[tokio::test]
    async fn ps2cd_iso_routes_to_cd_chd() {
        let dir = tempfile::tempdir().unwrap();
        let chd_path = auto_route(&ps2_iso(300_000), dir.path()).await;
        assert!(cd_track_metadata(&chd_path).contains("TYPE:MODE1 "));
    }

    #[tokio::test]
    async fn dvd_media_and_unknown_isos_route_to_dvd_chd() {
        let dir = tempfile::tempdir().unwrap();
        for (name, iso) in [
            ("ps2dvd", ps2_iso(2_000_000)),
            (
                "psp",
                make_iso(&IsoSpec {
                    system_id: b"PSP GAME",
                    volume_sectors: 800_000,
                    root_entries: &[],
                    file_content: &[],
                }),
            ),
            ("unknown", mixed_iso(11)),
        ] {
            let sub = dir.path().join(name);
            std::fs::create_dir(&sub).unwrap();
            let chd_path = auto_route(&iso, &sub).await;
            assert!(has_dvd_tag(&chd_path), "{name} should be DVD-mode");
        }
    }

    /// 11 sectors is not a 4-frame multiple, so this also exercises
    /// the track padding: FRAMES records 11 while the extracted bin
    /// must drop the 1 padding frame and match the input exactly.
    #[tokio::test]
    async fn forced_cd_mode_on_iso_round_trips_with_padding() {
        let dir = tempfile::tempdir().unwrap();
        let iso = mixed_iso(11);
        let iso_path = dir.path().join("game.iso");
        std::fs::write(&iso_path, &iso).unwrap();
        let chd_path = dir.path().join("game.chd");
        convert_disc_to_chd(
            &NoProgress,
            iso_path,
            chd_path.clone(),
            Some(DiscMode::Cd),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();

        let meta = cd_track_metadata(&chd_path);
        assert!(meta.contains("FRAMES:11"), "metadata: {meta}");

        verify_chd(
            &NoProgress,
            chd_path.clone(),
            None,
            false,
            CancelToken::new(),
        )
        .await
        .unwrap();

        let out_cue = dir.path().join("restored.cue");
        extract_from_chd(
            &NoProgress,
            chd_path,
            out_cue.clone(),
            None,
            CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(out_cue.with_extension("bin")).unwrap(), iso);
    }

    #[tokio::test]
    async fn cd_chd_extract_rejects_non_cue_outputs() {
        let dir = tempfile::tempdir().unwrap();
        let (cue_path, _) = write_two_track_cue(dir.path());
        let chd_path = dir.path().join("game.chd");
        convert_to_chd(
            &NoProgress,
            cue_path,
            chd_path.clone(),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();

        let bin_path = dir.path().join("x.bin");
        let existing_bin = b"keep this bin unchanged";
        std::fs::write(&bin_path, existing_bin).unwrap();
        for extension in ["iso", "bin"] {
            let output = dir.path().join(format!("x.{extension}"));
            let err = extract_from_chd(
                &NoProgress,
                chd_path.clone(),
                output.clone(),
                None,
                CancelToken::new(),
            )
            .await
            .unwrap_err();
            assert!(matches!(err, ChdError::CdExtractNeedsCue(path) if path == output));
            assert!(!dir.path().join("x.iso").exists());
            assert!(!dir.path().join("x.cue").exists());
            assert_eq!(std::fs::read(&bin_path).unwrap(), existing_bin);
        }
    }

    #[tokio::test]
    async fn dvd_chd_extract_rejects_non_image_outputs() {
        let dir = tempfile::tempdir().unwrap();
        let iso_path = dir.path().join("game.iso");
        std::fs::write(&iso_path, mixed_iso(3)).unwrap();
        let chd_path = dir.path().join("game.chd");
        convert_iso_to_chd(
            &NoProgress,
            iso_path,
            chd_path.clone(),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();

        for extension in ["cue", "CuE", "ChD"] {
            let output = dir.path().join(format!("x.{extension}"));
            let err = extract_from_chd(
                &NoProgress,
                chd_path.clone(),
                output.clone(),
                None,
                CancelToken::new(),
            )
            .await
            .unwrap_err();
            assert!(matches!(err, ChdError::DvdExtractNeedsImage(path) if path == output));
            assert!(!output.exists());
        }

        let original = std::fs::read(&chd_path).unwrap();
        let err = extract_from_chd(
            &NoProgress,
            chd_path.clone(),
            chd_path.clone(),
            None,
            CancelToken::new(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ChdError::DvdExtractNeedsImage(path) if path == chd_path));
        assert_eq!(std::fs::read(&chd_path).unwrap(), original);
    }

    #[tokio::test]
    async fn cd_chd_extract_failure_and_cancel_preserve_bin() {
        let dir = tempfile::tempdir().unwrap();
        let (cue_path, _) = write_two_track_cue(dir.path());
        let chd_path = dir.path().join("game.chd");
        convert_to_chd(
            &NoProgress,
            cue_path,
            chd_path.clone(),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();

        let existing_bin = b"keep this bin unchanged";
        for failure in [false, true] {
            if failure {
                let handle = crate::disc::chd::reader::open_chd_sync(&chd_path).unwrap();
                let offset = handle.map[0].offset as usize;
                drop(handle);
                let mut bytes = std::fs::read(&chd_path).unwrap();
                bytes[offset] ^= 0xFF;
                std::fs::write(&chd_path, bytes).unwrap();
            }
            for preexisting in [false, true] {
                let output = dir.path().join(format!("{failure}-{preexisting}.cue"));
                let bin_paths = [1, 2].map(|track| {
                    dir.path()
                        .join(format!("{failure}-{preexisting} (Track {track}).bin"))
                });
                if preexisting {
                    for bin_path in &bin_paths {
                        std::fs::write(bin_path, existing_bin).unwrap();
                    }
                }
                let files_before = std::fs::read_dir(dir.path()).unwrap().count();
                let cancel = CancelToken::new();
                if !failure {
                    cancel.cancel();
                }
                let err =
                    extract_from_chd(&NoProgress, chd_path.clone(), output.clone(), None, cancel)
                        .await
                        .unwrap_err();
                if !failure {
                    assert!(matches!(err, ChdError::Cancelled(_)));
                }
                for bin_path in &bin_paths {
                    if preexisting {
                        assert_eq!(std::fs::read(bin_path).unwrap(), existing_bin);
                    } else {
                        assert!(!bin_path.exists());
                    }
                }
                assert!(!output.exists());
                assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), files_before);
            }
        }
    }

    #[tokio::test]
    async fn dvd_flag_on_cue_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let cue_path = dir.path().join("game.cue");
        std::fs::write(&cue_path, "FILE \"game.bin\" BINARY\n").unwrap();
        let result = convert_disc_to_chd(
            &NoProgress,
            cue_path,
            dir.path().join("game.chd"),
            Some(DiscMode::Dvd),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await;
        assert!(matches!(result, Err(ChdError::DvdModeNeedsIso)));
    }

    #[tokio::test]
    async fn unaligned_iso_is_rejected_in_cd_mode() {
        let dir = tempfile::tempdir().unwrap();
        let iso_path = dir.path().join("game.iso");
        std::fs::write(&iso_path, vec![0u8; 1000]).unwrap();
        let result = convert_iso_to_cd_chd(
            &NoProgress,
            iso_path,
            dir.path().join("game.chd"),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await;
        assert!(matches!(
            result,
            Err(ChdError::IsoNotSectorAligned { size: 1000 })
        ));
    }

    #[tokio::test]
    async fn dreamcast_head_sniff_hits_on_ip_bin_magic() {
        let dir = tempfile::tempdir().unwrap();
        let cue_path = dir.path().join("game.cue");
        std::fs::write(
            &cue_path,
            "FILE \"track01.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n",
        )
        .unwrap();

        let mut bin = vec![0u8; 0x1000];
        bin[0x10..0x10 + "SEGA SEGAKATANA".len()].copy_from_slice(b"SEGA SEGAKATANA");
        std::fs::write(dir.path().join("track01.bin"), &bin).unwrap();

        let cue_sheet = CueParser::new(&cue_path).parse().await.unwrap();
        assert!(matches!(cue_sheet.files[0].file_type, FileType::Binary));
        let bin_path = dir.path().join(&cue_sheet.files[0].filename);
        let head = dreamcast_head_bytes(&bin_path).await;
        assert!(dreamcast_boot_signature(&head));
    }

    #[tokio::test]
    async fn dreamcast_head_sniff_misses_on_plain_iso_track() {
        let dir = tempfile::tempdir().unwrap();
        let bin_path = dir.path().join("track01.bin");
        std::fs::write(&bin_path, vec![0u8; 0x1000]).unwrap();
        let head = dreamcast_head_bytes(&bin_path).await;
        assert!(!dreamcast_boot_signature(&head));
    }

    /// Non-2352 cue tracks would corrupt the uniform raw-sector
    /// ingest, so they must be refused instead of converted.
    #[tokio::test]
    async fn convert_to_chd_rejects_non_raw_cue_tracks() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.bin"), vec![0u8; 2048 * 4]).unwrap();
        let cue_path = dir.path().join("game.cue");
        std::fs::write(
            &cue_path,
            "FILE \"game.bin\" BINARY\n  TRACK 01 MODE1/2048\n    INDEX 01 00:00:00\n",
        )
        .unwrap();
        let err = convert_to_chd(
            &NoProgress,
            cue_path,
            dir.path().join("game.chd"),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ChdError::UnsupportedCueTrackWidth { .. }));
    }

    /// xorshift byte pattern so audio and data frames are neither
    /// zero nor repetitive.
    fn pattern_bytes(len: usize) -> Vec<u8> {
        let mut bin = vec![0u8; len];
        let mut state = 0x0123_4567_89AB_CDEFu64;
        for b in bin.iter_mut() {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            *b = state as u8;
        }
        bin
    }

    /// 10-frame MODE1/2352 data track + 7-frame AUDIO track; neither
    /// count is a 4-frame multiple, so both need interior padding.
    fn write_two_track_cue(dir: &std::path::Path) -> (PathBuf, Vec<u8>) {
        let bin = pattern_bytes(17 * 2352);
        let bin_path = dir.join("game.bin");
        std::fs::write(&bin_path, &bin).unwrap();
        let cue_path = dir.join("game.cue");
        std::fs::write(
            &cue_path,
            "FILE \"game.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    INDEX 01 00:00:10\n",
        )
        .unwrap();
        (cue_path, bin)
    }

    /// Redump-style one-bin-per-track set as dumped for Neo Geo CD,
    /// Sega CD and PC Engine: a 10-frame data track, then 7- and
    /// 5-frame audio tracks whose 3- and 2-frame pregaps are stored
    /// in their own bins (`INDEX 00` ahead of `INDEX 01`). `FLAGS`
    /// lines are present because real dumps carry them. Returns the
    /// cue path and the bins concatenated in FILE order.
    fn write_multi_bin_cue(dir: &std::path::Path) -> (PathBuf, Vec<u8>) {
        let bin = pattern_bytes(22 * 2352);
        std::fs::write(dir.join("game (Track 1).bin"), &bin[..10 * 2352]).unwrap();
        std::fs::write(dir.join("game (Track 2).bin"), &bin[10 * 2352..17 * 2352]).unwrap();
        std::fs::write(dir.join("game (Track 3).bin"), &bin[17 * 2352..]).unwrap();
        let cue_path = dir.join("game.cue");
        std::fs::write(
            &cue_path,
            "FILE \"game (Track 1).bin\" BINARY\r\n  TRACK 01 MODE1/2352\r\n    FLAGS DCP\r\n    INDEX 01 00:00:00\r\n\
             FILE \"game (Track 2).bin\" BINARY\r\n  TRACK 02 AUDIO\r\n    FLAGS DCP\r\n    INDEX 00 00:00:00\r\n    INDEX 01 00:00:03\r\n\
             FILE \"game (Track 3).bin\" BINARY\r\n  TRACK 03 AUDIO\r\n    INDEX 00 00:00:00\r\n    INDEX 01 00:00:02\r\n",
        )
        .unwrap();
        (cue_path, bin)
    }

    /// Single-bin PS1-style cue whose audio track carries its 2-frame
    /// pregap in the bin: the reference writer ends the data track at the audio
    /// track's `INDEX 00`, not its `INDEX 01`.
    fn write_single_bin_index00_cue(dir: &std::path::Path) -> (PathBuf, Vec<u8>) {
        let bin = pattern_bytes(17 * 2352);
        let bin_path = dir.join("game.bin");
        std::fs::write(&bin_path, &bin).unwrap();
        let cue_path = dir.join("game.cue");
        std::fs::write(
            &cue_path,
            "FILE \"game.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    INDEX 00 00:00:10\n    INDEX 01 00:00:12\n",
        )
        .unwrap();
        (cue_path, bin)
    }

    async fn restored_bins(cue: &std::path::Path) -> Vec<(String, Vec<u8>)> {
        let sheet = crate::disc::cue::CueParser::new(cue).parse().await.unwrap();
        let dir = cue.parent().unwrap();
        sheet
            .files
            .into_iter()
            .map(|file| {
                let bytes = std::fs::read(dir.join(&file.filename)).unwrap();
                (file.filename, bytes)
            })
            .collect()
    }

    /// Compresses `cue_path`, checks the CHT2 text and logical size,
    /// verifies, and extracts; returns the restored cue text after
    /// asserting the restored bins concatenated equal `bin`.
    async fn cue_round_trip(
        dir: &std::path::Path,
        cue_path: PathBuf,
        bin: &[u8],
        expected_meta: &[&str],
        padded_frames: u64,
    ) -> String {
        let chd_path = dir.join("game.chd");
        convert_to_chd(
            &NoProgress,
            cue_path,
            chd_path.clone(),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();

        let meta = cd_track_metadata(&chd_path);
        for expected in expected_meta {
            assert!(meta.contains(expected), "missing {expected} in {meta}");
        }
        {
            let handle = crate::disc::chd::reader::open_chd_sync(&chd_path).unwrap();
            assert_eq!(handle.header.logical_bytes, padded_frames * 2448);
        }

        verify_chd(
            &NoProgress,
            chd_path.clone(),
            None,
            false,
            CancelToken::new(),
        )
        .await
        .unwrap();

        let out_cue = dir.join("restored.cue");
        extract_from_chd(
            &NoProgress,
            chd_path,
            out_cue.clone(),
            None,
            CancelToken::new(),
        )
        .await
        .unwrap();
        let restored: Vec<u8> = restored_bins(&out_cue)
            .await
            .into_iter()
            .flat_map(|(_, bytes)| bytes)
            .collect();
        assert_eq!(restored, bin);
        std::fs::read_to_string(out_cue).unwrap()
    }

    /// Every bin of a multi-file cue is ingested in FILE order, each
    /// stored pregap lands in its track's `FRAMES:` with a `V`-flagged
    /// `PGTYPE:`, and extraction restores each source bin plus a cue
    /// that puts the pregaps back as `INDEX 00`.
    #[tokio::test]
    async fn multi_bin_cue_round_trips_every_track() {
        let dir = tempfile::tempdir().unwrap();
        let (cue_path, bin) = write_multi_bin_cue(dir.path());
        let cue = cue_round_trip(
            dir.path(),
            cue_path,
            &bin,
            &[
                "TRACK:1 TYPE:MODE1_RAW SUBTYPE:NONE FRAMES:10 PREGAP:0 PGTYPE:MODE1",
                "TRACK:2 TYPE:AUDIO SUBTYPE:NONE FRAMES:7 PREGAP:3 PGTYPE:VAUDIO",
                "TRACK:3 TYPE:AUDIO SUBTYPE:NONE FRAMES:5 PREGAP:2 PGTYPE:VAUDIO",
            ],
            12 + 8 + 8,
        )
        .await;
        let restored = restored_bins(&dir.path().join("restored.cue")).await;
        assert_eq!(
            restored
                .iter()
                .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
                .collect::<Vec<_>>(),
            [
                ("restored (Track 1).bin", &bin[..10 * 2352]),
                ("restored (Track 2).bin", &bin[10 * 2352..17 * 2352]),
                ("restored (Track 3).bin", &bin[17 * 2352..]),
            ]
        );
        assert!(
            cue.contains("FILE \"restored (Track 2).bin\" BINARY\r\n  TRACK 02 AUDIO\r\n    INDEX 00 00:00:00\r\n    INDEX 01 00:00:03\r\n"),
            "cue: {cue}"
        );
        assert!(
            cue.contains("FILE \"restored (Track 3).bin\" BINARY\r\n  TRACK 03 AUDIO\r\n    INDEX 00 00:00:00\r\n    INDEX 01 00:00:02\r\n"),
            "cue: {cue}"
        );
        assert!(!cue.contains("PREGAP"), "cue: {cue}");
    }

    /// A single bin whose audio track has an in-file pregap splits at
    /// the audio track's `INDEX 00`, so the data track is 10 frames and
    /// the audio track keeps its 2 pregap frames.
    #[tokio::test]
    async fn single_bin_index00_splits_at_pregap_start() {
        let dir = tempfile::tempdir().unwrap();
        let (cue_path, bin) = write_single_bin_index00_cue(dir.path());
        let cue = cue_round_trip(
            dir.path(),
            cue_path,
            &bin,
            &[
                "TRACK:1 TYPE:MODE2_RAW SUBTYPE:NONE FRAMES:10 PREGAP:0 PGTYPE:MODE1",
                "TRACK:2 TYPE:AUDIO SUBTYPE:NONE FRAMES:7 PREGAP:2 PGTYPE:VAUDIO",
            ],
            12 + 8,
        )
        .await;
        let restored = restored_bins(&dir.path().join("restored.cue")).await;
        assert_eq!(restored.len(), 2);
        assert_eq!(restored[0].1, bin[..10 * 2352]);
        assert_eq!(restored[1].1, bin[10 * 2352..]);
        assert!(
            cue.contains("  TRACK 02 AUDIO\r\n    INDEX 00 00:00:00\r\n    INDEX 01 00:00:02\r\n"),
            "cue: {cue}"
        );
    }

    #[tokio::test]
    async fn convert_to_chd_rejects_non_binary_cue_files() {
        let dir = tempfile::tempdir().unwrap();
        let cue_path = dir.path().join("game.cue");
        std::fs::write(
            &cue_path,
            "FILE \"game.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\nFILE \"track02.wav\" WAVE\n  TRACK 02 AUDIO\n    INDEX 01 00:00:00\n",
        )
        .unwrap();
        let err = convert_to_chd(
            &NoProgress,
            cue_path,
            dir.path().join("game.chd"),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, ChdError::UnsupportedCueFileType { ref filename } if filename == "track02.wav"),
            "{err:?}"
        );
    }

    /// Multi-track cue/bin with track frame counts that are not 4-frame
    /// multiples: the writer must pad each track to a 4-frame boundary
    /// like the reference CD writer (10 -> 12, 7 -> 8 frames), and
    /// extraction must drop the interior padding to restore the original
    /// bin byte-for-byte.
    #[tokio::test]
    async fn multi_track_cue_round_trips_with_padding() {
        let dir = tempfile::tempdir().unwrap();
        let (cue_path, bin) = write_two_track_cue(dir.path());

        let chd_path = dir.path().join("game.chd");
        convert_to_chd(
            &NoProgress,
            cue_path,
            chd_path.clone(),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();

        let meta = cd_track_metadata(&chd_path);
        assert!(meta.contains("FRAMES:10"), "metadata: {meta}");
        assert!(meta.contains("FRAMES:7"), "metadata: {meta}");
        {
            let handle = crate::disc::chd::reader::open_chd_sync(&chd_path).unwrap();
            assert_eq!(handle.header.logical_bytes, 20 * 2448);
        }

        verify_chd(
            &NoProgress,
            chd_path.clone(),
            None,
            false,
            CancelToken::new(),
        )
        .await
        .unwrap();

        let out_cue = dir.path().join("restored.cue");
        extract_from_chd(
            &NoProgress,
            chd_path,
            out_cue.clone(),
            None,
            CancelToken::new(),
        )
        .await
        .unwrap();
        let restored: Vec<u8> = restored_bins(&out_cue)
            .await
            .into_iter()
            .flat_map(|(_, bytes)| bytes)
            .collect();
        assert_eq!(restored, bin);
    }

    /// Cross-checks the CD-iso path against the reference tool; set
    /// ROMCONVERTO_CHDMAN to the binary path to enable. The sector
    /// count is deliberately not a 4-frame multiple so the track
    /// padding rule is exercised, and both SHA1s reported by the reference
    /// tool must match between the two files, proving the frame layout,
    /// padding, and CHT2 metadata are byte-identical.
    #[tokio::test]
    async fn chdman_cd_iso_parity() {
        let Some(chdman) = std::env::var_os("ROMCONVERTO_CHDMAN") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let iso = mixed_iso(13);
        let iso_path = dir.path().join("game.iso");
        std::fs::write(&iso_path, &iso).unwrap();

        let their_chd = dir.path().join("their.chd");
        let status = std::process::Command::new(&chdman)
            .args(["createcd", "-i"])
            .arg(&iso_path)
            .arg("-o")
            .arg(&their_chd)
            .status()
            .expect("run chdman createcd");
        assert!(status.success(), "chdman createcd failed");

        verify_chd(
            &NoProgress,
            their_chd.clone(),
            None,
            false,
            CancelToken::new(),
        )
        .await
        .unwrap();
        let restored_cue = dir.path().join("restored.cue");
        extract_from_chd(
            &NoProgress,
            their_chd.clone(),
            restored_cue.clone(),
            None,
            CancelToken::new(),
        )
        .await
        .unwrap();
        assert!(
            std::fs::read_to_string(&restored_cue)
                .unwrap()
                .contains("MODE1/2048")
        );
        assert_eq!(
            std::fs::read(restored_cue.with_extension("bin")).unwrap(),
            iso
        );

        let our_chd = dir.path().join("our.chd");
        convert_iso_to_cd_chd(
            &NoProgress,
            iso_path,
            our_chd.clone(),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();
        let status = std::process::Command::new(&chdman)
            .args(["verify", "-i"])
            .arg(&our_chd)
            .status()
            .expect("run chdman verify");
        assert!(status.success(), "chdman rejected our CD CHD");

        let info_sha1s = |path: &std::path::Path| -> Vec<String> {
            let out = std::process::Command::new(&chdman)
                .args(["info", "-i"])
                .arg(path)
                .output()
                .expect("run chdman info");
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter(|l| l.contains("SHA1"))
                .map(str::to_string)
                .collect()
        };
        assert_eq!(
            info_sha1s(&their_chd),
            info_sha1s(&our_chd),
            "SHA1s must match chdman's output byte-for-byte"
        );
    }

    /// Runs the reference CD writer on `cue_path` and our own converter, then
    /// requires the reference tool to verify our CHD, both SHA1s from its info
    /// output to match, and extracting its CHD to restore `bin`.
    async fn assert_chdman_cue_parity(
        chdman: &std::ffi::OsStr,
        dir: &std::path::Path,
        cue_path: PathBuf,
        bin: &[u8],
    ) {
        let their_chd = dir.join("their.chd");
        let status = std::process::Command::new(chdman)
            .args(["createcd", "-i"])
            .arg(&cue_path)
            .arg("-o")
            .arg(&their_chd)
            .status()
            .expect("run chdman createcd");
        assert!(status.success(), "chdman createcd failed");

        let restored_cue = dir.join("restored.cue");
        extract_from_chd(
            &NoProgress,
            their_chd.clone(),
            restored_cue.clone(),
            None,
            CancelToken::new(),
        )
        .await
        .unwrap();
        let restored: Vec<u8> = restored_bins(&restored_cue)
            .await
            .into_iter()
            .flat_map(|(_, bytes)| bytes)
            .collect();
        assert_eq!(restored, bin);

        let our_chd = dir.join("our.chd");
        convert_to_chd(
            &NoProgress,
            cue_path,
            our_chd.clone(),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();
        let status = std::process::Command::new(chdman)
            .args(["verify", "-i"])
            .arg(&our_chd)
            .status()
            .expect("run chdman verify");
        assert!(status.success(), "chdman rejected our CD CHD");

        let info_sha1s = |path: &std::path::Path| -> Vec<String> {
            let out = std::process::Command::new(chdman)
                .args(["info", "-i"])
                .arg(path)
                .output()
                .expect("run chdman info");
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter(|l| l.contains("SHA1"))
                .map(str::to_string)
                .collect()
        };
        assert_eq!(
            info_sha1s(&their_chd),
            info_sha1s(&our_chd),
            "SHA1s must match chdman's output byte-for-byte"
        );
    }

    /// Cue/bin twin of [`chdman_cd_iso_parity`]: a multi-track cue
    /// whose track frame counts are not 4-frame multiples, so the
    /// interior track padding and the audio byte swap are both
    /// exercised.
    #[tokio::test]
    async fn chdman_cd_cue_parity() {
        let Some(chdman) = std::env::var_os("ROMCONVERTO_CHDMAN") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let (cue_path, bin) = write_two_track_cue(dir.path());
        assert_chdman_cue_parity(&chdman, dir.path(), cue_path, &bin).await;
    }

    /// One-bin-per-track cue with stored pregaps: the per-file track
    /// lengths, the `V`-flagged pregap metadata and the file concatenation
    /// must all match the reference CD writer.
    #[tokio::test]
    async fn chdman_multi_bin_cue_parity() {
        let Some(chdman) = std::env::var_os("ROMCONVERTO_CHDMAN") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let (cue_path, bin) = write_multi_bin_cue(dir.path());
        assert_chdman_cue_parity(&chdman, dir.path(), cue_path, &bin).await;
    }

    /// Single bin with an in-file audio pregap: the data track must end
    /// at the audio track's `INDEX 00` as the reference writer does.
    #[tokio::test]
    async fn chdman_single_bin_index00_parity() {
        let Some(chdman) = std::env::var_os("ROMCONVERTO_CHDMAN") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let (cue_path, bin) = write_single_bin_index00_cue(dir.path());
        assert_chdman_cue_parity(&chdman, dir.path(), cue_path, &bin).await;
    }

    /// Five-track GD-ROM set: a 2352-byte data track with a 150-frame
    /// gap after it, an audio track padded up to LBA 45000, a data track
    /// opening the high-density area with a 250-frame gap after it, an
    /// audio track, and a 2048-byte data track. Track counts avoid
    /// 4-frame multiples where that exercises the boundary padding.
    /// Returns the sheet path and each track file's whole-sector bytes
    /// in order.
    fn write_gdi_set(dir: &std::path::Path) -> (PathBuf, Vec<Vec<u8>>) {
        let lines = [
            ("track01.bin", 300 * 2352, "1 0 4 2352 track01.bin 0"),
            ("track02.raw", 200 * 2352, "2 450 0 2352 track02.raw 0"),
            ("track03.bin", 100 * 2352, "3 45000 4 2352 track03.bin 0"),
            ("track04.raw", 50 * 2352, "4 45350 0 2352 track04.raw 0"),
            ("track05.bin", 20 * 2048, "5 45400 4 2048 track05.bin 0"),
        ];
        let mut sheet = format!("{}\n", lines.len());
        let mut tracks = Vec::new();
        for (i, (name, len, line)) in lines.iter().enumerate() {
            let mut bytes = pattern_bytes(*len);
            bytes[0] = i as u8;
            std::fs::write(dir.join(name), &bytes).unwrap();
            tracks.push(bytes);
            sheet.push_str(line);
            sheet.push('\n');
        }
        let gdi_path = dir.join("game.gdi");
        std::fs::write(&gdi_path, sheet).unwrap();
        (gdi_path, tracks)
    }

    /// GDI to CHD to cue/bin: `CHGD` metadata carries the inter-track
    /// gaps as pad, the physical stream is padded on the frame count
    /// including the pad, and the extracted tracks equal the source
    /// files whole sector for whole sector.
    #[tokio::test]
    async fn gdi_round_trip() {
        use crate::util::hash::{HashAlgo, MultiHasher};

        let dir = tempfile::tempdir().unwrap();
        let (gdi_path, tracks) = write_gdi_set(dir.path());
        let chd_path = dir.path().join("game.chd");
        convert_gdi_to_chd(
            &NoProgress,
            gdi_path,
            chd_path.clone(),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();

        let meta = cd_track_metadata(&chd_path);
        for expected in [
            "TRACK:1 TYPE:MODE1_RAW SUBTYPE:NONE FRAMES:450 PAD:150 PREGAP:0 PGTYPE:MODE1 PGSUB:NONE POSTGAP:0",
            "TRACK:2 TYPE:AUDIO SUBTYPE:NONE FRAMES:44550 PAD:44350 PREGAP:0 PGTYPE:MODE1 PGSUB:NONE POSTGAP:0",
            "TRACK:3 TYPE:MODE1_RAW SUBTYPE:NONE FRAMES:350 PAD:250 PREGAP:0 PGTYPE:MODE1 PGSUB:NONE POSTGAP:0",
            "TRACK:4 TYPE:AUDIO SUBTYPE:NONE FRAMES:50 PAD:0 PREGAP:0 PGTYPE:MODE1 PGSUB:NONE POSTGAP:0",
            "TRACK:5 TYPE:MODE1 SUBTYPE:NONE FRAMES:20 PAD:0 PREGAP:0 PGTYPE:MODE1 PGSUB:NONE POSTGAP:0",
        ] {
            assert!(meta.contains(expected), "missing {expected} in {meta}");
        }
        {
            let handle = crate::disc::chd::reader::open_chd_sync(&chd_path).unwrap();
            assert!(
                handle
                    .metadata
                    .iter()
                    .all(|m| m.tag != crate::disc::chd::models::CHD_METADATA_TAG_CD)
            );
            assert_eq!(
                handle.header.logical_bytes,
                (452 + 44552 + 352 + 52 + 20) * 2448
            );
        }

        verify_chd(
            &NoProgress,
            chd_path.clone(),
            None,
            false,
            CancelToken::new(),
        )
        .await
        .unwrap();

        let out_cue = dir.path().join("restored.cue");
        extract_from_chd(
            &NoProgress,
            chd_path.clone(),
            out_cue.clone(),
            None,
            CancelToken::new(),
        )
        .await
        .unwrap();
        let restored: Vec<Vec<u8>> = restored_bins(&out_cue)
            .await
            .into_iter()
            .map(|(_, bytes)| bytes)
            .collect();
        assert_eq!(restored, tracks);
        // Each bin carries exactly the source's whole sectors: its
        // length is the written CHGD FRAMES minus PAD, times the
        // track's data size. The metadata entries are joined by
        // spaces, so the per-track fields are split on `TRACK:`.
        let expected_sizes: Vec<usize> = meta
            .split("TRACK:")
            .filter(|track| !track.is_empty())
            .map(|track| {
                let field = |key: &str| {
                    track
                        .split_whitespace()
                        .find(|f| f.starts_with(key))
                        .unwrap_or_else(|| panic!("missing {key} in TRACK:{track}"))[key.len()..]
                        .parse::<u32>()
                        .unwrap()
                };
                // Plain MODE1 tracks carry 2048-byte sectors; raw and
                // audio tracks are 2352. The leading space keeps the
                // PGTYPE field from matching.
                let datasize = if track.contains(" TYPE:MODE1 ") {
                    2048
                } else {
                    2352
                };
                (field("FRAMES:") - field("PAD:")) as usize * datasize
            })
            .collect();
        for (bytes, size) in restored.iter().zip(&expected_sizes) {
            assert_eq!(bytes.len(), *size);
        }

        // Hashing the CHD yields one digest per source track, and the
        // whole-image digest covers every extracted bin in order.
        let algos = [HashAlgo::Crc32, HashAlgo::Sha1, HashAlgo::Sha256];
        let (track_digests, whole) = tokio::task::spawn_blocking({
            let chd_path = chd_path.clone();
            let bytes_done = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            move || {
                crate::disc::chd::digest::digest_chd_tracks(
                    &chd_path,
                    &algos,
                    &bytes_done,
                    &CancelToken::new(),
                )
            }
        })
        .await
        .unwrap()
        .unwrap();
        for (i, bytes) in tracks.iter().enumerate() {
            let mut hasher = MultiHasher::new(&algos);
            hasher.update(bytes);
            let digest = hasher.finalize(bytes.len() as u64);
            let track = track_digests
                .iter()
                .find(|t| t.track_number as usize == i + 1)
                .unwrap_or_else(|| panic!("no digest for track {}", i + 1));
            assert_eq!(track.digests, digest, "track {}", i + 1);
        }
        let mut whole_hasher = MultiHasher::new(&algos);
        let mut whole_size = 0u64;
        for bytes in &restored {
            whole_hasher.update(bytes);
            whole_size += bytes.len() as u64;
        }
        assert_eq!(whole, whole_hasher.finalize(whole_size));
    }

    #[tokio::test]
    async fn gdi_rejects_dvd_mode_and_missing_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let (gdi_path, _) = write_gdi_set(dir.path());
        let err = convert_disc_to_chd(
            &NoProgress,
            gdi_path.clone(),
            dir.path().join("dvd.chd"),
            Some(DiscMode::Dvd),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ChdError::DvdModeNeedsIso), "{err}");

        std::fs::remove_file(dir.path().join("track04.raw")).unwrap();
        let err = convert_gdi_to_chd(
            &NoProgress,
            gdi_path,
            dir.path().join("missing.chd"),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(&err, ChdError::GdiTrackFile { track: 4, .. }),
            "{err}"
        );
        assert!(err.to_string().contains("track04.raw"), "{err}");
        assert!(!dir.path().join("missing.chd").exists());

        std::fs::write(dir.path().join("game.gdi"), "not a sheet\n").unwrap();
        let err = convert_gdi_to_chd(
            &NoProgress,
            dir.path().join("game.gdi"),
            dir.path().join("malformed.chd"),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ChdError::InvalidGdi(_)), "{err}");
        // The internal module prefix never reaches the message.
        assert!(!err.to_string().contains("katana:"), "{err}");
    }

    /// The GD-ROM writer must produce the reference writer's raw and
    /// overall SHA-1 for a `.gdi` set, which covers the `CHGD` text,
    /// the pad derivation, the 2048-byte track widening and
    /// the audio swap.
    #[tokio::test]
    async fn chdman_gdi_parity() {
        let Some(chdman) = std::env::var_os("ROMCONVERTO_CHDMAN") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let (gdi_path, _) = write_gdi_set(dir.path());

        let their_chd = dir.path().join("their.chd");
        let status = std::process::Command::new(&chdman)
            .args(["createcd", "-i"])
            .arg(&gdi_path)
            .arg("-o")
            .arg(&their_chd)
            .status()
            .expect("run chdman createcd");
        assert!(status.success(), "chdman createcd failed");

        let our_chd = dir.path().join("our.chd");
        convert_gdi_to_chd(
            &NoProgress,
            gdi_path,
            our_chd.clone(),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();
        let status = std::process::Command::new(&chdman)
            .args(["verify", "-i"])
            .arg(&our_chd)
            .status()
            .expect("run chdman verify");
        assert!(status.success(), "chdman rejected our GD-ROM CHD");

        let info_sha1s = |path: &std::path::Path| -> Vec<String> {
            let out = std::process::Command::new(&chdman)
                .args(["info", "-v", "-i"])
                .arg(path)
                .output()
                .expect("run chdman info");
            assert!(out.status.success(), "chdman info failed");
            let lines: Vec<String> = String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter(|l| l.contains("SHA1") || l.contains("TRACK:"))
                .map(str::to_string)
                .collect();
            // Two SHA-1 lines plus one per track.
            assert_eq!(lines.len(), 7, "{lines:?}");
            lines
        };
        assert_eq!(info_sha1s(&their_chd), info_sha1s(&our_chd));
    }

    /// Redump Dreamcast cue with both GD-ROM areas.
    fn write_gd_cue_five(dir: &std::path::Path) -> (PathBuf, Vec<u8>) {
        write_gd_cue(
            dir,
            r#"REM SINGLE-DENSITY AREA
FILE "track01.bin" BINARY
  TRACK 01 MODE1/2352
    INDEX 01 00:00:00
FILE "track02.bin" BINARY
  TRACK 02 AUDIO
    INDEX 00 00:00:00
    INDEX 01 00:02:00
REM HIGH-DENSITY AREA
FILE "track03.bin" BINARY
  TRACK 03 MODE1/2352
    INDEX 01 00:00:00
FILE "track04.bin" BINARY
  TRACK 04 AUDIO
    INDEX 00 00:00:00
    INDEX 01 00:02:00
FILE "track05.bin" BINARY
  TRACK 05 MODE1/2352
    INDEX 00 00:00:00
    INDEX 01 00:03:00
"#,
            &[
                ("track01.bin", 300),
                ("track02.bin", 200),
                ("track03.bin", 100),
                ("track04.bin", 200),
                ("track05.bin", 260),
            ],
        )
    }

    /// Three-track GD-ROM cue: a single-density data track, an audio track
    /// with a 150-frame pregap, and a high-density data track.
    fn write_gd_cue_three(dir: &std::path::Path) -> (PathBuf, Vec<u8>) {
        write_gd_cue(
            dir,
            r#"REM SINGLE-DENSITY AREA
FILE "track01.bin" BINARY
  TRACK 01 MODE1/2352
    INDEX 01 00:00:00
FILE "track02.bin" BINARY
  TRACK 02 AUDIO
    INDEX 00 00:00:00
    INDEX 01 00:02:00
REM HIGH-DENSITY AREA
FILE "track03.bin" BINARY
  TRACK 03 MODE1/2352
    INDEX 01 00:00:00
"#,
            &[
                ("track01.bin", 20),
                ("track02.bin", 300),
                ("track03.bin", 40),
            ],
        )
    }

    /// Writes `sheet` as `game.cue` next to one bin per `(name, frames)`
    /// entry. Byte 0 of each bin is its index so the tracks differ.
    /// Returns the cue path and the bins concatenated in FILE order.
    fn write_gd_cue(
        dir: &std::path::Path,
        sheet: &str,
        tracks: &[(&str, usize)],
    ) -> (PathBuf, Vec<u8>) {
        let mut concatenated = Vec::new();
        for (i, &(name, frames)) in tracks.iter().enumerate() {
            let mut bin = pattern_bytes(frames * 2352);
            bin[0] = i as u8;
            std::fs::write(dir.join(name), &bin).unwrap();
            concatenated.extend_from_slice(&bin);
        }
        let cue_path = dir.join("game.cue");
        std::fs::write(&cue_path, sheet).unwrap();
        (cue_path, concatenated)
    }

    /// Five-track GD-ROM cue: CHGD entries lay out the high-density area at
    /// LBA 45000, there is no CHT2 entry, and extraction restores the bins.
    #[tokio::test]
    async fn gd_cue_five_track_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let (cue_path, bin) = write_gd_cue_five(dir.path());
        let chd_path = dir.path().join("game.chd");
        convert_to_chd(
            &NoProgress,
            cue_path,
            chd_path.clone(),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();

        let meta = cd_track_metadata(&chd_path);
        for expected in [
            "TRACK:1 TYPE:MODE1_RAW SUBTYPE:NONE FRAMES:450 PAD:0 PREGAP:0 PGTYPE:MODE1 PGSUB:NONE POSTGAP:0",
            "TRACK:2 TYPE:AUDIO SUBTYPE:NONE FRAMES:44550 PAD:44500 PREGAP:0 PGTYPE:MODE1 PGSUB:NONE POSTGAP:0",
            "TRACK:3 TYPE:MODE1_RAW SUBTYPE:NONE FRAMES:250 PAD:0 PREGAP:0 PGTYPE:MODE1 PGSUB:NONE POSTGAP:0",
            "TRACK:4 TYPE:AUDIO SUBTYPE:NONE FRAMES:275 PAD:0 PREGAP:0 PGTYPE:MODE1 PGSUB:NONE POSTGAP:0",
            "TRACK:5 TYPE:MODE1_RAW SUBTYPE:NONE FRAMES:35 PAD:0 PREGAP:0 PGTYPE:MODE1 PGSUB:NONE POSTGAP:0",
        ] {
            assert!(meta.contains(expected), "missing {expected} in {meta}");
        }
        assert_eq!(meta.matches("TRACK:").count(), 5, "metadata: {meta}");
        {
            let handle = crate::disc::chd::reader::open_chd_sync(&chd_path).unwrap();
            assert!(
                handle
                    .metadata
                    .iter()
                    .all(|m| m.tag != crate::disc::chd::models::CHD_METADATA_TAG_CD)
            );
            // The reference `createcd` 0.289 hashes for this fixture, so CI
            // checks the frame order and audio swap without the binary.
            assert_eq!(
                hex::encode(handle.header.raw_sha1),
                "a7ff77937346b96873f39a2394e191d52d17dfcf"
            );
            assert_eq!(
                hex::encode(handle.header.sha1),
                "66a28c8eb593fc08a4ba4a8376ad83027d9efe0f"
            );
        }

        verify_chd(
            &NoProgress,
            chd_path.clone(),
            None,
            false,
            CancelToken::new(),
        )
        .await
        .unwrap();

        let out_cue = dir.path().join("restored.cue");
        extract_from_chd(
            &NoProgress,
            chd_path,
            out_cue.clone(),
            None,
            CancelToken::new(),
        )
        .await
        .unwrap();
        // Each track holds its own frames after its pregap, then the next
        // bin's pregap frames: frame bounds within the concatenated bins.
        let bounds = [0, 450, 500, 750, 1025, 1060];
        let restored = restored_bins(&out_cue).await;
        assert_eq!(restored.len(), 5);
        for (i, (_, bytes)) in restored.iter().enumerate() {
            assert!(
                bytes[..] == bin[bounds[i] * 2352..bounds[i + 1] * 2352],
                "track {} bytes differ",
                i + 1
            );
        }
    }

    /// Converts the three-track GD-ROM cue at `cue_path`, then checks its
    /// CHGD lines, the reference hashes, and that extraction restores the
    /// track bins cut from the concatenated source `bin`.
    async fn assert_gd_cue_three_layout(dir: &std::path::Path, cue_path: PathBuf, bin: &[u8]) {
        let chd_path = dir.join("game.chd");
        convert_to_chd(
            &NoProgress,
            cue_path,
            chd_path.clone(),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();

        let meta = cd_track_metadata(&chd_path);
        for expected in [
            "TRACK:1 TYPE:MODE1_RAW SUBTYPE:NONE FRAMES:170 PAD:0 PREGAP:0 PGTYPE:MODE1 PGSUB:NONE POSTGAP:0",
            "TRACK:2 TYPE:AUDIO SUBTYPE:NONE FRAMES:44830 PAD:44680 PREGAP:0 PGTYPE:MODE1 PGSUB:NONE POSTGAP:0",
            "TRACK:3 TYPE:MODE1_RAW SUBTYPE:NONE FRAMES:40 PAD:0 PREGAP:0 PGTYPE:MODE1 PGSUB:NONE POSTGAP:0",
        ] {
            assert!(meta.contains(expected), "missing {expected} in {meta}");
        }
        {
            let handle = crate::disc::chd::reader::open_chd_sync(&chd_path).unwrap();
            // The reference `createcd` 0.289 hashes for this fixture, so CI
            // checks the frame order and audio swap without the binary.
            assert_eq!(
                hex::encode(handle.header.raw_sha1),
                "be4a777be6e57c3cf28410e6d63dcef45ed3b6dc"
            );
            assert_eq!(
                hex::encode(handle.header.sha1),
                "03c5f4e76f4e0161f1813fc7e0f879d4f7ce92f0"
            );
        }

        let out_cue = dir.join("restored.cue");
        extract_from_chd(
            &NoProgress,
            chd_path,
            out_cue.clone(),
            None,
            CancelToken::new(),
        )
        .await
        .unwrap();
        // Track 1 is its 20 frames plus track 2's 150-frame pregap, track 2
        // is its 150 data frames, and track 3 is its 40 frames.
        let bounds = [0, 170, 320, 360];
        let restored = restored_bins(&out_cue).await;
        assert_eq!(restored.len(), 3);
        for (i, (_, bytes)) in restored.iter().enumerate() {
            assert!(
                bytes[..] == bin[bounds[i] * 2352..bounds[i + 1] * 2352],
                "track {} bytes differ",
                i + 1
            );
        }
    }

    /// The 150-frame pregap of track 2 moves to the end of track 1, and
    /// track 2 is padded so the high-density area starts at LBA 45000.
    #[tokio::test]
    async fn gd_cue_three_track_layout() {
        let dir = tempfile::tempdir().unwrap();
        let (cue_path, bin) = write_gd_cue_three(dir.path());
        assert_gd_cue_three_layout(dir.path(), cue_path, &bin).await;
    }

    /// The three-track bins back to back in one `game.bin`, split by INDEX
    /// positions instead of FILE lines, lay out like the split bins.
    #[tokio::test]
    async fn gd_cue_shared_bin_matches_split_bins() {
        let dir = tempfile::tempdir().unwrap();
        let (cue_path, bin) = write_gd_cue_three(dir.path());
        std::fs::write(dir.path().join("game.bin"), &bin).unwrap();
        std::fs::write(
            &cue_path,
            r#"REM SINGLE-DENSITY AREA
FILE "game.bin" BINARY
  TRACK 01 MODE1/2352
    INDEX 01 00:00:00
  TRACK 02 AUDIO
    INDEX 00 00:00:20
    INDEX 01 00:02:20
REM HIGH-DENSITY AREA
  TRACK 03 MODE1/2352
    INDEX 01 00:04:20
"#,
        )
        .unwrap();
        assert_gd_cue_three_layout(dir.path(), cue_path, &bin).await;
    }

    /// Each sheet the GD-ROM writer cannot lay out must fail with an error
    /// `expected` matches, and must not leave a CHD behind.
    async fn assert_gd_cue_rejected(
        cue_path: PathBuf,
        case: &str,
        expected: impl Fn(&ChdError) -> bool,
    ) {
        let chd_path = cue_path.with_extension("chd");
        let result = convert_to_chd(
            &NoProgress,
            cue_path,
            chd_path.clone(),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await;
        assert!(
            matches!(&result, Err(err) if expected(err)),
            "{case}: got {result:?}"
        );
        assert!(!chd_path.exists(), "{case}: wrote {}", chd_path.display());
    }

    #[tokio::test]
    async fn gd_cue_rejects_unsupported_sheets() {
        let dir = tempfile::tempdir().unwrap();
        let (cue_path, _) = write_gd_cue(
            dir.path(),
            r#"REM SINGLE-DENSITY AREA
FILE "track01.bin" BINARY
  TRACK 01 MODE1/2352
    INDEX 01 00:00:00
FILE "track02.bin" BINARY
  TRACK 02 AUDIO
    INDEX 00 00:00:00
    INDEX 01 00:02:00
REM HIGH-DENSITY AREA
FILE "track03.bin" BINARY
  TRACK 03 MODE1/2352
    INDEX 00 00:00:00
    INDEX 01 00:02:00
"#,
            &[
                ("track01.bin", 20),
                ("track02.bin", 300),
                ("track03.bin", 200),
            ],
        );
        assert_gd_cue_rejected(cue_path, "pregap on first high-density track", |err| {
            matches!(err, ChdError::UnsupportedGdCue(_))
        })
        .await;

        let dir = tempfile::tempdir().unwrap();
        let (cue_path, _) = write_gd_cue(
            dir.path(),
            r#"REM SINGLE-DENSITY AREA
FILE "track01.bin" BINARY
  TRACK 01 MODE1/2352
    INDEX 00 00:00:00
    INDEX 01 00:02:00
FILE "track02.bin" BINARY
  TRACK 02 AUDIO
    INDEX 00 00:00:00
    INDEX 01 00:02:00
REM HIGH-DENSITY AREA
FILE "track03.bin" BINARY
  TRACK 03 MODE1/2352
    INDEX 01 00:00:00
"#,
            &[
                ("track01.bin", 200),
                ("track02.bin", 300),
                ("track03.bin", 40),
            ],
        );
        assert_gd_cue_rejected(cue_path, "pregap on track 1", |err| {
            matches!(err, ChdError::UnsupportedGdCue(_))
        })
        .await;

        let dir = tempfile::tempdir().unwrap();
        let (cue_path, _) = write_gd_cue(
            dir.path(),
            r#"REM SINGLE-DENSITY AREA
FILE "track01.bin" BINARY
  TRACK 01 MODE1/2352
    INDEX 01 00:00:00
FILE "track02.bin" BINARY
  TRACK 02 AUDIO
    PREGAP 00:02:00
    INDEX 01 00:00:00
REM HIGH-DENSITY AREA
FILE "track03.bin" BINARY
  TRACK 03 MODE1/2352
    INDEX 01 00:00:00
"#,
            &[
                ("track01.bin", 20),
                ("track02.bin", 300),
                ("track03.bin", 40),
            ],
        );
        assert_gd_cue_rejected(cue_path, "PREGAP directive", |err| {
            matches!(err, ChdError::UnsupportedGdCue(_))
        })
        .await;

        // Sparse, so the 45001 frames of track 1 are never written.
        let dir = tempfile::tempdir().unwrap();
        let (cue_path, _) = write_gd_cue(
            dir.path(),
            r#"REM SINGLE-DENSITY AREA
FILE "track01.bin" BINARY
  TRACK 01 MODE1/2352
    INDEX 01 00:00:00
REM HIGH-DENSITY AREA
FILE "track03.bin" BINARY
  TRACK 03 MODE1/2352
    INDEX 01 00:00:00
"#,
            &[("track03.bin", 40)],
        );
        std::fs::File::create(dir.path().join("track01.bin"))
            .unwrap()
            .set_len(45_001 * 2352)
            .unwrap();
        assert_gd_cue_rejected(cue_path, "single-density area past LBA 45000", |err| {
            matches!(err, ChdError::UnsupportedGdCue(_))
        })
        .await;

        let dir = tempfile::tempdir().unwrap();
        let (cue_path, _) = write_gd_cue(
            dir.path(),
            r#"REM SINGLE-DENSITY AREA
FILE "track01.bin" BINARY
  TRACK 01 MODE1/2352
    INDEX 01 00:00:00
FILE "track02.bin" BINARY
  TRACK 02 AUDIO
    INDEX 00 00:00:00
    INDEX 01 00:02:00
    POSTGAP 00:02:00
REM HIGH-DENSITY AREA
FILE "track03.bin" BINARY
  TRACK 03 MODE1/2352
    INDEX 01 00:00:00
"#,
            &[
                ("track01.bin", 20),
                ("track02.bin", 300),
                ("track03.bin", 40),
            ],
        );
        assert_gd_cue_rejected(cue_path, "POSTGAP on track 2", |err| {
            matches!(err, ChdError::UnsupportedGdCue(_))
        })
        .await;

        let dir = tempfile::tempdir().unwrap();
        let (cue_path, _) = write_gd_cue(
            dir.path(),
            r#"REM HIGH-DENSITY AREA
FILE "track01.bin" BINARY
  TRACK 01 MODE1/2352
    INDEX 01 00:00:00
REM HIGH-DENSITY AREA
FILE "track02.bin" BINARY
  TRACK 02 AUDIO
    INDEX 00 00:00:00
    INDEX 01 00:02:00
REM HIGH-DENSITY AREA
FILE "track03.bin" BINARY
  TRACK 03 MODE1/2352
    INDEX 01 00:00:00
REM SINGLE-DENSITY AREA
"#,
            &[
                ("track01.bin", 20),
                ("track02.bin", 300),
                ("track03.bin", 40),
            ],
        );
        assert_gd_cue_rejected(cue_path, "no single-density track", |err| {
            matches!(err, ChdError::UnsupportedGdCue(_))
        })
        .await;

        let dir = tempfile::tempdir().unwrap();
        let (cue_path, _) = write_gd_cue(
            dir.path(),
            r#"REM SINGLE-DENSITY AREA
FILE "track01.bin" BINARY
  TRACK 01 MODE1/2352
    INDEX 01 00:00:00
FILE "track02.bin" BINARY
  TRACK 02 AUDIO
    INDEX 00 00:00:00
    INDEX 01 00:02:00
REM HIGH-DENSITY AREA
FILE "track03.bin" BINARY
  TRACK 03 MODE1/2352
    INDEX 01 00:00:00
"#,
            &[
                ("track01.bin", 20),
                ("track02.bin", 150),
                ("track03.bin", 40),
            ],
        );
        assert_gd_cue_rejected(cue_path, "track 2 with only its pregap", |err| {
            matches!(err, ChdError::EmptyCueTrack { track: 2 })
        })
        .await;
    }

    /// The cue without its single-density marker is not a GD-ROM layout,
    /// so it still compresses to a CD CHD with CHT2 track entries.
    #[tokio::test]
    async fn gd_cue_needs_both_density_markers() {
        let dir = tempfile::tempdir().unwrap();
        let (cue_path, _) = write_gd_cue_three(dir.path());
        let sheet = std::fs::read_to_string(&cue_path).unwrap();
        std::fs::write(&cue_path, sheet.replace("REM SINGLE-DENSITY AREA\n", "")).unwrap();
        let chd_path = dir.path().join("game.chd");
        convert_to_chd(
            &NoProgress,
            cue_path,
            chd_path.clone(),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();

        {
            let handle = crate::disc::chd::reader::open_chd_sync(&chd_path).unwrap();
            assert!(
                handle
                    .metadata
                    .iter()
                    .any(|m| m.tag == crate::disc::chd::models::CHD_METADATA_TAG_CD)
            );
        }
        let meta = cd_track_metadata(&chd_path);
        assert!(!meta.contains("PAD:"), "metadata: {meta}");
    }

    /// Runs the reference `createcd` on `cue_path` and our converter, then
    /// requires the reference tool to verify our CHD and both CHDs to report
    /// the same SHA1 and TRACK lines (two SHA1 lines plus one per track).
    async fn assert_chdman_gd_cue_parity(
        chdman: &std::ffi::OsStr,
        dir: &std::path::Path,
        cue_path: PathBuf,
        tracks: usize,
    ) {
        let their_chd = dir.join("their.chd");
        let status = std::process::Command::new(chdman)
            .args(["createcd", "-i"])
            .arg(&cue_path)
            .arg("-o")
            .arg(&their_chd)
            .status()
            .expect("run chdman createcd");
        assert!(status.success(), "chdman createcd failed");

        let our_chd = dir.join("our.chd");
        convert_to_chd(
            &NoProgress,
            cue_path,
            our_chd.clone(),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();
        let status = std::process::Command::new(chdman)
            .args(["verify", "-i"])
            .arg(&our_chd)
            .status()
            .expect("run chdman verify");
        assert!(status.success(), "chdman rejected our GD-ROM CHD");

        let info_lines = |path: &std::path::Path| -> Vec<String> {
            let out = std::process::Command::new(chdman)
                .args(["info", "-v", "-i"])
                .arg(path)
                .output()
                .expect("run chdman info");
            assert!(out.status.success(), "chdman info failed");
            let lines: Vec<String> = String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter(|l| l.contains("SHA1") || l.contains("TRACK:"))
                .map(str::to_string)
                .collect();
            assert_eq!(lines.len(), tracks + 2, "{lines:?}");
            lines
        };
        assert_eq!(info_lines(&their_chd), info_lines(&our_chd));
    }

    /// Set ROMCONVERTO_CHDMAN to the binary path to enable.
    #[tokio::test]
    async fn chdman_gd_cue_parity() {
        let Some(chdman) = std::env::var_os("ROMCONVERTO_CHDMAN") else {
            return;
        };
        let five_dir = tempfile::tempdir().unwrap();
        let (five, _) = write_gd_cue_five(five_dir.path());
        assert_chdman_gd_cue_parity(&chdman, five_dir.path(), five, 5).await;

        let three_dir = tempfile::tempdir().unwrap();
        let (three, _) = write_gd_cue_three(three_dir.path());
        assert_chdman_gd_cue_parity(&chdman, three_dir.path(), three, 3).await;
    }

    use crate::disc::laserdisc::avi::test_fixtures::{
        AviSpec, build_avi, pattern_frame, pattern_samples,
    };

    /// Small non-interlaced synthetic laserdisc AVI: fast to compress
    /// while still exercising real avhuff encode/decode.
    fn ld_avi() -> Vec<u8> {
        let frames: Vec<Vec<u8>> = (0..2).map(|i| pattern_frame(64, 48, i as u8)).collect();
        let samples = pattern_samples(4000, 1);
        build_avi(&AviSpec {
            width: 64,
            height: 48,
            timescale: 30000,
            sampletime: 1001,
            video_format: *b"YUY2",
            frames: &frames,
            channels: 1,
            sample_rate: 48_000,
            sample_bits: 16,
            samples: &samples,
            index: true,
            block_align_override: None,
            video_length_override: None,
        })
    }

    fn has_av_tag(path: &std::path::Path) -> bool {
        crate::disc::chd::reader::open_chd_sync(path)
            .unwrap()
            .flavor()
            == ChdFlavor::Ld
    }

    #[tokio::test]
    async fn avi_auto_routes_to_ld_chd() {
        let dir = tempfile::tempdir().unwrap();
        let avi_path = dir.path().join("game.avi");
        std::fs::write(&avi_path, ld_avi()).unwrap();
        let chd_path = dir.path().join("game.chd");

        convert_disc_to_chd(
            &NoProgress,
            avi_path,
            chd_path.clone(),
            None,
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();

        let header = crate::disc::chd::reader::open_chd_sync(&chd_path)
            .unwrap()
            .header;
        assert_eq!(header.compressor_0, *b"avhu");
        assert!(has_av_tag(&chd_path));
    }

    #[tokio::test]
    async fn avi_with_compressed_video_errors_naming_the_fourcc() {
        let dir = tempfile::tempdir().unwrap();
        let avi_path = dir.path().join("game.avi");
        let frames: Vec<Vec<u8>> = (0..2).map(|i| pattern_frame(64, 48, i as u8)).collect();
        let samples = pattern_samples(4000, 1);
        let data = build_avi(&AviSpec {
            width: 64,
            height: 48,
            timescale: 30000,
            sampletime: 1001,
            video_format: *b"HFYU",
            frames: &frames,
            channels: 1,
            sample_rate: 48_000,
            sample_bits: 16,
            samples: &samples,
            index: true,
            block_align_override: None,
            video_length_override: None,
        });
        std::fs::write(&avi_path, data).unwrap();
        let chd_path = dir.path().join("game.chd");

        let err = convert_avi_to_chd(
            &NoProgress,
            avi_path,
            chd_path,
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("HFYU"), "{err}");
    }

    #[tokio::test]
    async fn ld_mode_on_iso_errors() {
        let dir = tempfile::tempdir().unwrap();
        let iso_path = dir.path().join("game.iso");
        std::fs::write(&iso_path, mixed_iso(4)).unwrap();
        let chd_path = dir.path().join("game.chd");

        let err = convert_disc_to_chd(
            &NoProgress,
            iso_path,
            chd_path,
            Some(DiscMode::Ld),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ChdError::LdModeNeedsAvi));
    }

    #[tokio::test]
    async fn dvd_mode_on_avi_errors() {
        let dir = tempfile::tempdir().unwrap();
        let avi_path = dir.path().join("game.avi");
        std::fs::write(&avi_path, ld_avi()).unwrap();
        let chd_path = dir.path().join("game.chd");

        let err = convert_disc_to_chd(
            &NoProgress,
            avi_path,
            chd_path,
            Some(DiscMode::Dvd),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ChdError::AviNeedsLdMode(DiscMode::Dvd)));
    }

    #[tokio::test]
    async fn ld_rejects_option_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let avi_path = dir.path().join("game.avi");
        std::fs::write(&avi_path, ld_avi()).unwrap();

        for opts in [
            ChdOptions {
                codecs: Some(vec![ChdCodec::Zstd]),
                ..Default::default()
            },
            ChdOptions {
                level: Some(5),
                ..Default::default()
            },
            ChdOptions {
                hunk_size: Some(4096),
                ..Default::default()
            },
        ] {
            let chd_path = dir.path().join("game.chd");
            let err = convert_disc_to_chd(
                &NoProgress,
                avi_path.clone(),
                chd_path,
                None,
                opts,
                CancelToken::new(),
            )
            .await
            .unwrap_err();
            assert!(matches!(err, ChdError::LdRejectsOverride { .. }));
        }
    }

    #[tokio::test]
    async fn ld_chd_verify_passes_then_fails_after_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let avi_path = dir.path().join("game.avi");
        std::fs::write(&avi_path, ld_avi()).unwrap();
        let chd_path = dir.path().join("game.chd");

        convert_disc_to_chd(
            &NoProgress,
            avi_path,
            chd_path.clone(),
            None,
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();

        verify_chd(
            &NoProgress,
            chd_path.clone(),
            None,
            false,
            CancelToken::new(),
        )
        .await
        .unwrap();

        let mut chd = std::fs::read(&chd_path).unwrap();
        let data_start = 124 + 17;
        let mid = data_start + (chd.len() - data_start) / 2;
        chd[mid] ^= 0xFF;
        std::fs::write(&chd_path, &chd).unwrap();

        assert!(
            verify_chd(&NoProgress, chd_path, None, false, CancelToken::new())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn ld_chd_extraction_is_unsupported() {
        let dir = tempfile::tempdir().unwrap();
        let avi_path = dir.path().join("game.avi");
        std::fs::write(&avi_path, ld_avi()).unwrap();
        let chd_path = dir.path().join("game.chd");

        convert_disc_to_chd(
            &NoProgress,
            avi_path,
            chd_path.clone(),
            None,
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();

        let out = dir.path().join("restored");
        let err = extract_from_chd(&NoProgress, chd_path.clone(), out, None, CancelToken::new())
            .await
            .unwrap_err();
        assert!(matches!(err, ChdError::LdExtractionUnsupported));

        let err = is_dvd_mode_chd(chd_path).await.unwrap_err();
        assert!(matches!(err, ChdError::LdExtractionUnsupported));
    }
}
