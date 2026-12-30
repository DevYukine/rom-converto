//! PS Vita `.vpk` packages: a ZIP archive whose `sce_sys` directory holds
//! the title metadata (`param.sfo`) and the bubble icon (`icon0.png`).

use std::fs::File;
use std::io::Read;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::info::{ContentKind, Image};
use crate::util::CancelToken;
use crate::util::fs::collect_all_files;
use crate::util::sfo::Sfo;

const SFO_MEMBER: &str = "sce_sys/param.sfo";
const ICON_MEMBER: &str = "sce_sys/icon0.png";
const BACKGROUND_MEMBER: &str = "sce_sys/pic0.png";

/// Cap on a `param.sfo` read out of an untrusted archive.
const MAX_SFO_BYTES: u64 = 1 << 20;
/// Cap on an `icon0.png` read out of an untrusted archive.
const MAX_ICON_BYTES: u64 = 4 << 20;

/// PS4 title id prefixes. A PS4 app dump carries a plaintext
/// `sce_sys/param.sfo` too.
const PS4_TITLE_ID_PREFIXES: [&str; 2] = ["CUSA", "PLAS"];

/// Metadata read from a `.vpk` package.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct VpkInfo {
    pub title: Option<String>,
    pub title_id: Option<String>,
    pub content_id: Option<String>,
    pub app_ver: Option<String>,
    /// `CATEGORY` exactly as stored in `param.sfo`.
    pub category: Option<String>,
    /// Human label for [`VpkInfo::category`], when the code is a known one.
    pub category_label: Option<String>,
    /// Normalized category, derived from [`VpkInfo::category`].
    #[serde(default)]
    pub content_kind: Option<ContentKind>,
    pub icon: Option<Image>,
    /// `sce_sys/pic0.png`, the LiveArea background artwork.
    #[serde(default)]
    pub background: Option<Image>,
    /// Number of file members, not counting directory entries.
    pub file_count: u32,
    /// Total uncompressed size of all file members.
    pub total_size: u64,
    /// Read from a title folder, such as the one `vita extract` writes,
    /// not from a `.vpk`.
    #[serde(default)]
    pub extracted: bool,
}

/// Reads the `sce_sys` metadata and icon from the `.vpk` archive at `path`.
pub fn read_info(path: &Path) -> Result<VpkInfo> {
    let file = File::open(path).with_context(|| format!("vpk info: open {}", path.display()))?;
    let mut zip = zip::ZipArchive::new(file)
        .with_context(|| format!("vpk info: read zip {}", path.display()))?;

    let mut info = VpkInfo::default();
    let mut sfo_index = None;
    let mut icon_index = None;
    let mut background_index = None;
    for i in 0..zip.len() {
        let entry = zip.by_index(i)?;
        let name = entry.name()?;
        // enclosed_name is None for absolute or parent-traversing paths.
        if entry.enclosed_name().is_none() {
            continue;
        }
        if entry.is_dir() {
            continue;
        }
        info.file_count += 1;
        info.total_size += entry.size();

        let name = name.replace('\\', "/").to_ascii_lowercase();
        match name.as_str() {
            SFO_MEMBER => sfo_index = Some(i),
            ICON_MEMBER => icon_index = Some(i),
            BACKGROUND_MEMBER => background_index = Some(i),
            _ => {}
        }
    }

    if let Some(i) = sfo_index
        && let Some(sfo) = read_member(&mut zip, i, MAX_SFO_BYTES)?
            .as_deref()
            .and_then(|bytes| Sfo::parse(bytes).ok())
    {
        apply_sfo(&mut info, &sfo);
    }
    if let Some(i) = icon_index {
        info.icon = read_member(&mut zip, i, MAX_ICON_BYTES)?.and_then(Image::from_png);
    }
    if let Some(i) = background_index {
        info.background = read_member(&mut zip, i, MAX_ICON_BYTES)?.and_then(Image::from_png);
    }

    Ok(info)
}

/// Whether `dir` is a Vita title folder [`read_folder_info`] reads: it
/// holds a `sce_sys/param.sfo` that does not name a PS4 title. One that
/// does not parse still counts, since `vita extract` leaves it
/// PFS-encrypted.
pub fn is_folder(dir: &Path) -> bool {
    let Ok(Some(bytes)) = read_file(&dir.join(SFO_MEMBER), MAX_SFO_BYTES) else {
        return false;
    };
    let ps4 = Sfo::parse(&bytes).is_ok_and(|sfo| {
        sfo.get_str("TITLE_ID")
            .is_some_and(|id| PS4_TITLE_ID_PREFIXES.iter().any(|p| id.starts_with(p)))
    });
    !ps4
}

