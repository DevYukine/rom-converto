//! `info` extractor for NX archives (`.nx`).

use std::fs::File;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::{NxReader, Platform, SnapshotType};
use crate::info::Image;
use crate::nintendo::nx::info::{NxControl, NxNacpTitle, control_from_nacp};
use crate::nintendo::nx::models::nacp::{Nacp, NacpLanguage};

/// Payload for [`crate::info::InfoResult::Nxar`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct NxarInfo {
    /// "Switch 1", "Switch 2" or "Unknown", from the first application.
    pub platform: String,
    pub file_size: u64,
    pub apps: Vec<NxarAppInfo>,
    pub snapshots: Vec<NxarSnapshotInfo>,
    /// Icon of the first application that has one.
    pub icon: Option<Image>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct NxarAppInfo {
    /// Application id as 16 hex digits.
    pub id: String,
    pub platform: String,
    pub title: Option<String>,
    pub publisher: Option<String>,
    /// NACP fields, plus the localized titles of languages the NACP lacks.
    pub control: Option<NxControl>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct NxarSnapshotInfo {
    /// `base`, `update`, `dlc`, `standalone_update` or `unknown`.
    pub kind: String,
    /// Owning application id as 16 hex digits.
    pub app_id: String,
    pub program_id: Option<String>,
    pub addon_id: Option<String>,
    pub version: u32,
    pub display_version: Option<String>,
    pub file_count: u64,
    pub logical_size: u64,
    /// `native` when the snapshot keeps its NCA content id, else `tree`.
    pub storage: String,
}

/// The label the info types use for a platform.
pub(crate) fn platform_label(platform: Platform) -> &'static str {
    match platform {
        Platform::Unknown => "Unknown",
        Platform::Switch1 => "Switch 1",
        Platform::Switch2 => "Switch 2",
    }
}

/// Switch icons are 256x256 JPEGs. The decoder refuses a larger canvas
/// before allocating it, so a crafted icon cannot claim gigabytes.
const MAX_ICON_SIDE: u32 = 1024;

/// Wraps PNG bytes as is and re-encodes anything else the image crate
/// decodes (JPEG icons); `None` for bytes that are no image or larger than
/// [`MAX_ICON_SIDE`] on a side.
pub(crate) fn icon_image(bytes: Vec<u8>) -> Option<Image> {
    if bytes.starts_with(b"\x89PNG") {
        return Image::from_png(bytes);
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_ICON_SIDE);
    limits.max_image_height = Some(MAX_ICON_SIDE);
    reader.limits(limits);
    let rgba = reader.decode().ok()?.to_rgba8();
    let (w, h) = rgba.dimensions();
    let png = crate::util::pixel::encode_png(rgba.as_raw(), w, h).ok()?;
    Some(Image::new(png, w, h))
}

/// The fields of the NACP in `nacp` plus a title for each `(language tag,
/// name)` of `localized` whose language the NACP has none for; `None`
/// when `nacp` is no NACP.
pub(crate) fn archive_control<'a>(
    nacp: &[u8],
    localized: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Option<NxControl> {
    let mut control = control_from_nacp(Nacp::parse(nacp).ok()?);
    for (tag, name) in localized {
        let language =
            NacpLanguage::from_tag(tag).map_or_else(|| tag.to_string(), |l| format!("{l:?}"));
        if !control.titles.iter().any(|t| t.language == language) {
            control.titles.push(NxNacpTitle {
                language,
                name: name.to_string(),
                publisher: String::new(),
            });
        }
    }
    Some(control)
}

