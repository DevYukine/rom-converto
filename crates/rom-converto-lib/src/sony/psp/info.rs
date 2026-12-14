//! `EBOOT.PBP` metadata: `PARAM.SFO` fields, the `ICON0.PNG` artwork, the
//! per-segment layout, and the kind of image `DATA.PSAR` holds.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::info::{ContentKind, Image};
use crate::sony::psp::pbp::{
    DATA_PSAR, DATA_PSP, ICON0_PNG, PARAM_SFO, PIC1_PNG, Pbp, SEGMENT_COUNT, SEGMENT_NAMES, Segment,
};
use crate::sony::psx::pbp::DiscId;
use crate::sony::psx::pbp::format::{
    PSISOIMG_INFO_LEN, PSTITLEIMG_INFO_LEN, disc_offsets, read_psisoimg,
};
use crate::util::sfo::Sfo;

/// Cap on a segment read whole into memory for metadata, so a corrupt
/// header cannot ask for a huge allocation.
const MAX_METADATA_BYTES: u64 = 4 * 1024 * 1024;

/// The image `DATA.PSAR` carries, identified by its first 8 bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub enum PsarKind {
    /// PSN-distributed UMD image.
    Npumdimg,
    /// PS1 Classic disc image.
    Psisoimg,
    /// PS1 Classic multi-disc container, whose magic is `PSTITLEIMG`.
    Pstitleimg,
    /// A magic matching none of the known kinds.
    Unknown { magic: String },
}

/// One PBP segment as reported by [`read_info`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct PbpSegmentInfo {
    pub name: String,
    pub offset: u64,
    pub size: u64,
    pub present: bool,
}

/// One disc of a PS1 Classic EBOOT, read from its PSISOIMG header.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct PbpDiscInfo {
    /// The disc's own ID, such as `SLUS99999`. `PARAM.SFO` carries only
    /// the first disc's.
    pub serial: Option<String>,
    pub title: Option<String>,
    /// Where the disc's PSISOIMG starts inside `DATA.PSAR`.
    pub offset: u64,
    /// Bytes the disc takes inside `DATA.PSAR`, its header included.
    pub size: u64,
}

/// Metadata read from an `EBOOT.PBP`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct PbpInfo {
    pub physical_bytes: u64,
    pub version: u32,
    pub title: Option<String>,
    pub disc_id: Option<String>,
    pub disc_version: Option<String>,
    /// The raw `CATEGORY` code, kept verbatim even when undecoded.
    pub category: Option<String>,
    pub category_label: Option<String>,
    /// Normalized category, derived from [`PbpInfo::category`]. A UMD
    /// image never carries an update or DLC category.
    #[serde(default)]
    pub content_kind: Option<ContentKind>,
    pub psp_system_ver: Option<String>,
    pub parental_level: Option<u32>,
    pub region: Option<u32>,
    pub icon: Option<Image>,
    /// `PIC1.PNG`, the XMB background.
    #[serde(default)]
    pub background: Option<Image>,
    pub segments: Vec<PbpSegmentInfo>,
    /// `None` when the container carries no `DATA.PSAR`.
    pub psar_kind: Option<PsarKind>,
    /// Every disc of a PS1 Classic EBOOT, in order; empty for other kinds.
    #[serde(default)]
    pub discs: Vec<PbpDiscInfo>,
    /// Read from the segment files `psp extract` writes, not from an
    /// `EBOOT.PBP`, so `version` and the segment offsets are unknown and 0.
    #[serde(default)]
    pub extracted: bool,
}

/// Reads `EBOOT.PBP` metadata from `path`.
///
/// # Errors
/// Returns an error if the file cannot be read or does not carry a valid
/// PBP header. A malformed `PARAM.SFO`, `ICON0.PNG` or `PIC1.PNG` leaves
/// those fields unset rather than failing the read.
pub fn read_info(path: &Path) -> Result<PbpInfo> {
    let mut file =
        File::open(path).with_context(|| format!("pbp info: open {}", path.display()))?;
    let pbp =
        Pbp::read(&mut file).with_context(|| format!("pbp info: parse {}", path.display()))?;
    read_segments(pbp.file_size, pbp.version, &pbp.segments, |_| {
        Ok(file.try_clone()?)
    })
}

