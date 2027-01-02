//! PS5 game folders, the unpacked files of a game, and the ZArchive of one.
//! Every file and folder is packed as it is.

use std::fs::File;
use std::io::{self, BufReader, BufWriter};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use tokio::task;

use super::error::{Ps5Error, Ps5Result};
use super::pkg::{Ps5PkgInfo, Ps5Source, fill_metadata, parse_param};

use crate::info::Image;
use crate::sony::ps4::cnt::{MAX_IMAGE_BYTES, MAX_JSON_BYTES};
use crate::sony::ps4::is_title_folder;
use crate::util::fs::{file_len, find_matching_folders, read_capped};
use crate::util::{CancelToken, ProgressReporter, run_scratch_write};
use crate::zar::{ZarReader, ZarResult, ZarVerifyResult, dir_bytes, pack_dir};

/// The main executable. It can take hundreds of megabytes, so a check only
/// looks for the file.
const EBOOT_BIN: &str = "eboot.bin";
const PARAM_JSON: &str = "sce_sys/param.json";
const ICON0_PNG: &str = "sce_sys/icon0.png";
const PIC0_PNG: &str = "sce_sys/pic0.png";

/// Whether `path` is a PS5 game folder: it holds the `eboot.bin` and the
/// `sce_sys/param.json` of a game. A PS4 title can hold both beside its
/// `param.sfo`, and it is no PS5 game.
pub fn is_game_folder(path: &Path) -> bool {
    folder_param(path).is_some() && !is_title_folder(path)
}

/// Whether `path` is a ZArchive of a PS5 game folder. The archive of a PS4
/// title can hold the same files, so rule that out first.
pub fn is_game_zar(path: &Path) -> bool {
    open_zar(path).is_ok_and(|mut zar| zar_param(&mut zar).is_some())
}

/// Every game folder below `root`, up to `max_depth` levels deep, sorted by
/// path. A found folder is not searched for more, and links are not
/// followed.
///
/// # Errors
/// Fails when a folder cannot be listed or the search is cancelled.
pub fn find_game_folders(
    root: &Path,
    max_depth: Option<usize>,
    cancel: &CancelToken,
) -> io::Result<Vec<PathBuf>> {
    find_matching_folders(root, max_depth, cancel, is_game_folder)
}

