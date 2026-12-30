//! What inspection shows for an `.x1z` file or an Xbox One / Series X|S dump
//! folder.

use std::fs::File;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::dump::{self, MAX_ICON_BYTES};
use super::error::X1zResult;
use super::format::{META_IDENTITY_NAME, PackageKind, Platform, SectionType, meta_records};
use super::manifest::{self, DeviceFamilies};
use super::reader::{Container, node_totals};
use crate::info::Image;
use crate::util::fs::is_os_junk_file;

/// Title metadata of an `.x1z` file or an Xbox One / Series X|S dump folder.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct X1zInfo {
    pub content: X1zContent,
    /// The consoles the package is for, such as `Xbox One`.
    pub platform: String,
    pub display_name: Option<String>,
    pub identity_name: Option<String>,
    pub publisher: Option<String>,
    pub version: String,
    pub package_full_name: Option<String>,
    /// Xbox Live title id as 8 hex digits.
    pub title_id: Option<String>,
    /// Xbox Live service config id.
    pub scid: Option<String>,
    /// Path of the main executable of a base game.
    pub executable: Option<String>,
    /// Files in the package, `None` for an update or a bundle.
    pub file_count: Option<u64>,
    /// Bytes of every file in the package, `None` for an update or a bundle.
    pub total_file_bytes: Option<u64>,
    pub icon: Option<Image>,
    /// `None` for a dump folder.
    pub container: Option<X1zContainerInfo>,
}

/// What an `.x1z` file or a dump folder holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub enum X1zContent {
    Base,
    Update,
    Dlc,
    Bundle,
}

/// The container properties of an `.x1z` file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct X1zContainerInfo {
    /// `major.minor` of the format.
    pub format_version: String,
    pub compressed_size: u64,
    pub block_size: u32,
    /// Hash of every file name and content, as 64 hex digits.
    pub content_id: String,
}

/// Reads the title metadata of the `.x1z` file or the dump folder `path`.
/// Updates and bundles are read too.
///
/// # Errors
///
/// Fails when a folder holds no readable package manifest, when a file is not
/// an `.x1z` container this version supports, and when its metadata is
/// damaged.
pub fn read_info(path: &Path) -> X1zResult<X1zInfo> {
    if path.is_dir() {
        read_folder(path)
    } else {
        read_file(path)
    }
}

fn read_folder(dir: &Path) -> X1zResult<X1zInfo> {
    let dump = dump::inspect(dir)?;
    let (file_count, total_file_bytes) = folder_totals(dir)?;
    let manifest = dump.manifest;
    Ok(X1zInfo {
        content: content(dump.kind),
        platform: platform_text(dump.platform, manifest.families).to_string(),
        display_name: Some(dump.display_name),
        identity_name: Some(manifest.identity_name),
        publisher: non_empty(manifest.publisher),
        version: version_text(manifest.version),
        package_full_name: Some(dump.package_full_name),
        title_id: title_id_text(manifest.title_id, manifest.scid),
        scid: manifest.scid.map(guid_text),
        executable: non_empty(dump.executable),
        file_count: Some(file_count),
        total_file_bytes: Some(total_file_bytes),
        icon: dump.icon.and_then(Image::from_png),
        container: None,
    })
}