/// Whether `dir` is one game [`read_folder_info`] reads: a game folder
/// holding an `EBOOT.PBP`, or the segment files `psp extract` writes. A
/// folder of game folders is not one game, so it is left out. Only checks
/// that files exist.
pub fn is_folder(dir: &Path) -> bool {
    dir.join("EBOOT.PBP").is_file() || is_extracted(dir)
}

/// Reads a folder [`is_folder`] accepts, or a folder of game folders the
/// way `psx to-pbp` writes them, which reads the first game by name.
pub fn read_folder_info(dir: &Path) -> Result<PbpInfo> {
    if let Some(eboot) = find_eboot(dir) {
        return read_info(&eboot);
    }
    if !is_extracted(dir) {
        bail!(
            "pbp info: {} holds no EBOOT.PBP and no extracted PBP segments",
            dir.display()
        );
    }
    let segments = SEGMENT_NAMES.map(|name| Segment {
        offset: 0,
        size: std::fs::metadata(dir.join(name))
            .ok()
            .filter(|meta| meta.is_file())
            .map_or(0, |meta| meta.len()),
    });
    let physical_bytes = segments.iter().map(|s| s.size).sum();
    let info = read_segments(physical_bytes, 0, &segments, |index| {
        let path = dir.join(SEGMENT_NAMES[index]);
        File::open(&path).with_context(|| format!("pbp info: open {}", path.display()))
    })?;
    Ok(PbpInfo {
        extracted: true,
        ..info
    })
}

fn find_eboot(dir: &Path) -> Option<PathBuf> {
    let own = dir.join("EBOOT.PBP");
    if own.is_file() {
        return Some(own);
    }
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
        .map(|entry| entry.path().join("EBOOT.PBP"))
        .filter(|eboot| eboot.is_file())
        .min()
}

/// `psp extract` writes only the segments an EBOOT carries; every EBOOT
/// carries `PARAM.SFO` and code in `DATA.PSP` or `DATA.PSAR`.
fn is_extracted(dir: &Path) -> bool {
    let has = |index: usize| dir.join(SEGMENT_NAMES[index]).is_file();
    has(PARAM_SFO) && (has(DATA_PSP) || has(DATA_PSAR))
}

/// Reads every field from the segments; `open(index)` gives a file in
/// which `segments[index]` lies.
fn read_segments(
    physical_bytes: u64,
    version: u32,
    segments: &[Segment; SEGMENT_COUNT],
    open: impl Fn(usize) -> Result<File>,
) -> Result<PbpInfo> {
    let read = |index: usize| -> Result<Option<Vec<u8>>> {
        let segment = segments[index];
        if segment.size == 0 {
            return Ok(None);
        }
        read_capped(&mut open(index)?, segment)
    };
    let sfo = read(PARAM_SFO)?.and_then(|bytes| Sfo::parse(&bytes).ok());
    let category = sfo
        .as_ref()
        .and_then(|s| s.get_str("CATEGORY"))
        .map(str::to_string);
    let category_label = category
        .as_deref()
        .and_then(category_label)
        .map(str::to_string);
    let content_kind = category.as_deref().and_then(content_kind_from_category);
    let psar = segments[DATA_PSAR];
    let (psar_kind, discs) = if psar.size == 0 {
        (None, Vec::new())
    } else {
        let mut file = open(DATA_PSAR)?;
        let kind = read_psar_kind(&mut file, psar)?;
        let discs = read_discs(&mut file, psar, kind.as_ref())?;
        (kind, discs)
    };

    Ok(PbpInfo {
        physical_bytes,
        version,
        title: sfo
            .as_ref()
            .and_then(|s| s.get_str("TITLE"))
            .map(str::to_string),
        disc_id: sfo
            .as_ref()
            .and_then(|s| s.get_str("DISC_ID"))
            .map(str::to_string),
        disc_version: sfo
            .as_ref()
            .and_then(|s| s.get_str("DISC_VERSION"))
            .map(str::to_string),
        category,
        category_label,
        content_kind,
        psp_system_ver: sfo
            .as_ref()
            .and_then(|s| s.get_str("PSP_SYSTEM_VER"))
            .map(str::to_string),
        parental_level: sfo.as_ref().and_then(|s| s.get_u32("PARENTAL_LEVEL")),
        region: sfo.as_ref().and_then(|s| s.get_u32("REGION")),
        icon: read(ICON0_PNG)?.and_then(Image::from_png),
        background: read(PIC1_PNG)?.and_then(Image::from_png),
        segments: SEGMENT_NAMES
            .iter()
            .zip(segments.iter())
            .map(|(name, s)| PbpSegmentInfo {
                name: (*name).to_string(),
                offset: s.offset,
                size: s.size,
                present: s.size > 0,
            })
            .collect(),
        psar_kind,
        discs,
        extracted: false,
    })
}

