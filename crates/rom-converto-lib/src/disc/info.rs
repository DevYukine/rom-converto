//! `info` for a cue sheet or ISO of a disc no console reader claims: the
//! track list, the image size, and the ISO9660 primary volume fields of
//! the data track.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::disc::chd::writer::metadata::track_frames;
use crate::disc::cue::CueParser;
use crate::sony::disc_source::CueSectors;
use crate::util::fs::has_ext;
use crate::util::iso9660::{IsoVolumeInfo, read_volume_info};

/// A `.cue` or `.iso` disc image read without a console reader.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct DiscImageInfo {
    /// `CUE/BIN` or `ISO`.
    pub format: String,
    /// The cue sheet's tracks; empty for an ISO.
    pub tracks: Vec<DiscTrack>,
    /// Bytes of the files the image is made of: every file the cue sheet
    /// names, or the ISO itself.
    pub physical_bytes: u64,
    /// Primary volume fields of the data track, when it holds an ISO9660
    /// volume.
    pub volume: Option<IsoVolumeInfo>,
}

/// One track of a cue sheet.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct DiscTrack {
    pub number: u8,
    /// Track mode as the sheet names it, such as `MODE1/2352` or `AUDIO`.
    pub mode: String,
    pub sector_size: u32,
    /// Sectors from the track's start to the next track's, `None` when
    /// the sheet's indexes do not lay out over its files.
    pub sectors: Option<u32>,
    /// The file the track's sectors sit in.
    pub file: String,
}

/// Reads the track list, size and ISO9660 volume fields of the `.cue` or
/// `.iso` at `path`.
///
/// # Errors
/// Returns an error when the image, or a file its cue sheet names, cannot
/// be read, or the sheet does not parse.
pub fn read_info(path: &Path) -> Result<DiscImageInfo> {
    if has_ext(path, "cue") {
        return read_cue(path);
    }
    let file = File::open(path).with_context(|| format!("read {}", path.display()))?;
    Ok(DiscImageInfo {
        format: "ISO".to_string(),
        tracks: Vec::new(),
        physical_bytes: file.metadata()?.len(),
        volume: read_volume_info(&mut &file).ok().flatten(),
    })
}

