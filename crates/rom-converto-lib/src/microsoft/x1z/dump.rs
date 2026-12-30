//! Detection of Xbox One and Series X|S dump folders: the package root, its
//! manifest, and the identity a container stores for them.

use std::fs::{DirEntry, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::error::{X1zError, X1zResult};
use super::format::{PackageKind, Platform};
use super::manifest::{self, Manifest};
use crate::util::is_safe_dirent_name;

/// In order of preference.
const MANIFEST_NAMES: [&str; 2] = ["MicrosoftGame.Config", "AppxManifest.xml"];
/// The subfolder that dump tools name the package root.
const MOUNT_DIR: &str = "Mount";
const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
pub(super) const MAX_ICON_BYTES: u64 = 1024 * 1024;
const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

/// A dump folder and what its manifest says about it.
#[derive(Debug)]
pub(crate) struct Dump {
    pub manifest: Manifest,
    pub manifest_bytes: Vec<u8>,
    pub kind: PackageKind,
    pub platform: Platform,
    pub package_full_name: String,
    pub publisher_id: String,
    /// The main executable of a base game, `/`-joined from the dump folder
    /// in its on-disk spelling. Empty when there is none.
    pub executable: String,
    pub display_name: String,
    /// A PNG file.
    pub icon: Option<Vec<u8>>,
}

/// Finds the package root of the dump folder `dir` and reads its manifest.
///
/// The package root is `dir` itself, its `Mount` subfolder, or another direct
/// subfolder, whichever first holds a manifest that parses.
///
/// # Errors
/// Fails with [`X1zError::NotADump`] when no candidate holds a manifest, with
/// [`X1zError::SeveralPackages`] when `dir` is a folder of packages, and with
/// the first error when none of the manifests can be read.
pub(crate) fn inspect(dir: &Path) -> X1zResult<Dump> {
    if !dir.is_dir() {
        return Err(X1zError::NotADump(dir.to_path_buf()));
    }
    let mut first_error = None;
    let subfolders = subfolders(dir)?;
    let candidates = std::iter::once("").chain(subfolders.iter().map(String::as_str));
    for package_root in candidates {
        let files = match manifest_files(&dir.join(package_root)) {
            Ok(files) => files,
            Err(err) => {
                first_error.get_or_insert(X1zError::from(err));
                continue;
            }
        };
        for path in files {
            match read_manifest(&path) {
                Ok((manifest, bytes)) => {
                    if !package_root.is_empty()
                        && !package_root.eq_ignore_ascii_case(MOUNT_DIR)
                        && subfolders
                            .iter()
                            .any(|other| other != package_root && has_manifest(&dir.join(other)))
                    {
                        return Err(X1zError::SeveralPackages(dir.to_path_buf()));
                    }
                    return Ok(describe(dir, package_root, manifest, bytes));
                }
                Err(err) => {
                    first_error.get_or_insert(err);
                }
            }
        }
    }
    Err(first_error.unwrap_or_else(|| X1zError::NotADump(dir.to_path_buf())))
}

/// Whether `dir` itself holds a package manifest. Only names are read.
pub(crate) fn has_manifest(dir: &Path) -> bool {
    manifest_files(dir).is_ok_and(|files| !files.is_empty())
}

/// Whether a direct subfolder of `dir` holds a package manifest. Only names
/// are read.
pub(crate) fn subfolder_has_manifest(dir: &Path) -> bool {
    subfolders(dir).is_ok_and(|names| names.iter().any(|name| has_manifest(&dir.join(name))))
}

/// The direct subfolders of `dir`: `Mount` first, then the others by name.
/// Links and names that are not UTF-8 are left out.
fn subfolders(dir: &Path) -> std::io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir()
            && let Ok(name) = entry.file_name().into_string()
        {
            names.push(name);
        }
    }
    names.sort_by_cached_key(|name| (!name.eq_ignore_ascii_case(MOUNT_DIR), name.clone()));
    Ok(names)
}