/// The discs a `PSISOIMG` or `PSTITLEIMG` `DATA.PSAR` holds. A disc whose
/// header lies past the segment or lacks its magic is left out.
fn read_discs<R: Read + Seek>(
    reader: &mut R,
    psar: Segment,
    kind: Option<&PsarKind>,
) -> Result<Vec<PbpDiscInfo>> {
    let offsets = match kind {
        Some(PsarKind::Psisoimg) => vec![0],
        Some(PsarKind::Pstitleimg) => match read_at::<PSTITLEIMG_INFO_LEN, _>(reader, psar, 0)? {
            Some(header) => disc_offsets(&header),
            None => return Ok(Vec::new()),
        },
        _ => return Ok(Vec::new()),
    };
    let mut discs = Vec::with_capacity(offsets.len());
    for offset in offsets {
        let Some(header) = read_at::<PSISOIMG_INFO_LEN, _>(reader, psar, offset)? else {
            continue;
        };
        let Some(iso) = read_psisoimg(&header) else {
            continue;
        };
        discs.push(PbpDiscInfo {
            serial: iso.id.map(|id| {
                DiscId::parse(id.trim_start_matches('_')).map_or(id, |parsed| parsed.sfo())
            }),
            title: iso.title,
            offset,
            size: iso.len,
        });
    }
    Ok(discs)
}

/// The `N` bytes at `offset` into `segment`, or `None` when they run past
/// its end.
fn read_at<const N: usize, R: Read + Seek>(
    reader: &mut R,
    segment: Segment,
    offset: u64,
) -> Result<Option<[u8; N]>> {
    if offset
        .checked_add(N as u64)
        .is_none_or(|end| end > segment.size)
    {
        return Ok(None);
    }
    reader.seek(SeekFrom::Start(segment.offset + offset))?;
    let mut buf = [0u8; N];
    reader.read_exact(&mut buf)?;
    Ok(Some(buf))
}

/// Only codes whose meaning is unambiguous are decoded; everything else
/// stays raw in [`PbpInfo::category`].
fn category_label(code: &str) -> Option<&'static str> {
    match code {
        "UG" => Some("UMD game"),
        "MG" => Some("Memory Stick game"),
        "ME" | "MS" => Some("PS1 Classic"),
        _ => None,
    }
}

/// A UMD/EBOOT `CATEGORY` only ever names a game; there is no update or
/// DLC category on this medium.
fn content_kind_from_category(code: &str) -> Option<ContentKind> {
    match code {
        "UG" | "MG" | "ME" | "MS" => Some(ContentKind::Game),
        _ => None,
    }
}

fn read_capped<R: Read + Seek>(reader: &mut R, segment: Segment) -> Result<Option<Vec<u8>>> {
    if segment.size == 0 || segment.size > MAX_METADATA_BYTES {
        return Ok(None);
    }
    reader.seek(SeekFrom::Start(segment.offset))?;
    let mut buf = vec![0u8; segment.size as usize];
    reader.read_exact(&mut buf)?;
    Ok(Some(buf))
}