fn read_cue(path: &Path) -> Result<DiscImageInfo> {
    let cue = File::open(path).with_context(|| format!("read {}", path.display()))?;
    let sheet = CueParser::new(path).parse_reader(BufReader::new(cue))?;

    let dir = path.parent().unwrap_or(Path::new("."));
    let mut physical_bytes = 0;
    let mut file_sectors = Vec::with_capacity(sheet.files.len());
    for (index, file) in sheet.files.iter().enumerate() {
        let bin = dir.join(&file.filename);
        let size = std::fs::metadata(&bin)
            .with_context(|| format!("read {}", bin.display()))?
            .len();
        physical_bytes += size;
        // The tracks of one FILE share its sector width.
        let width = sheet
            .tracks
            .iter()
            .find(|t| t.file_index == index)
            .map_or(2352, |t| t.track_type.block_size());
        file_sectors.push(u32::try_from(size / u64::from(width)).unwrap_or(u32::MAX));
    }
    // A TRACK before any FILE has no file to lay out over.
    let lengths = (!sheet.files.is_empty())
        .then(|| track_frames(&sheet, &file_sectors).ok())
        .flatten();

    let tracks = sheet
        .tracks
        .iter()
        .enumerate()
        .map(|(i, track)| DiscTrack {
            number: track.number,
            mode: track.track_type.cue_string().to_string(),
            sector_size: track.track_type.block_size(),
            sectors: lengths.as_ref().map(|lengths| lengths[i]),
            file: sheet
                .files
                .get(track.file_index)
                .map(|f| f.filename.clone())
                .unwrap_or_default(),
        })
        .collect();

    Ok(DiscImageInfo {
        format: "CUE/BIN".to_string(),
        tracks,
        physical_bytes,
        volume: CueSectors::open(path)
            .ok()
            .and_then(|mut src| read_volume_info(&mut src).ok().flatten()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::info::{InfoOptions, InfoResult};
    use crate::sony::DiscContent;
    use crate::util::iso9660::test_fixtures::{IsoSpec, make_iso, set_volume_id};
    use crate::util::{CancelToken, NoProgress};

    fn iso9660() -> Vec<u8> {
        let mut iso = make_iso(&IsoSpec {
            system_id: b"WIN32",
            volume_sectors: 20,
            root_entries: &[],
            file_content: &[],
        });
        set_volume_id(&mut iso, b"GAME_DISC");
        iso
    }

    /// Wraps each 2048-byte sector in a raw MODE1/2352 sector.
    fn mode1_raw(iso: &[u8]) -> Vec<u8> {
        iso.chunks(2048)
            .flat_map(|chunk| {
                let mut sector = vec![0u8; 2352];
                sector[1..12].fill(0xFF);
                sector[16..16 + chunk.len()].copy_from_slice(chunk);
                sector
            })
            .collect()
    }

    /// Writes a data track and a 150-sector audio track, one bin each,
    /// and returns the sheet.
    fn two_track_cue(dir: &Path, data: &[u8]) -> std::path::PathBuf {
        std::fs::write(dir.join("track1.bin"), mode1_raw(data)).expect("write data track");
        std::fs::write(dir.join("track2.bin"), vec![0u8; 150 * 2352]).expect("write audio track");
        let cue = dir.join("game.cue");
        std::fs::write(
            &cue,
            "FILE \"track1.bin\" BINARY\r\n  TRACK 01 MODE1/2352\r\n    INDEX 01 00:00:00\r\n\
             FILE \"track2.bin\" BINARY\r\n  TRACK 02 AUDIO\r\n    INDEX 00 00:00:00\r\n    INDEX 01 00:02:00\r\n",
        )
        .expect("write cue");
        cue
    }

    #[test]
    fn reads_a_two_track_cue_with_and_without_a_volume() {
        let dir = tempfile::tempdir().expect("temp dir");
        for (name, data, volume_id) in [
            ("iso9660", iso9660(), Some("GAME_DISC")),
            ("raw", vec![0u8; 40 * 2048], None),
        ] {
            let sub = dir.path().join(name);
            std::fs::create_dir(&sub).expect("create dir");
            let cue = two_track_cue(&sub, &data);

            let info = match crate::info::read_info(&cue, &InfoOptions::default()) {
                Ok(InfoResult::Disc(info)) => info,
                other => panic!("{name}: expected a generic disc, got {other:?}"),
            };
            assert_eq!(info.format, "CUE/BIN");
            assert_eq!(
                info.physical_bytes,
                (data.len() / 2048 * 2352 + 150 * 2352) as u64
            );
            let tracks: Vec<_> = info
                .tracks
                .iter()
                .map(|t| {
                    (
                        t.number,
                        t.mode.as_str(),
                        t.sector_size,
                        t.sectors,
                        t.file.as_str(),
                    )
                })
                .collect();
            assert_eq!(
                tracks,
                [
                    (
                        1,
                        "MODE1/2352",
                        2352,
                        Some((data.len() / 2048) as u32),
                        "track1.bin"
                    ),
                    (2, "AUDIO", 2352, Some(150), "track2.bin"),
                ],
                "{name}"
            );
            assert_eq!(
                info.volume.and_then(|v| v.volume_id).as_deref(),
                volume_id,
                "{name}"
            );
        }
    }

    #[test]
    fn reads_an_iso_of_another_system() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("game.iso");
        std::fs::write(&path, iso9660()).expect("write iso");

        let info = read_info(&path).expect("read iso");
        assert_eq!(info.format, "ISO");
        assert!(info.tracks.is_empty());
        assert_eq!(info.physical_bytes, 20 * 2048);
        let volume = info.volume.expect("volume");
        assert_eq!(volume.system_id.as_deref(), Some("WIN32"));
        assert_eq!(volume.volume_id.as_deref(), Some("GAME_DISC"));
    }

    fn volume_of(content: Option<DiscContent>) -> IsoVolumeInfo {
        match content {
            Some(DiscContent::Volume(volume)) => volume,
            other => panic!("expected volume content, got {other:?}"),
        }
    }

    /// A CHD of the cue and a CSO of the iso show the volume fields the
    /// source shows.
    #[tokio::test]
    async fn chd_and_cso_show_the_volume_fields_of_their_source() {
        use crate::cso::CsoCompressOptions;
        use crate::disc::chd::{ChdOptions, convert_to_chd};

        let dir = tempfile::tempdir().expect("temp dir");
        let cue = two_track_cue(dir.path(), &iso9660());
        let chd = dir.path().join("game.chd");
        convert_to_chd(
            &NoProgress,
            cue.clone(),
            chd.clone(),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .expect("compress cue");
        let source = read_info(&cue).expect("read cue").volume.expect("volume");
        let content = crate::disc::chd::info::read_info(&chd)
            .expect("read chd")
            .content;
        let volume = volume_of(content);
        assert_eq!(volume.volume_id, source.volume_id);
        assert_eq!(volume.system_id, source.system_id);

        let iso = dir.path().join("game.iso");
        std::fs::write(&iso, iso9660()).expect("write iso");
        let cso = dir.path().join("game.cso");
        crate::cso::compress_to_cso(
            &NoProgress,
            iso.clone(),
            cso.clone(),
            CsoCompressOptions::default(),
            CancelToken::new(),
        )
        .await
        .expect("compress to cso");
        let content = crate::cso::info::read_info(&cso).expect("read cso").content;
        assert_eq!(volume_of(content).volume_id.as_deref(), Some("GAME_DISC"));
    }
}