/// The manifest files directly in `dir`, the preferred one first.
fn manifest_files(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let rank = MANIFEST_NAMES
            .iter()
            .position(|manifest| name.eq_ignore_ascii_case(manifest));
        if let Some(rank) = rank
            && entry.file_type()?.is_file()
        {
            found.push((rank, entry.path()));
        }
    }
    found.sort();
    Ok(found.into_iter().map(|(_, path)| path).collect())
}

fn read_manifest(path: &Path) -> X1zResult<(Manifest, Vec<u8>)> {
    let bytes = read_at_most(path, MAX_MANIFEST_BYTES)?
        .ok_or_else(|| X1zError::Manifest("it is larger than 16 MiB".to_string()))?;
    Ok((manifest::parse(&bytes)?, bytes))
}

/// The contents of the file at `path`, or `None` when it is over `limit`.
fn read_at_most(path: &Path, limit: u64) -> std::io::Result<Option<Vec<u8>>> {
    let mut data = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut data)?;
    Ok((data.len() as u64 <= limit).then_some(data))
}

fn describe(dir: &Path, package_root: &str, manifest: Manifest, manifest_bytes: Vec<u8>) -> Dump {
    let root = dir.join(package_root);
    let kind = if manifest.is_content_package {
        PackageKind::Dlc
    } else {
        PackageKind::Base
    };
    let executable_name = manifest.executable.rsplit(['/', '\\']).next();
    let platform = if manifest.is_gdk {
        Platform::Gdk
    } else if executable_name.is_some_and(|name| name.eq_ignore_ascii_case("Emu.exe"))
        || find_file(&root, "LaunchArguments.txt").is_some()
    {
        Platform::X360Bc
    } else {
        Platform::Era
    };

    let (resource_id, publisher_id) = full_name_ids(dir, package_root).unwrap_or_else(|| {
        (
            manifest.resource_id.clone(),
            publisher_id(&manifest.publisher),
        )
    });
    let [major, minor, build, revision] = manifest.version;
    let arch = if manifest.arch.is_empty() {
        "neutral".to_string()
    } else {
        manifest.arch.to_ascii_lowercase()
    };
    let package_full_name = format!(
        "{}_{major}.{minor}.{build}.{revision}_{arch}_{resource_id}_{publisher_id}",
        manifest.identity_name
    );

    let executable = match kind {
        PackageKind::Base => executable_path(&root, package_root, &manifest.executable),
        _ => String::new(),
    };
    let display_name = if manifest.display_name.is_empty()
        || manifest::is_resource_reference(&manifest.display_name)
    {
        manifest.identity_name.clone()
    } else {
        manifest.display_name.clone()
    };
    let icon = read_icon(&root, manifest.logo.as_deref());
    Dump {
        manifest,
        manifest_bytes,
        kind,
        platform,
        package_full_name,
        publisher_id,
        executable,
        display_name,
        icon,
    }
}

/// The resource id and publisher id from the first folder name that is a
/// package full name: that of the package root, then that of the dump.
fn full_name_ids(dir: &Path, package_root: &str) -> Option<(String, String)> {
    // `.` and `..` have no name of their own.
    let dump_name = match dir.file_name() {
        Some(name) => Some(name.to_os_string()),
        None => dir
            .canonicalize()
            .ok()
            .and_then(|dir| dir.file_name().map(|name| name.to_os_string())),
    };
    split_full_name(package_root)
        .or_else(|| split_full_name(dump_name.as_ref()?.to_str()?))
        .map(|(resource_id, publisher_id)| (resource_id.to_string(), publisher_id.to_string()))
}