pub(crate) fn read_psar_kind<R: Read + Seek>(
    reader: &mut R,
    segment: Segment,
) -> Result<Option<PsarKind>> {
    if segment.size < 8 {
        return Ok(None);
    }
    reader.seek(SeekFrom::Start(segment.offset))?;
    let mut magic = [0u8; 8];
    reader.read_exact(&mut magic)?;
    Ok(Some(match &magic {
        b"NPUMDIMG" => PsarKind::Npumdimg,
        b"PSISOIMG" => PsarKind::Psisoimg,
        b"PSTITLEI" => PsarKind::Pstitleimg,
        other => PsarKind::Unknown {
            magic: other
                .iter()
                .map(|&b| if b.is_ascii_graphic() { b as char } else { '.' })
                .collect(),
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sony::psp::pbp::test_fixtures::build_pbp;
    use crate::util::sfo::test_fixtures::{Val, build_sfo};

    /// A PNG whose signature and IHDR are real; the rest is not read.
    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&[8, 6, 0, 0, 0]);
        out
    }

    fn eboot(category: &'static str, psar: &[u8]) -> Vec<u8> {
        let sfo = build_sfo(&[
            ("CATEGORY", Val::Str(category)),
            ("DISC_ID", Val::Str("NPUH10041")),
            ("DISC_VERSION", Val::Str("1.02")),
            ("PARENTAL_LEVEL", Val::U32(5)),
            ("PSP_SYSTEM_VER", Val::Str("6.20")),
            ("REGION", Val::U32(0x8000)),
            ("TITLE", Val::Str("Test EBOOT")),
        ]);
        let icon = png(144, 80);
        build_pbp(
            0x10000,
            &[
                &sfo,
                &icon,
                &[],
                &[],
                &png(480, 272),
                &[],
                b"DATA.PSP",
                psar,
            ],
        )
    }

    fn write(bytes: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("EBOOT.PBP");
        std::fs::write(&path, bytes).expect("write eboot");
        (dir, path)
    }

    #[test]
    fn reads_the_segments_psp_extract_writes_like_their_eboot() {
        let (dir, path) = write(&eboot("UG", b"NPUMDIMG\0\0\0\0\0\0\0\0"));
        let out = dir.path().join("out");
        crate::sony::psp::extract_segments(&crate::util::NoProgress, &path, &out).unwrap();

        assert!(is_folder(&out));
        let eboot = read_info(&path).unwrap();
        let folder = read_folder_info(&out).unwrap();
        assert!(folder.extracted);
        assert_eq!(folder.version, 0);
        assert_eq!(folder.title.as_deref(), Some("Test EBOOT"));
        assert_eq!(folder.disc_id.as_deref(), Some("NPUH10041"));
        assert_eq!(folder.disc_version, eboot.disc_version);
        assert_eq!(folder.psp_system_ver, eboot.psp_system_ver);
        assert_eq!(folder.region, eboot.region);
        assert_eq!(folder.psar_kind, Some(PsarKind::Npumdimg));
        assert_eq!(folder.icon.as_ref().expect("icon").width, 144);
        assert_eq!(folder.background.as_ref().expect("pic1").width, 480);
        let sizes = |info: &PbpInfo| info.segments.iter().map(|s| s.size).collect::<Vec<_>>();
        assert_eq!(sizes(&folder), sizes(&eboot));
        assert_eq!(folder.physical_bytes, sizes(&eboot).iter().sum::<u64>());
    }

    #[test]
    fn a_folder_of_game_folders_reads_the_first_eboot_by_name() {
        let dir = tempfile::tempdir().unwrap();
        for (game, category) in [("SLUS99999", "UG"), ("SLES99998", "MG")] {
            std::fs::create_dir(dir.path().join(game)).unwrap();
            std::fs::write(
                dir.path().join(game).join("EBOOT.PBP"),
                eboot(category, b""),
            )
            .unwrap();
        }

        // Several games are not one game, but a read of the folder takes the first.
        assert!(!is_folder(dir.path()));
        assert!(is_folder(&dir.path().join("SLUS99999")));
        let info = read_folder_info(dir.path()).unwrap();
        assert!(!info.extracted);
        assert_eq!(info.version, 0x10000);
        assert_eq!(info.category.as_deref(), Some("MG"));

        let empty = tempfile::tempdir().unwrap();
        std::fs::write(empty.path().join("PARAM.SFO"), b"").unwrap();
        assert!(!is_folder(empty.path()));
        assert!(read_folder_info(empty.path()).is_err());
    }

    #[test]
    fn reads_param_sfo_icon_and_layout() {
        let (_dir, path) = write(&eboot("UG", b"NPUMDIMG\0\0\0\0\0\0\0\0"));
        let info = read_info(&path).expect("read info");

        assert_eq!(info.version, 0x10000);
        assert_eq!(info.title.as_deref(), Some("Test EBOOT"));
        assert_eq!(info.disc_id.as_deref(), Some("NPUH10041"));
        assert_eq!(info.disc_version.as_deref(), Some("1.02"));
        assert_eq!(info.category.as_deref(), Some("UG"));
        assert_eq!(info.category_label.as_deref(), Some("UMD game"));
        assert_eq!(info.content_kind, Some(ContentKind::Game));
        assert_eq!(info.psp_system_ver.as_deref(), Some("6.20"));
        assert_eq!(info.parental_level, Some(5));
        assert_eq!(info.region, Some(0x8000));
        assert_eq!(info.psar_kind, Some(PsarKind::Npumdimg));

        let icon = info.icon.expect("icon0.png");
        assert_eq!((icon.width, icon.height), (144, 80));
        let background = info.background.expect("pic1.png");
        assert_eq!((background.width, background.height), (480, 272));

        assert_eq!(info.segments.len(), 8);
        let present: Vec<&str> = info
            .segments
            .iter()
            .filter(|s| s.present)
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(
            present,
            vec![
                "PARAM.SFO",
                "ICON0.PNG",
                "PIC1.PNG",
                "DATA.PSP",
                "DATA.PSAR"
            ]
        );
        assert_eq!(info.segments[6].size, b"DATA.PSP".len() as u64);
        assert!(info.segments.iter().all(|s| s.present == (s.size > 0)));
        assert_eq!(
            info.physical_bytes,
            std::fs::metadata(&path).expect("stat").len()
        );
    }

    #[test]
    fn decodes_only_known_category_codes() {
        for (code, want, want_kind) in [
            ("UG", Some("UMD game"), Some(ContentKind::Game)),
            ("MG", Some("Memory Stick game"), Some(ContentKind::Game)),
            ("ME", Some("PS1 Classic"), Some(ContentKind::Game)),
            ("MS", Some("PS1 Classic"), Some(ContentKind::Game)),
            ("XX", None, None),
        ] {
            let (_dir, path) = write(&eboot(code, b"NPUMDIMG"));
            let info = read_info(&path).expect("read info");
            assert_eq!(info.category.as_deref(), Some(code));
            assert_eq!(info.category_label.as_deref(), want, "category {code}");
            assert_eq!(info.content_kind, want_kind, "category {code}");
        }
    }

    #[test]
    fn identifies_psar_kinds() {
        for (magic, want) in [
            (&b"NPUMDIMG"[..], PsarKind::Npumdimg),
            (&b"PSISOIMG"[..], PsarKind::Psisoimg),
            (&b"PSTITLEIMG"[..], PsarKind::Pstitleimg),
            (
                &b"WHATEVER"[..],
                PsarKind::Unknown {
                    magic: "WHATEVER".to_string(),
                },
            ),
        ] {
            let (_dir, path) = write(&eboot("UG", magic));
            assert_eq!(read_info(&path).expect("read info").psar_kind, Some(want));
        }
    }

    #[test]
    fn a_disc_header_past_data_psar_is_left_out() {
        let mut psar = b"PSTITLEIMG000000".to_vec();
        psar.resize(PSTITLEIMG_INFO_LEN, 0);
        for (i, offset) in [0x8000u32, 0x10000, 0x18000, 0x20000, 0x28000]
            .iter()
            .enumerate()
        {
            psar[0x200 + i * 4..0x204 + i * 4].copy_from_slice(&offset.to_le_bytes());
        }
        let (_dir, path) = write(&eboot("ME", &psar));
        let info = read_info(&path).expect("read info");
        assert_eq!(info.psar_kind, Some(PsarKind::Pstitleimg));
        assert!(info.discs.is_empty());
    }

    #[test]
    fn missing_psar_reports_absent() {
        let (_dir, path) = write(&eboot("UG", &[]));
        let info = read_info(&path).expect("read info");
        assert_eq!(info.psar_kind, None);
        assert!(!info.segments[7].present);
    }

    #[test]
    fn malformed_param_sfo_leaves_fields_unset() {
        let bytes = build_pbp(
            1,
            &[b"not an sfo", &[], &[], &[], &[], &[], &[], b"NPUMDIMG"],
        );
        let (_dir, path) = write(&bytes);
        let info = read_info(&path).expect("read info");
        assert_eq!(info.title, None);
        assert_eq!(info.category, None);
        assert!(info.icon.is_none());
        assert!(info.background.is_none());
        assert_eq!(info.psar_kind, Some(PsarKind::Npumdimg));
    }
}