/// Reads the catalog of the NX archive at `path`.
///
/// # Errors
///
/// Fails when the file cannot be opened or is not a valid NX archive.
pub fn read_info(path: &Path) -> Result<NxarInfo> {
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let file_size = file.metadata()?.len();
    let reader = NxReader::open(file).context("not a valid NX archive")?;

    let apps = reader
        .apps()
        .iter()
        .map(|app| NxarAppInfo {
            id: format!("{:016X}", app.id),
            platform: platform_label(app.platform).to_string(),
            title: app.title.clone(),
            publisher: app.publisher.clone(),
            control: app
                .nacp
                .and_then(|media| reader.media(media).ok())
                .and_then(|nacp| {
                    archive_control(
                        &nacp,
                        app.localized
                            .iter()
                            .filter_map(|(tag, name, _)| Some((tag.as_str(), name.as_deref()?))),
                    )
                }),
        })
        .collect::<Vec<_>>();
    let icon = reader
        .apps()
        .iter()
        .find_map(|app| app.icon)
        .and_then(|media| reader.media(media).ok())
        .and_then(icon_image);

    let snapshots = reader
        .snapshots()
        .iter()
        .enumerate()
        .map(|(i, snap)| NxarSnapshotInfo {
            kind: match snap.kind {
                SnapshotType::Base => "base",
                SnapshotType::Update => "update",
                SnapshotType::Dlc => "dlc",
                SnapshotType::StandaloneUpdate => "standalone_update",
                SnapshotType::Unknown => "unknown",
            }
            .to_string(),
            app_id: format!("{:016X}", snap.app),
            program_id: snap.program.map(|(id, _)| format!("{id:016X}")),
            addon_id: snap.addon_id.map(|id| format!("{id:016X}")),
            version: snap.version,
            display_version: snap.display_version.clone(),
            file_count: reader
                .tree(i)
                .iter()
                .filter(|(_, file)| file.is_some())
                .count() as u64,
            logical_size: snap.logical_size,
            storage: if snap.content_id.is_some() {
                "native"
            } else {
                "tree"
            }
            .to_string(),
        })
        .collect();

    Ok(NxarInfo {
        platform: apps
            .first()
            .map_or("Unknown", |app| app.platform.as_str())
            .to_string(),
        file_size,
        apps,
        snapshots,
        icon,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nintendo::nxar::write::tests::{ADDON, APP, sample};
    use std::io::{Seek, Write};

    #[test]
    fn reads_apps_and_snapshots_of_a_sample_archive() {
        let (mut file, _) = sample();
        let mut tmp = tempfile::NamedTempFile::new().unwrap();
        file.rewind().unwrap();
        std::io::copy(&mut file, &mut tmp).unwrap();
        tmp.flush().unwrap();

        let info = read_info(tmp.path()).unwrap();
        assert_eq!(info.platform, "Switch 1");
        assert_eq!(info.file_size, std::fs::metadata(tmp.path()).unwrap().len());
        assert_eq!(info.apps.len(), 1);
        assert_eq!(info.apps[0].id, format!("{APP:016X}"));
        assert_eq!(info.apps[0].title.as_deref(), Some("Sample"));
        assert_eq!(info.apps[0].publisher.as_deref(), Some("Pub"));
        let kinds = info
            .snapshots
            .iter()
            .map(|s| s.kind.as_str())
            .collect::<Vec<_>>();
        assert_eq!(kinds, ["base", "update", "dlc"]);
        assert_eq!(info.snapshots[0].display_version.as_deref(), Some("1.0.0"));
        assert_eq!(info.snapshots[1].version, 0x10000);
        assert_eq!(info.snapshots[2].addon_id, Some(format!("{ADDON:016X}")));
        assert_eq!(info.snapshots[0].storage, "tree");
        assert!(info.snapshots[0].file_count > 0);
        assert!(info.snapshots[0].logical_size > 0);
    }

    #[tokio::test]
    async fn a_packed_nacp_fills_the_app_control() {
        use crate::nintendo::nx::models::npdm::tests::npdm;
        use crate::nintendo::nx::test_fixtures::titles;
        use crate::nintendo::nx::{PackFormat, pack_async, plan_pack};
        use crate::util::{CancelToken, NoProgress};

        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("raw");
        for (rel, data) in [
            ("exefs/main.npdm", npdm(0x200, 0x0100_0000_0000_1000)),
            ("romfs/a.bin", vec![1; 0x100]),
            ("control.nacp", titles::nacp("Game", "1.0.0")),
        ] {
            let path = raw.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, data).unwrap();
        }
        let out = dir.path().join("game.nx");
        let plan = plan_pack(
            &[raw],
            out.clone(),
            PackFormat::Nx,
            crate::nintendo::nx::Platform::Switch1,
            None,
        )
        .unwrap();
        pack_async(plan, 3, false, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        let info = read_info(&out).unwrap();
        let control = info.apps[0].control.as_ref().expect("control");
        assert_eq!(control.display_version, "1.0.0");
        let names: Vec<(&str, &str)> = control
            .titles
            .iter()
            .map(|t| (t.language.as_str(), t.name.as_str()))
            .collect();
        assert_eq!(names, [("AmericanEnglish", "Game"), ("Japanese", "ゲーム")]);
    }

    #[test]
    fn icon_image_refuses_a_canvas_past_the_icon_limit() {
        let jpeg = |width: u32| {
            let mut out = Vec::new();
            image::codecs::jpeg::JpegEncoder::new(&mut out)
                .encode(
                    &vec![0x80; width as usize * 3],
                    width,
                    1,
                    image::ExtendedColorType::Rgb8,
                )
                .unwrap();
            out
        };
        let icon = icon_image(jpeg(MAX_ICON_SIDE)).unwrap();
        assert_eq!((icon.width, icon.height), (MAX_ICON_SIDE, 1));
        assert!(icon_image(jpeg(MAX_ICON_SIDE + 1)).is_none());
    }

    #[test]
    fn rejects_a_file_that_is_not_an_archive() {
        let mut tmp = tempfile::NamedTempFile::new().unwrap();
        tmp.write_all(&[0; 64]).unwrap();
        assert!(read_info(tmp.path()).is_err());
    }
}