fn read_file(path: &Path) -> X1zResult<X1zInfo> {
    let file = File::open(path)?;
    let compressed_size = file.metadata()?.len();
    let container = Container::open(file)?;
    // The header alone describes the package, so a manifest that does not
    // parse only leaves out what it would add.
    let manifest = container
        .section(SectionType::Manifest)?
        .and_then(|xml| manifest::parse(&xml).ok());
    let meta = container.section(SectionType::Meta)?.unwrap_or_default();
    let identity_name = meta_records(&meta)?
        .into_iter()
        .find(|(tag, _)| *tag == META_IDENTITY_NAME)
        .and_then(|(_, name)| non_empty(String::from_utf8_lossy(name).into_owned()))
        .or_else(|| {
            manifest
                .as_ref()
                .map(|manifest| manifest.identity_name.clone())
        });
    let icon = container
        .find(SectionType::Icon)
        .filter(|section| section.size.max(section.stored_size) <= MAX_ICON_BYTES)
        .map(|section| container.read_section(section))
        .transpose()?;
    let totals = match container.header.kind {
        PackageKind::Base | PackageKind::Dlc => Some(node_totals(&container)?),
        PackageKind::Update | PackageKind::Bundle => None,
    };

    let header = container.header;
    let families = manifest.as_ref().map(|manifest| manifest.families);
    let scid = Some(header.scid)
        .filter(|scid| *scid != [0; 16])
        .or_else(|| manifest.as_ref()?.scid);
    let title_id = manifest.as_ref().and_then(|manifest| manifest.title_id);
    let executable = non_empty(header.executable).or_else(|| match header.kind {
        PackageKind::Base => non_empty(manifest.as_ref()?.executable.replace('\\', "/")),
        _ => None,
    });
    Ok(X1zInfo {
        content: content(header.kind),
        platform: platform_text(header.platform, families.unwrap_or_default()).to_string(),
        display_name: non_empty(header.display_name)
            .filter(|name| !manifest::is_resource_reference(name))
            .or_else(|| identity_name.clone()),
        identity_name,
        publisher: manifest.and_then(|manifest| non_empty(manifest.publisher)),
        version: version_text(header.pkg_version),
        package_full_name: non_empty(header.pfn),
        title_id: title_id_text(title_id, scid),
        scid: scid.map(guid_text),
        executable,
        file_count: totals.map(|(files, _)| files),
        total_file_bytes: totals.map(|(_, bytes)| bytes),
        icon: icon.and_then(Image::from_png),
        container: Some(X1zContainerInfo {
            format_version: format!("{}.{}", header.version_major, header.version_minor),
            compressed_size,
            block_size: 1u32 << header.block_log2,
            content_id: hex::encode(header.content_id),
        }),
    })
}

/// The number and size of the files under `dir` that packing stores. Entries
/// that packing refuses are left out, so a folder that holds one still shows
/// its title.
fn folder_totals(dir: &Path) -> std::io::Result<(u64, u64)> {
    let (mut files, mut bytes) = (0, 0);
    let mut pending = vec![dir.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() && !entry.file_name().to_str().is_some_and(is_os_junk_file) {
                files += 1;
                bytes += entry.metadata()?.len();
            }
        }
    }
    Ok((files, bytes))
}

fn content(kind: PackageKind) -> X1zContent {
    match kind {
        PackageKind::Base => X1zContent::Base,
        PackageKind::Update => X1zContent::Update,
        PackageKind::Dlc => X1zContent::Dlc,
        PackageKind::Bundle => X1zContent::Bundle,
    }
}

fn platform_text(platform: Platform, families: DeviceFamilies) -> &'static str {
    match platform {
        Platform::Unknown => "Unknown",
        Platform::Era => "Xbox One",
        Platform::X360Bc => "Xbox 360 on Xbox One",
        Platform::Gdk => match (families.xbox_one, families.scarlett) {
            (true, true) => "Xbox One, Xbox Series X|S",
            (true, false) => "Xbox One",
            (false, true) => "Xbox Series X|S",
            (false, false) if families.pc => "PC",
            (false, false) => "Unknown",
        },
    }
}

fn version_text([major, minor, build, revision]: [u16; 4]) -> String {
    format!("{major}.{minor}.{build}.{revision}")
}

/// The title id of the manifest, else the one that a service config id of
/// the form `00000000-0000-0000-0000-0000XXXXXXXX` holds.
fn title_id_text(title_id: Option<u32>, scid: Option<[u8; 16]>) -> Option<String> {
    let from_scid = || {
        let (zeros, id) = scid.as_ref()?.split_last_chunk::<4>()?;
        zeros
            .iter()
            .all(|byte| *byte == 0)
            .then_some(u32::from_be_bytes(*id))
    };
    title_id
        .or_else(from_scid)
        .map(|title_id| format!("{title_id:08X}"))
}

fn guid_text(guid: [u8; 16]) -> String {
    let hex = hex::encode(guid);
    [
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    ]
    .join("-")
}

fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::microsoft::x1z::format::{HEADER_SIZE, Header};
    use crate::microsoft::x1z::{X1zError, pack};
    use crate::util::pixel::encode_png;
    use crate::util::{CancelToken, NoProgress};
    use std::path::PathBuf;

    const CONTOSO_SCID: &str = "0c0a1b2c-3d4e-4f50-8a6b-7c8d9e0f1a2b";

    fn era_manifest(title: &str, live: &str) -> String {
        format!(
            r#"<Package><Identity Name="ContosoRacer" Publisher="CN=Publisher" Version="1.0.0.20" ProcessorArchitecture="x64"/>
            <Properties><DisplayName>{title}</DisplayName></Properties>
            <Applications><Application Executable="Bin\Racer.exe"/></Applications>
            <Extensions><mx:XboxLive {live}/></Extensions></Package>"#
        )
    }

    /// Writes a base game dump of 4 stored files and one junk file.
    fn base_dump(parent: &Path, manifest: &str) -> PathBuf {
        let dump = parent.join("Contoso");
        let mount = dump.join("Mount");
        std::fs::create_dir_all(mount.join("Bin")).unwrap();
        std::fs::create_dir(mount.join("@eaDir")).unwrap();
        std::fs::write(mount.join("AppxManifest.xml"), manifest).unwrap();
        std::fs::write(mount.join("Bin").join("Racer.exe"), [7u8; 5000]).unwrap();
        std::fs::write(mount.join("@eaDir").join("thumb.bin"), [1u8; 30]).unwrap();
        std::fs::write(mount.join(".DS_Store"), [0u8; 100]).unwrap();
        let icon = encode_png(&[0xFF; 16], 2, 2).unwrap();
        std::fs::write(mount.join("StoreLogo.png"), icon).unwrap();
        dump
    }

    async fn packed(dump: &Path) -> PathBuf {
        let file = dump.with_file_name("game.x1z");
        pack(dump, &file, 1, &NoProgress, CancelToken::new())
            .await
            .unwrap();
        file
    }

    /// Rewrites both header copies of the container at `path`.
    fn edit_header(path: &Path, edit: impl FnOnce(&mut Header)) {
        let mut data = std::fs::read(path).unwrap();
        let mut header = Header::decode(data[..HEADER_SIZE].try_into().unwrap()).unwrap();
        edit(&mut header);
        let raw = header.encode();
        let end_copy = data.len() - HEADER_SIZE;
        data[..HEADER_SIZE].copy_from_slice(&raw);
        data[end_copy..].copy_from_slice(&raw);
        std::fs::write(path, data).unwrap();
    }

    fn drop_section(header: &mut Header, ty: SectionType) {
        header.sections.retain(|section| section.ty != ty as u32);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_packed_file_shows_what_its_folder_shows() {
        let dir = tempfile::tempdir().unwrap();
        let live = format!(r#"TitleId="1A2B3C4D" PrimaryServiceConfigId="{CONTOSO_SCID}""#);
        let dump = base_dump(dir.path(), &era_manifest("Contoso Räcer", &live));
        let folder = read_info(&dump).unwrap();

        assert_eq!(folder.content, X1zContent::Base);
        assert_eq!(folder.platform, "Xbox One");
        assert_eq!(folder.display_name.as_deref(), Some("Contoso Räcer"));
        assert_eq!(folder.identity_name.as_deref(), Some("ContosoRacer"));
        assert_eq!(folder.publisher.as_deref(), Some("CN=Publisher"));
        assert_eq!(folder.version, "1.0.0.20");
        assert_eq!(
            folder.package_full_name.as_deref(),
            Some("ContosoRacer_1.0.0.20_x64__zjr0dfhgjwvde")
        );
        assert_eq!(folder.title_id.as_deref(), Some("1A2B3C4D"));
        assert_eq!(folder.scid.as_deref(), Some(CONTOSO_SCID));
        assert_eq!(folder.executable.as_deref(), Some("Mount/Bin/Racer.exe"));
        assert_eq!(folder.file_count, Some(4));
        assert_eq!(folder.icon.as_ref().map(|icon| icon.width), Some(2));
        assert!(folder.container.is_none());

        let path = packed(&dump).await;
        let mut file = read_info(&path).unwrap();
        let container = file.container.take().unwrap();
        assert_eq!(
            serde_json::to_value(&file).unwrap(),
            serde_json::to_value(&folder).unwrap()
        );
        assert_eq!(container.format_version, "1.1");
        assert_eq!(container.block_size, 128 * 1024);
        assert_eq!(
            container.compressed_size,
            std::fs::metadata(&path).unwrap().len()
        );
        assert_eq!(container.content_id.len(), 64);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn updates_and_bundles_are_read_without_file_totals() {
        let dir = tempfile::tempdir().unwrap();
        let path = packed(&base_dump(dir.path(), &era_manifest("Contoso", ""))).await;
        for (kind, want) in [
            (PackageKind::Update, X1zContent::Update),
            (PackageKind::Bundle, X1zContent::Bundle),
        ] {
            edit_header(&path, |header| header.kind = kind);
            let info = read_info(&path).unwrap();
            assert_eq!(info.content, want);
            assert_eq!(info.display_name.as_deref(), Some("Contoso"));
            assert_eq!((info.file_count, info.total_file_bytes), (None, None));
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_without_a_manifest_is_described_by_its_header() {
        let dir = tempfile::tempdir().unwrap();
        let live = r#"ServiceConfigId="00000000-0000-0000-0000-00001a2b3c4d""#;
        let path = packed(&base_dump(dir.path(), &era_manifest("Contoso", live))).await;
        edit_header(&path, |header| {
            header.executable.clear();
            header.display_name = "ms-resource:AppName".to_string();
        });
        let info = read_info(&path).unwrap();
        assert_eq!(info.executable.as_deref(), Some("Bin/Racer.exe"));
        assert_eq!(info.display_name.as_deref(), Some("ContosoRacer"));

        edit_header(&path, |header| drop_section(header, SectionType::Manifest));
        let info = read_info(&path).unwrap();
        assert_eq!(info.executable, None);
        assert_eq!(info.publisher, None);
        assert_eq!(info.identity_name.as_deref(), Some("ContosoRacer"));
        assert_eq!(info.title_id.as_deref(), Some("1A2B3C4D"));
        assert_eq!(info.file_count, Some(4));

        edit_header(&path, |header| drop_section(header, SectionType::Meta));
        let info = read_info(&path).unwrap();
        assert_eq!(info.identity_name, None);
        assert_eq!(info.display_name, None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_oversized_icon_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let file = packed(&base_dump(dir.path(), &era_manifest("Racer", ""))).await;
        assert!(read_info(&file).unwrap().icon.is_some());
        edit_header(&file, |header| {
            for section in &mut header.sections {
                if section.ty == SectionType::Icon as u32 {
                    section.size = MAX_ICON_BYTES + 1;
                }
            }
        });
        let info = read_info(&file).unwrap();
        assert!(info.icon.is_none());
        assert_eq!(info.display_name.as_deref(), Some("Racer"));
    }

    #[test]
    fn a_title_id_comes_from_a_service_config_id_that_holds_only_one() {
        let mut scid = [0; 16];
        scid[12..].copy_from_slice(&[0x00, 0x2B, 0x3C, 0x4D]);
        assert_eq!(title_id_text(None, Some(scid)).as_deref(), Some("002B3C4D"));
        assert_eq!(
            title_id_text(Some(0xFF), Some(scid)).as_deref(),
            Some("000000FF")
        );
        scid[0] = 1;
        assert_eq!(title_id_text(None, Some(scid)), None);
        assert_eq!(title_id_text(None, None), None);
    }

    #[test]
    fn a_gdk_platform_names_its_console_families() {
        let text = |xbox_one, scarlett, pc| {
            let families = DeviceFamilies {
                xbox_one,
                scarlett,
                pc,
            };
            platform_text(Platform::Gdk, families)
        };
        assert_eq!(text(true, false, false), "Xbox One");
        assert_eq!(text(false, true, false), "Xbox Series X|S");
        assert_eq!(text(true, true, true), "Xbox One, Xbox Series X|S");
        assert_eq!(text(false, false, true), "PC");
        assert_eq!(text(false, false, false), "Unknown");
    }

    #[test]
    fn a_dlc_folder_shows_as_dlc() {
        let dir = tempfile::tempdir().unwrap();
        let config = r#"<Game><Identity Name="Pack" Publisher="CN=Publisher" Version="1.0.0.0"/>
            <TargetDeviceFamilyForDLC>Scarlett</TargetDeviceFamilyForDLC></Game>"#;
        std::fs::write(dir.path().join("MicrosoftGame.Config"), config).unwrap();
        let info = read_info(dir.path()).unwrap();
        assert_eq!(info.content, X1zContent::Dlc);
        assert_eq!(info.platform, "Xbox Series X|S");
        assert_eq!(info.display_name.as_deref(), Some("Pack"));
        assert_eq!(info.executable, None);
        assert_eq!(info.title_id, None);
        assert!(info.icon.is_none());
    }

    #[test]
    fn other_folders_and_files_fail() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(read_info(dir.path()), Err(X1zError::NotADump(_))));
        let file = dir.path().join("game.x1z");
        std::fs::write(&file, [0u8; 3 * HEADER_SIZE]).unwrap();
        assert!(matches!(read_info(&file), Err(X1zError::BadMagic)));
    }
}