/// The resource id and publisher id of the package full name
/// `<name>_<version>_<arch>_<resource id>_<publisher id>`, or `None` for any
/// other text. Only the name can hold a `_`.
fn split_full_name(full_name: &str) -> Option<(&str, &str)> {
    let mut parts = full_name.rsplitn(5, '_');
    let publisher_id = parts.next()?;
    let resource_id = parts.next()?;
    let arch = parts.next()?;
    let version = parts.next()?;
    let name = parts.next()?;

    let alphanumeric = |text: &str| text.bytes().all(|byte| byte.is_ascii_alphanumeric());
    let valid = !name.is_empty()
        && version.split('.').count() == 4
        && manifest::parse_version(version).is_some()
        && !arch.is_empty()
        && alphanumeric(arch)
        && alphanumeric(resource_id)
        && publisher_id.len() == 13
        && publisher_id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte.is_ascii_lowercase());
    valid.then_some((resource_id, publisher_id))
}

/// The id Windows derives from a publisher name: the first 64 bits of a
/// SHA-256 and one zero bit, as 13 base32 digits.
fn publisher_id(publisher: &str) -> String {
    const DIGITS: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
    let utf16: Vec<u8> = publisher
        .encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    let digest = Sha256::digest(&utf16);
    let hash = digest[..8]
        .iter()
        .fold(0u128, |hash, byte| (hash << 8) | u128::from(*byte));
    let bits = hash << 1;
    (0..13)
        .rev()
        .map(|digit| char::from(DIGITS[((bits >> (5 * digit)) & 31) as usize]))
        .collect()
}

/// The manifest's executable `path`, `/`-joined from the dump folder. A
/// component that is on disk gets its spelling there. Empty when the path
/// does not stay in the package root.
fn executable_path(root: &Path, package_root: &str, path: &str) -> String {
    let Some(parts) = relative_parts(path) else {
        return String::new();
    };
    let found = locate(root, &parts);
    let missing = &parts[found.len()..];
    let mut spelled: Vec<String> = Vec::new();
    if !package_root.is_empty() {
        spelled.push(package_root.to_string());
    }
    spelled.extend(
        found
            .iter()
            .map(|entry| entry.file_name().to_string_lossy().into_owned()),
    );
    spelled.extend(missing.iter().map(|part| part.to_string()));
    spelled.join("/")
}

/// The store logo of the package at `root`: the manifest's, else a
/// `StoreLogo.png`. Files that are no PNG or over [`MAX_ICON_BYTES`] do not
/// count.
fn read_icon(root: &Path, logo: Option<&str>) -> Option<Vec<u8>> {
    logo.into_iter()
        .chain(["StoreLogo.png"])
        .filter_map(|path| find_file(root, path))
        .filter_map(|path| read_at_most(&path, MAX_ICON_BYTES).ok().flatten())
        .find(|data| data.starts_with(PNG_MAGIC))
}

/// The regular file that the manifest path `path` names under `root`, in any
/// case and without following a link.
fn find_file(root: &Path, path: &str) -> Option<PathBuf> {
    let parts = relative_parts(path)?;
    let found = locate(root, &parts);
    let file = found.last()?;
    let is_file = found.len() == parts.len() && file.file_type().is_ok_and(|kind| kind.is_file());
    is_file.then(|| file.path())
}

/// The components of a manifest path, or `None` when it is empty, absolute,
/// or holds a `..`.
fn relative_parts(path: &str) -> Option<Vec<&str>> {
    // A colon is a drive letter or a stream name.
    if path.starts_with(['/', '\\']) || path.contains(':') {
        return None;
    }
    let parts: Vec<&str> = path
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    let safe = !parts.is_empty() && parts.iter().all(|part| is_safe_dirent_name(part));
    safe.then_some(parts)
}

/// Follows `parts` down from `root` and returns the entries that exist, up to
/// the first missing one.
fn locate(root: &Path, parts: &[&str]) -> Vec<DirEntry> {
    let mut found: Vec<DirEntry> = Vec::new();
    for part in parts {
        let folder = found
            .last()
            .map_or_else(|| root.to_path_buf(), DirEntry::path);
        let Some(entry) = find_entry(&folder, part) else {
            break;
        };
        found.push(entry);
    }
    found
}