/// Reads a Vita title folder, such as the one `vita extract` writes, the
/// way [`read_info`] reads a `.vpk`. Files `vita extract` leaves PFS
/// encrypted do not parse, so their fields stay unset.
pub fn read_folder_info(dir: &Path, cancel: &CancelToken) -> Result<VpkInfo> {
    let files = collect_all_files(dir, None, cancel)
        .with_context(|| format!("vita folder info: walk {}", dir.display()))?;
    let mut info = VpkInfo {
        extracted: true,
        ..VpkInfo::default()
    };
    for file in &files {
        info.file_count += 1;
        info.total_size += std::fs::metadata(file)?.len();
    }
    if let Some(sfo) = read_file(&dir.join(SFO_MEMBER), MAX_SFO_BYTES)?
        .as_deref()
        .and_then(|bytes| Sfo::parse(bytes).ok())
    {
        apply_sfo(&mut info, &sfo);
    }
    info.icon = read_file(&dir.join(ICON_MEMBER), MAX_ICON_BYTES)?.and_then(Image::from_png);
    info.background =
        read_file(&dir.join(BACKGROUND_MEMBER), MAX_ICON_BYTES)?.and_then(Image::from_png);
    Ok(info)
}

fn apply_sfo(info: &mut VpkInfo, sfo: &Sfo) {
    info.title = sfo.get_str("TITLE").map(str::to_string);
    info.title_id = sfo.get_str("TITLE_ID").map(str::to_string);
    info.content_id = sfo.get_str("CONTENT_ID").map(str::to_string);
    info.app_ver = sfo.get_str("APP_VER").map(str::to_string);
    info.category = sfo.get_str("CATEGORY").map(str::to_string);
    info.category_label = info.category.as_deref().and_then(category_label);
    info.content_kind = info
        .category
        .as_deref()
        .and_then(content_kind_from_category);
}

/// Reads the file at `path` whole, or `None` when it is missing, larger
/// than `max`, or not a regular file. A symlink is not followed and a FIFO
/// is never opened, so neither can lead out of the folder or block.
pub(crate) fn read_file(path: &Path, max: u64) -> Result<Option<Vec<u8>>> {
    if !std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()) {
        return Ok(None);
    }
    let mut buf = Vec::new();
    File::open(path)?.take(max + 1).read_to_end(&mut buf)?;
    Ok((buf.len() as u64 <= max).then_some(buf))
}

/// Reads member `index` whole, or `None` when it is larger than `max`.
fn read_member(zip: &mut zip::ZipArchive<File>, index: usize, max: u64) -> Result<Option<Vec<u8>>> {
    let mut entry = zip.by_index(index)?;
    if entry.size() > max {
        return Ok(None);
    }
    let mut buf = Vec::with_capacity(entry.size() as usize);
    entry.read_to_end(&mut buf)?;
    Ok(Some(buf))
}

/// Label for the `param.sfo` `CATEGORY` codes a Vita package can carry.
fn category_label(category: &str) -> Option<String> {
    let label = match category {
        "gd" => "Application",
        "gp" => "Patch",
        "ac" => "Additional content",
        "gda" => "Application (bundled)",
        _ => return None,
    };
    Some(label.to_string())
}