/// Packs the game folder at `input` into a ZArchive at `output`, with the
/// folder's files at the archive root. On cancel the partial archive is
/// removed.
///
/// # Errors
/// Returns [`Ps5Error::NotGameFolder`] if `input` is not a game folder, and
/// an error if it holds a link or if a read or write fails.
pub async fn to_zar(
    input: &Path,
    output: &Path,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Ps5Result<()> {
    let input = input.to_path_buf();
    let total = task::spawn_blocking({
        let input = input.clone();
        move || {
            if !is_game_folder(&input) {
                return Err(Ps5Error::NotGameFolder(input));
            }
            Ok(dir_bytes(&input)?)
        }
    })
    .await??;
    progress.start(total, "Packing PS5 ZArchive");

    run_scratch_write(
        output,
        true,
        progress,
        &cancel,
        move |file, bytes_done, cancel| {
            let writer = BufWriter::with_capacity(4 * 1024 * 1024, file);
            pack_dir(&input, writer, &bytes_done, &cancel)?;
            Ok(())
        },
    )
    .await
}

/// Extract the ZArchive at `input` into `output_dir`. See
/// [`crate::zar::extract_zar`].
///
/// # Errors
/// The errors of [`crate::zar::extract_zar`].
pub async fn extract_zar(
    input: &Path,
    output_dir: &Path,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Ps5Result<()> {
    let label = "Extracting PS5 ZArchive";
    crate::zar::extract_zar(input, output_dir, label, progress, cancel).await?;
    Ok(())
}

/// Check the ZArchive at `input` against its stored SHA-256 and decode every
/// block.
///
/// # Errors
/// The errors of [`crate::zar::verify_zar`].
pub async fn verify_zar(
    input: &Path,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Ps5Result<ZarVerifyResult> {
    let label = "Verifying PS5 ZArchive";
    Ok(crate::zar::verify_zar(input, label, progress, cancel).await?)
}

/// Reads the metadata of a PS5 game folder, or of a ZArchive of one.
///
/// # Errors
/// Returns [`Ps5Error::NotGameFolder`] if `path` holds no PS5 game, and an
/// error if it cannot be read.
pub fn read_folder_info(path: &Path) -> Ps5Result<Ps5PkgInfo> {
    let images = [ICON0_PNG, PIC0_PNG];
    let (source, size, param, images) = if path.is_dir() {
        let images = images.map(|name| folder_file(path, name, MAX_IMAGE_BYTES));
        let size = dir_bytes(path)?;
        (Ps5Source::Folder, size, folder_param(path), images)
    } else {
        let mut zar = open_zar(path)?;
        let images = images.map(|name| zar.read_small_file(name, MAX_IMAGE_BYTES));
        let size = file_len(path);
        (Ps5Source::Zar, size, zar_param(&mut zar), images)
    };
    let param = param.ok_or_else(|| Ps5Error::NotGameFolder(path.to_path_buf()))?;
    let [icon, background] = images.map(|png| Image::from_png(png?));
    let mut info = Ps5PkgInfo {
        source,
        icon,
        background,
        package_size: size,
        file_size: size,
        ..Default::default()
    };
    fill_metadata(&mut info, Some(&param));
    Ok(info)
}

/// The `param.json` of the game in the folder `root`, or `None` when it
/// holds no game.
fn folder_param(root: &Path) -> Option<Map<String, Value>> {
    let eboot = std::fs::symlink_metadata(root.join(EBOOT_BIN)).ok()?;
    if !eboot.is_file() {
        return None;
    }
    parse_param(&folder_file(root, PARAM_JSON, MAX_JSON_BYTES)?)
}

/// [`folder_param`] for a ZArchive.
fn zar_param(zar: &mut ZarReader<BufReader<File>>) -> Option<Map<String, Value>> {
    let eboot = zar.entry(zar.lookup(EBOOT_BIN).ok()?).ok()?;
    if !eboot.is_file() {
        return None;
    }
    parse_param(&zar.read_small_file(PARAM_JSON, MAX_JSON_BYTES)?)
}

/// Reads the file `name` of a game folder when it is at most `max` bytes.
fn folder_file(root: &Path, name: &str, max: u64) -> Option<Vec<u8>> {
    read_capped(&root.join(name), max).ok().flatten()
}

fn open_zar(path: &Path) -> ZarResult<ZarReader<BufReader<File>>> {
    ZarReader::open(BufReader::new(File::open(path)?))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::atomic::AtomicU64;

    use super::*;
    use crate::info::ContentKind;
    use crate::sony::ps5::pkg::tests::png;
    use crate::util::NoProgress;

    const FILES: [&str; 4] = [EBOOT_BIN, PARAM_JSON, ICON0_PNG, PIC0_PNG];

    const PARAM: &str = r#"{
        "applicationCategoryType": 0,
        "localizedParameters": {
            "defaultLanguage": "en-US",
            "en-US": { "titleName": "Synthetic Game" }
        },
        "titleId": "PPSA00001"
    }"#;

    /// Writes a game folder with [`FILES`] and the empty folder `sce_module`.
    pub(crate) fn write_game_folder(root: &Path) {
        for sub in ["sce_sys", "sce_module"] {
            std::fs::create_dir_all(root.join(sub)).unwrap();
        }
        let (icon, background) = (png(512, 512), png(3840, 2160));
        let contents: [&[u8]; 4] = [&[7; 70_000], PARAM.as_bytes(), &icon, &background];
        for (name, data) in FILES.iter().zip(contents) {
            std::fs::write(root.join(name), data).unwrap();
        }
    }

    async fn pack(input: &Path, output: &Path) -> Ps5Result<()> {
        to_zar(input, output, &NoProgress, CancelToken::new()).await
    }

    /// The info of a game folder whose `param.json` is `param`.
    fn info_with_param(param: &str) -> Ps5PkgInfo {
        let game = tempfile::tempdir().unwrap();
        write_game_folder(game.path());
        std::fs::write(game.path().join(PARAM_JSON), param).unwrap();
        read_folder_info(game.path()).unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_archive_verifies_reads_like_its_folder_and_extracts_back() {
        let work = tempfile::tempdir().unwrap();
        let game = work.path().join("game");
        write_game_folder(&game);
        let zar = work.path().join("game.zar");
        pack(&game, &zar).await.unwrap();
        let verified = verify_zar(&zar, &NoProgress, CancelToken::new()).await;
        assert!(verified.unwrap().ok());

        assert!(is_game_folder(&game) && is_game_zar(&zar));
        for (path, source, size) in [
            (&game, Ps5Source::Folder, dir_bytes(&game).unwrap()),
            (&zar, Ps5Source::Zar, file_len(&zar)),
        ] {
            let info = read_folder_info(path).unwrap();
            assert_eq!(info.source, source);
            assert_eq!((info.package_size, info.file_size), (size, size));
            assert_eq!(info.title.as_deref(), Some("Synthetic Game"));
            assert_eq!(info.title_id.as_deref(), Some("PPSA00001"));
            assert_eq!(info.content_kind, Some(ContentKind::Game));
            assert_eq!(info.icon.unwrap().width, 512);
            assert_eq!(info.background.unwrap().width, 3840);
        }

        let out = work.path().join("out");
        extract_zar(&zar, &out, &NoProgress, CancelToken::new())
            .await
            .unwrap();
        assert!(out.join("sce_module").is_dir());
        assert_eq!(dir_bytes(&out).unwrap(), dir_bytes(&game).unwrap());
        for file in FILES {
            let read = |root: &Path| std::fs::read(root.join(file)).unwrap();
            assert!(read(&out) == read(&game), "{file}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn rejects_a_folder_that_is_not_a_ps5_game() {
        let work = tempfile::tempdir().unwrap();
        let mut inputs = Vec::new();
        let mut game_without = |file: &str| {
            let root = work.path().join(format!("game {}", inputs.len()));
            write_game_folder(&root);
            std::fs::remove_file(root.join(file)).unwrap();
            inputs.push(root.clone());
            root
        };
        game_without(EBOOT_BIN);
        game_without(PARAM_JSON);
        std::fs::create_dir(game_without(EBOOT_BIN).join(EBOOT_BIN)).unwrap();
        for param in ["[]", "not json"] {
            std::fs::write(game_without(PARAM_JSON).join(PARAM_JSON), param).unwrap();
        }

        let zar = work.path().join("out.zar");
        let other = work.path().join("other.zar");
        for input in &inputs {
            let result = pack(input, &zar).await;
            assert!(
                matches!(result, Err(Ps5Error::NotGameFolder(_))),
                "{input:?}"
            );
            assert!(!zar.exists(), "{input:?}");

            let file = File::create(&other).unwrap();
            pack_dir(input, file, &AtomicU64::new(0), &CancelToken::new()).unwrap();
            assert!(!is_game_zar(&other), "{input:?}");
        }
    }

    #[test]
    fn param_json_may_start_with_a_byte_order_mark() {
        let info = info_with_param(&format!("\u{feff}{PARAM}"));
        assert_eq!(info.title.as_deref(), Some("Synthetic Game"));
    }

    #[test]
    fn a_game_dumped_with_its_patch_is_still_a_game() {
        let param = r#"{"applicationCategoryType":0,"targetContentVersion":"01.001.000"}"#;
        let info = info_with_param(param);
        assert_eq!(info.target_content_version.as_deref(), Some("01.001.000"));
        assert_eq!(info.content_kind, Some(ContentKind::Game));
    }

    #[test]
    fn a_tree_is_searched_to_its_depth_and_not_inside_a_game() {
        let work = tempfile::tempdir().unwrap();
        let root = work.path().join("games");
        for game in ["a", "a/data/copy", "more/b", "ps4"] {
            write_game_folder(&root.join(game));
        }
        crate::sony::ps4::tests::write_title_folder(&root.join("ps4"), "gd");
        std::fs::create_dir(root.join("other")).unwrap();

        let find = |max_depth| find_game_folders(&root, max_depth, &CancelToken::new()).unwrap();
        assert_eq!(find(None), [root.join("a"), root.join("more/b")]);
        assert_eq!(find(Some(1)), [root.join("a")]);
    }
}