/// The entry of `dir` called `name`, preferring the exact spelling over
/// another case. A link does not count.
fn find_entry(dir: &Path, name: &str) -> Option<DirEntry> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|entry| {
            entry.file_name().eq_ignore_ascii_case(name)
                && entry.file_type().is_ok_and(|kind| !kind.is_symlink())
        })
        .min_by_key(|entry| {
            let found = entry.file_name();
            (found != name, found)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const PUBLISHER_ID: &str = "zjr0dfhgjwvde";
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nstore logo";

    fn package(body: &str) -> String {
        format!(
            r#"<Package><Identity Name="Contoso_Racer" Publisher="CN=Publisher" Version="1.0.0.20" ProcessorArchitecture="X64" ResourceId="eu"/>{body}</Package>"#
        )
    }

    fn application(executable: &str) -> String {
        package(&format!(
            r#"<Applications><Application Executable="{executable}"/></Applications>"#
        ))
    }

    fn with_logo(logo: &str) -> String {
        package(&format!("<Properties><Logo>{logo}</Logo></Properties>"))
    }

    fn game(name: &str) -> String {
        format!(
            r#"<Game><Identity Name="{name}" Publisher="CN=Publisher" Version="1.0.0.0"/></Game>"#
        )
    }

    /// Writes `data` to `path` under `root`, with its parent folders.
    fn put(root: &Path, path: &str, data: impl AsRef<[u8]>) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }

    #[test]
    fn the_folder_itself_is_the_first_package_root() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "Mount/AppxManifest.xml", package(""));
        put(dir.path(), "appxmanifest.XML", application("Racer.exe"));
        let dump = inspect(dir.path()).unwrap();
        assert_eq!(dump.executable, "Racer.exe");
        assert_eq!(dump.manifest_bytes, application("Racer.exe").as_bytes());
    }

    #[test]
    fn a_mount_folder_comes_before_the_other_subfolders() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "A/AppxManifest.xml", application("A.exe"));
        put(
            dir.path(),
            "mount/AppxManifest.xml",
            application("Racer.exe"),
        );
        let executable = || inspect(dir.path()).map(|dump| dump.executable);
        assert_eq!(executable().unwrap(), "mount/Racer.exe");
        fs::remove_dir_all(dir.path().join("mount")).unwrap();
        assert_eq!(executable().unwrap(), "A/A.exe");
    }

    #[test]
    fn a_folder_of_several_packages_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "A/AppxManifest.xml", package(""));
        put(dir.path(), "B/AppxManifest.xml", package(""));
        let result = inspect(dir.path());
        assert!(matches!(result, Err(X1zError::SeveralPackages(_))));
    }

    #[test]
    fn a_game_config_is_preferred_until_it_fails_to_parse() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "AppxManifest.xml", package(""));
        put(dir.path(), "MicrosoftGame.Config", game("Kart"));
        let dump = inspect(dir.path()).unwrap();
        assert_eq!(dump.platform, Platform::Gdk);
        assert_eq!(dump.manifest.identity_name, "Kart");
        put(dir.path(), "MicrosoftGame.Config", "<Game>");
        let dump = inspect(dir.path()).unwrap();
        assert_eq!(dump.platform, Platform::Era);
    }

    #[test]
    fn a_folder_without_a_manifest_is_no_dump() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "Mount/Racer.exe", "MZ");
        put(dir.path(), "a/b/AppxManifest.xml", package(""));
        fs::create_dir(dir.path().join("AppxManifest.xml")).unwrap();
        for path in [
            dir.path().to_path_buf(),
            dir.path().join("Mount/Racer.exe"),
            dir.path().join("missing"),
        ] {
            let err = inspect(&path).unwrap_err();
            assert!(
                matches!(&err, X1zError::NotADump(named) if *named == path),
                "{err}"
            );
        }
    }

    #[test]
    fn a_manifest_that_does_not_parse_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "Mount/AppxManifest.xml", "<Package>");
        let err = inspect(dir.path()).unwrap_err();
        assert!(!matches!(err, X1zError::NotADump(_)), "{err}");
    }

    #[test]
    fn an_oversized_manifest_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut xml = package("");
        xml.push_str(&" ".repeat(MAX_MANIFEST_BYTES as usize));
        put(dir.path(), "AppxManifest.xml", xml);
        assert!(inspect(dir.path()).is_err());
    }

    #[test]
    fn manifest_checks_tell_the_folder_from_its_subfolders() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "Game/Mount/microsoftgame.config", game("Kart"));
        let game = dir.path().join("Game");
        let mount = game.join("Mount");
        assert!(has_manifest(&mount) && !subfolder_has_manifest(&mount));
        assert!(!has_manifest(&game) && subfolder_has_manifest(&game));
        assert!(!has_manifest(dir.path()) && !subfolder_has_manifest(dir.path()));
    }

    #[test]
    fn a_content_package_is_dlc_without_an_executable() {
        let dir = tempfile::tempdir().unwrap();
        let body = r#"<Properties><ContentPackage>true</ContentPackage></Properties>
            <Applications><Application Executable="Racer.exe"/></Applications>"#;
        put(dir.path(), "AppxManifest.xml", package(body));
        let dump = inspect(dir.path()).unwrap();
        assert_eq!(dump.kind, PackageKind::Dlc);
        assert_eq!(dump.executable, "");
    }

    #[test]
    fn back_compat_titles_are_told_by_emulator_or_launch_arguments() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "AppxManifest.xml", application(r"Bin\emu.EXE"));
        let dump = inspect(dir.path()).unwrap();
        assert_eq!(dump.platform, Platform::X360Bc);
        assert_eq!(dump.kind, PackageKind::Base);

        put(dir.path(), "AppxManifest.xml", application("NotEmu.exe"));
        assert_eq!(inspect(dir.path()).unwrap().platform, Platform::Era);
        put(dir.path(), "launcharguments.txt", "");
        assert_eq!(inspect(dir.path()).unwrap().platform, Platform::X360Bc);
    }

    #[test]
    fn the_full_name_takes_its_ids_from_a_folder_name() {
        let dir = tempfile::tempdir().unwrap();
        let named = "Contoso.Racer_9.9.9.9_neutral__q7m2x9k4p1v8r";
        let full_name = |path: &Path| inspect(path).unwrap().package_full_name;

        put(dir.path(), "plain/Mount/AppxManifest.xml", package(""));
        assert_eq!(
            full_name(&dir.path().join("plain")),
            format!("Contoso_Racer_1.0.0.20_x64_eu_{PUBLISHER_ID}")
        );
        let from_folder = "Contoso_Racer_1.0.0.20_x64__q7m2x9k4p1v8r";
        for dump in ["plain", named] {
            for root in ["Mount", named] {
                if (dump, root) == ("plain", "Mount") {
                    continue;
                }
                let dir = tempfile::tempdir().unwrap();
                put(
                    dir.path(),
                    &format!("{dump}/{root}/AppxManifest.xml"),
                    package(""),
                );
                assert_eq!(full_name(&dir.path().join(dump)), from_folder);
            }
        }
    }

    #[test]
    fn only_a_package_full_name_splits() {
        assert_eq!(
            split_full_name("A_B.C_1.2.3.4_x64_res_zjr0dfhgjwvde"),
            Some(("res", PUBLISHER_ID))
        );
        for name in [
            "Mount",
            "_1.2.3.4_x64__zjr0dfhgjwvde",
            "1.2.3.4_x64__zjr0dfhgjwvde",
            "A_1.2.3_x64__zjr0dfhgjwvde",
            "A_1.2.3.65536_x64__zjr0dfhgjwvde",
            "A_1.2.3.4___zjr0dfhgjwvde",
            "A_1.2.3.4_x64_a.b_zjr0dfhgjwvde",
            "A_1.2.3.4_x64__zjr0dfhgjwvd",
            "A_1.2.3.4_x64__ZJR0DFHGJWVDE",
        ] {
            assert_eq!(split_full_name(name), None, "{name}");
        }
    }

    #[test]
    fn a_publisher_has_its_windows_id() {
        assert_eq!(publisher_id("CN=Publisher"), PUBLISHER_ID);
    }

    #[test]
    fn an_architecture_is_neutral_when_the_manifest_names_none() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "MicrosoftGame.Config", game("Kart"));
        assert_eq!(
            inspect(dir.path()).unwrap().package_full_name,
            format!("Kart_1.0.0.0_neutral__{PUBLISHER_ID}")
        );
    }

    #[test]
    fn a_resource_reference_or_empty_title_shows_the_identity_name() {
        let dir = tempfile::tempdir().unwrap();
        for (title, shown) in [
            ("Contoso Racer", "Contoso Racer"),
            ("MS-Resource:AppName", "Contoso_Racer"),
            ("", "Contoso_Racer"),
        ] {
            let body = format!("<Properties><DisplayName>{title}</DisplayName></Properties>");
            put(dir.path(), "AppxManifest.xml", package(&body));
            assert_eq!(inspect(dir.path()).unwrap().display_name, shown);
        }
    }

    #[test]
    fn the_executable_gets_its_on_disk_spelling() {
        let dir = tempfile::tempdir().unwrap();
        let executable = |path: &str| {
            put(dir.path(), "Mount/AppxManifest.xml", application(path));
            inspect(dir.path()).unwrap().executable
        };
        assert_eq!(executable(r"bin\RACER.exe"), "Mount/bin/RACER.exe");
        put(dir.path(), "Mount/Bin/Racer.exe", "MZ");
        assert_eq!(executable(r"bin\RACER.exe"), "Mount/Bin/Racer.exe");
        assert_eq!(executable(r"bin\other.exe"), "Mount/Bin/other.exe");
        for outside in [r"..\Racer.exe", r"\Racer.exe", r"C:\Racer.exe", ""] {
            assert_eq!(executable(outside), "", "{outside:?}");
        }
    }

    #[test]
    fn the_icon_is_the_manifest_logo_then_the_store_logo() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let icon = || inspect(root).unwrap().icon;
        put(root, "AppxManifest.xml", with_logo(r"Assets\Logo.png"));
        assert_eq!(icon(), None);
        put(root, "storelogo.PNG", PNG);
        assert_eq!(icon().as_deref(), Some(PNG));

        let logo = [PNG, b" from the manifest"].concat();
        put(root, "assets/logo.png", &logo);
        assert_eq!(icon(), Some(logo));
        put(root, "assets/logo.png", b"\xFF\xD8\xFF no PNG");
        assert_eq!(icon().as_deref(), Some(PNG));
        let mut large = PNG.to_vec();
        large.resize(MAX_ICON_BYTES as usize + 1, 0);
        put(root, "assets/logo.png", large);
        assert_eq!(icon().as_deref(), Some(PNG));
    }

    #[test]
    fn a_logo_outside_the_package_root_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "secret.png", PNG);
        let absolute = dir.path().join("secret.png").display().to_string();
        for logo in [r"..\secret.png", "Assets/../../secret.png", &absolute] {
            put(dir.path(), "dump/AppxManifest.xml", with_logo(logo));
            let dump = inspect(&dir.path().join("dump")).unwrap();
            assert_eq!(dump.icon, None, "{logo}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "outside/logo.png", PNG);
        put(dir.path(), "outside/AppxManifest.xml", package(""));
        let dump = dir.path().join("dump");
        put(&dump, "AppxManifest.xml", with_logo("Assets/logo.png"));
        symlink(dir.path().join("outside"), dump.join("Assets")).unwrap();
        symlink(
            dir.path().join("outside/logo.png"),
            dump.join("StoreLogo.png"),
        )
        .unwrap();
        assert_eq!(inspect(&dump).unwrap().icon, None);

        fs::remove_file(dump.join("AppxManifest.xml")).unwrap();
        assert!(matches!(inspect(&dump), Err(X1zError::NotADump(_))));
    }
}