/// Maps a Vita `param.sfo` `CATEGORY` code to the shared content vocabulary.
fn content_kind_from_category(category: &str) -> Option<ContentKind> {
    match category {
        "gd" | "gda" => Some(ContentKind::Game),
        "gp" => Some(ContentKind::Update),
        "ac" => Some(ContentKind::Dlc),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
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

    fn write_vpk(path: &Path, entries: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts: zip::write::SimpleFileOptions =
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in entries {
            zip.start_file(*name, opts).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn reads_param_sfo_icon_and_totals() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.vpk");
        let sfo = build_sfo(&[
            ("APP_VER", Val::Str("01.02")),
            ("CATEGORY", Val::Str("gd")),
            (
                "CONTENT_ID",
                Val::Str("EP9000-PCSF00001_00-EXAMPLE000000000"),
            ),
            ("TITLE", Val::Str("Example Game")),
            ("TITLE_ID", Val::Str("PCSF00001")),
        ]);
        let icon = png(128, 128);
        let background = png(960, 544);
        write_vpk(
            &path,
            &[
                ("sce_sys/param.sfo", &sfo),
                ("sce_sys/icon0.png", &icon),
                ("sce_sys/pic0.png", &background),
                ("eboot.bin", &[0u8; 64]),
            ],
        );

        let info = read_info(&path).unwrap();
        assert_eq!(info.title.as_deref(), Some("Example Game"));
        assert_eq!(info.title_id.as_deref(), Some("PCSF00001"));
        assert_eq!(
            info.content_id.as_deref(),
            Some("EP9000-PCSF00001_00-EXAMPLE000000000")
        );
        assert_eq!(info.app_ver.as_deref(), Some("01.02"));
        assert_eq!(info.category.as_deref(), Some("gd"));
        assert_eq!(info.category_label.as_deref(), Some("Application"));
        assert_eq!(info.content_kind, Some(ContentKind::Game));
        assert_eq!(info.file_count, 4);
        assert_eq!(
            info.total_size,
            sfo.len() as u64 + icon.len() as u64 + background.len() as u64 + 64
        );

        let icon = info.icon.expect("icon0.png");
        assert_eq!((icon.width, icon.height), (128, 128));
        let background = info.background.expect("pic0.png");
        assert_eq!((background.width, background.height), (960, 544));
    }

    #[test]
    fn maps_category_to_content_kind() {
        for (category, want) in [("gp", ContentKind::Update), ("ac", ContentKind::Dlc)] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("game.vpk");
            let sfo = build_sfo(&[("CATEGORY", Val::Str(category))]);
            write_vpk(&path, &[("sce_sys/param.sfo", &sfo)]);

            let info = read_info(&path).unwrap();
            assert_eq!(info.category.as_deref(), Some(category));
            assert_eq!(info.content_kind, Some(want), "category {category}");
        }
    }

    #[test]
    fn vpk_without_sce_sys_still_reports_totals() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bare.vpk");
        write_vpk(&path, &[("readme.txt", b"hi")]);

        let info = read_info(&path).unwrap();
        assert_eq!(info.file_count, 1);
        assert_eq!(info.total_size, 2);
        assert!(info.title.is_none());
        assert!(info.icon.is_none());
    }

    #[test]
    fn reads_a_title_folder_like_a_vpk() {
        let dir = tempfile::tempdir().unwrap();
        let sfo = build_sfo(&[
            ("APP_VER", Val::Str("01.02")),
            ("CATEGORY", Val::Str("gd")),
            ("TITLE", Val::Str("Example Game")),
            ("TITLE_ID", Val::Str("PCSF00001")),
        ]);
        let icon = png(128, 128);
        std::fs::create_dir(dir.path().join("sce_sys")).unwrap();
        std::fs::write(dir.path().join("sce_sys/param.sfo"), &sfo).unwrap();
        std::fs::write(dir.path().join("sce_sys/icon0.png"), &icon).unwrap();
        std::fs::write(dir.path().join("eboot.bin"), [0u8; 64]).unwrap();

        assert!(is_folder(dir.path()));
        let info = read_folder_info(dir.path(), &CancelToken::new()).unwrap();
        assert!(info.extracted);
        assert_eq!(info.title.as_deref(), Some("Example Game"));
        assert_eq!(info.title_id.as_deref(), Some("PCSF00001"));
        assert_eq!(info.app_ver.as_deref(), Some("01.02"));
        assert_eq!(info.content_kind, Some(ContentKind::Game));
        assert_eq!(info.file_count, 3);
        assert_eq!(info.total_size, sfo.len() as u64 + icon.len() as u64 + 64);
        assert_eq!(info.icon.expect("icon0.png").width, 128);
        assert!(info.background.is_none());
    }

    #[test]
    fn a_title_folder_with_an_encrypted_param_sfo_still_reports_totals() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sce_sys")).unwrap();
        std::fs::write(dir.path().join("sce_sys/param.sfo"), [0xAB; 300]).unwrap();

        let info = read_folder_info(dir.path(), &CancelToken::new()).unwrap();
        assert_eq!(info.file_count, 1);
        assert_eq!(info.total_size, 300);
        assert!(info.title.is_none());
        assert!(is_folder(dir.path()));
        assert!(!is_folder(&dir.path().join("sce_sys")));
    }

    #[test]
    fn a_ps4_app_folder_is_not_a_vita_title_folder() {
        for (title_id, vita) in [
            ("CUSA00001", false),
            ("PLAS00001", false),
            ("PCSE00001", true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir(dir.path().join("sce_sys")).unwrap();
            let sfo = build_sfo(&[
                ("CATEGORY", Val::Str("gd")),
                ("TITLE_ID", Val::Str(title_id)),
            ]);
            std::fs::write(dir.path().join("sce_sys/param.sfo"), sfo).unwrap();
            assert_eq!(is_folder(dir.path()), vita, "{title_id}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_title_folder_does_not_follow_symlinked_members() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside.png");
        std::fs::write(&outside, png(128, 128)).unwrap();
        let title = dir.path().join("title");
        std::fs::create_dir_all(title.join("sce_sys")).unwrap();
        let sfo = build_sfo(&[("TITLE", Val::Str("Example Game"))]);
        std::fs::write(title.join("sce_sys/param.sfo"), sfo).unwrap();
        std::os::unix::fs::symlink(&outside, title.join("sce_sys/icon0.png")).unwrap();

        let info = read_folder_info(&title, &CancelToken::new()).unwrap();
        assert_eq!(info.title.as_deref(), Some("Example Game"));
        assert!(info.icon.is_none());
    }

    #[test]
    fn rejects_non_zip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.vpk");
        std::fs::write(&path, b"not a zip archive at all").unwrap();
        assert!(read_info(&path).is_err());
    }
}
