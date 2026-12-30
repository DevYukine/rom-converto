//! PS3 disc folders, the unpacked files of a disc, and the ZArchive of one.
//! Every file and folder is packed as it is: a game may install packages
//! from `PKGDIR`, `INSDIR` and `PS3_EXTRA`.

use std::fs::File;
use std::io::{self, BufReader, BufWriter};
use std::path::{Path, PathBuf};

use tokio::task;

use super::error::{Ps3Error, Ps3Result};
use super::fs::{
    DISC_SFB, ICON0_PNG, MAX_FILE_BYTES, MAX_ROOT_ENTRIES, PARAM_SFO, PIC1_PNG, PS3_GAME,
    PlainFiles,
};
use super::info::{Ps3Info, Ps3Source, fill_metadata};
use super::sfb::Sfb;

use crate::util::fs::{file_len, is_os_junk_dir, read_capped};
use crate::util::sfo::Sfo;
use crate::util::{CancelToken, Cancelled, ProgressReporter, run_scratch_write};
use crate::zar::{ZarReader, ZarResult, ZarVerifyResult, dir_bytes, pack_dir};

/// Whether `path` is a PS3 disc folder: its root holds the `PS3_DISC.SFB`
/// and `PS3_GAME/PARAM.SFO` of a disc.
pub fn is_disc_folder(path: &Path) -> bool {
    holds_disc(|name| folder_file(path, name))
}

/// Whether `path` is a ZArchive of a PS3 disc folder.
pub fn is_disc_zar(path: &Path) -> bool {
    open_zar(path).is_ok_and(|mut zar| holds_disc(|name| zar_file(&mut zar, name)))
}

/// Every disc folder below `root`, up to `max_depth` levels deep, sorted by
/// path. A found folder is not searched for more, and links are not
/// followed.
///
/// # Errors
/// Fails when a folder cannot be listed or the search is cancelled.
pub fn find_disc_folders(
    root: &Path,
    max_depth: Option<usize>,
    cancel: &CancelToken,
) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 1usize)];
    while let Some((current, depth)) = stack.pop() {
        for entry in std::fs::read_dir(&current)? {
            if cancel.is_cancelled() {
                return Err(io::Error::new(io::ErrorKind::Interrupted, Cancelled));
            }
            let entry = entry?;
            let junk = entry.file_name().to_str().is_some_and(is_os_junk_dir);
            if junk || !entry.file_type()?.is_dir() {
                continue;
            }
            let path = entry.path();
            if is_disc_folder(&path) {
                found.push(path);
            } else if max_depth.is_none_or(|limit| depth < limit) {
                stack.push((path, depth + 1));
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Packs the disc folder at `input` into a ZArchive at `output`, with the
/// folder's files at the archive root. On cancel the partial archive is
/// removed.
///
/// # Errors
/// Returns [`Ps3Error::NotDiscFolder`] if `input` is not a disc folder, and
/// an error if it holds a link or if a read or write fails.
pub async fn to_zar(
    input: &Path,
    output: &Path,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Ps3Result<()> {
    let input = input.to_path_buf();
    let total = task::spawn_blocking({
        let input = input.clone();
        move || {
            if !is_disc_folder(&input) {
                return Err(Ps3Error::NotDiscFolder(input));
            }
            Ok(dir_bytes(&input)?)
        }
    })
    .await??;
    progress.start(total, "Packing PS3 ZArchive");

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
) -> Ps3Result<()> {
    let label = "Extracting PS3 ZArchive";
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
) -> Ps3Result<ZarVerifyResult> {
    let label = "Verifying PS3 ZArchive";
    Ok(crate::zar::verify_zar(input, label, progress, cancel).await?)
}

/// Reads the metadata of a PS3 disc folder, or of a ZArchive of one.
///
/// # Errors
/// Returns [`Ps3Error::NotDiscFolder`] if `path` holds no PS3 disc, and an
/// error if it cannot be read.
pub fn read_folder_info(path: &Path) -> Ps3Result<Ps3Info> {
    let (source, size_bytes, files) = if path.is_dir() {
        let files = plain_files(folder_root(path)?, |name| folder_file(path, name));
        (Ps3Source::Folder, dir_bytes(path)?, files)
    } else {
        let mut zar = open_zar(path)?;
        let files = plain_files(zar_root(&zar)?, |name| zar_file(&mut zar, name));
        (Ps3Source::Zar, file_len(path), files)
    };
    if files.disc_sfb.is_none() || files.param_sfo.is_none() {
        return Err(Ps3Error::NotDiscFolder(path.to_path_buf()));
    }
    let mut info = Ps3Info {
        source,
        size_bytes,
        ..Default::default()
    };
    fill_metadata(&mut info, files);
    Ok(info)
}

/// Whether the files `read` returns are those of a disc. An emulator boots
/// none whose `PS3_DISC.SFB` lacks its header.
fn holds_disc(mut read: impl FnMut(&str) -> Option<Vec<u8>>) -> bool {
    read(DISC_SFB).is_some_and(|sfb| Sfb::parse(&sfb).is_ok())
        && read(&in_game(PARAM_SFO)).is_some_and(|sfo| Sfo::parse(&sfo).is_ok())
}

fn plain_files(
    root_entries: Vec<(String, u32, bool)>,
    mut read: impl FnMut(&str) -> Option<Vec<u8>>,
) -> PlainFiles {
    PlainFiles {
        disc_sfb: read(DISC_SFB),
        param_sfo: read(&in_game(PARAM_SFO)),
        icon0: read(&in_game(ICON0_PNG)),
        pic1: read(&in_game(PIC1_PNG)),
        root_entries,
    }
}

fn in_game(name: &str) -> String {
    format!("{PS3_GAME}/{name}")
}

fn folder_file(root: &Path, name: &str) -> Option<Vec<u8>> {
    read_capped(&root.join(name), MAX_FILE_BYTES.into())
        .ok()
        .flatten()
}

fn open_zar(path: &Path) -> ZarResult<ZarReader<BufReader<File>>> {
    ZarReader::open(BufReader::new(File::open(path)?))
}

fn zar_file(zar: &mut ZarReader<BufReader<File>>, name: &str) -> Option<Vec<u8>> {
    zar.read_small_file(name, MAX_FILE_BYTES.into())
}

fn folder_root(root: &Path) -> io::Result<Vec<(String, u32, bool)>> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        let size = if meta.is_file() { meta.len() } else { 0 };
        let name = entry.file_name().to_string_lossy().into_owned();
        entries.push((name, listed_size(size), meta.is_dir()));
    }
    entries.sort();
    entries.truncate(MAX_ROOT_ENTRIES);
    Ok(entries)
}

fn zar_root(zar: &ZarReader<BufReader<File>>) -> ZarResult<Vec<(String, u32, bool)>> {
    let entries = zar.entries()?.into_iter();
    Ok(entries
        .filter(|entry| !entry.path.contains('/'))
        .take(MAX_ROOT_ENTRIES)
        .map(|entry| (entry.path, listed_size(entry.size), !entry.is_file))
        .collect())
}

fn listed_size(size: u64) -> u32 {
    size.try_into().unwrap_or(u32::MAX)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::info::ContentKind;
    use crate::util::NoProgress;
    use crate::util::sfo::test_fixtures::{Val, build_sfo};

    const FILES: [&str; 5] = [
        DISC_SFB,
        "PS3_GAME/PARAM.SFO",
        "PS3_GAME/PKGDIR/DATA.PKG",
        "PS3_GAME/USRDIR/EBOOT.BIN",
        "PS3_GAME/USRDIR/empty.dat",
    ];

    /// Writes a disc folder with [`FILES`] and the empty folder `PS3_UPDATE`.
    pub(crate) fn write_disc_folder(dir: &Path) {
        for sub in ["PS3_GAME/USRDIR", "PS3_GAME/PKGDIR", "PS3_UPDATE"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let mut sfb = b".SFB".to_vec();
        sfb.resize(0x40, 0);
        let sfo = build_sfo(&[
            ("CATEGORY", Val::Str("DG")),
            ("TITLE", Val::Str("Test Game")),
            ("TITLE_ID", Val::Str("BLES00000")),
        ]);
        let contents: [&[u8]; 5] = [&sfb, &sfo, b"package", &[7; 70_000], b""];
        for (name, data) in FILES.iter().zip(contents) {
            std::fs::write(dir.join(name), data).unwrap();
        }
    }

    async fn pack(input: &Path, output: &Path) -> Ps3Result<()> {
        to_zar(input, output, &NoProgress, CancelToken::new()).await
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_archive_verifies_reads_like_its_folder_and_extracts_back() {
        let work = tempfile::tempdir().unwrap();
        let game = work.path().join("game");
        write_disc_folder(&game);
        let zar = work.path().join("game.zar");
        pack(&game, &zar).await.unwrap();
        let verified = verify_zar(&zar, &NoProgress, CancelToken::new()).await;
        assert!(verified.unwrap().ok());

        assert!(is_disc_folder(&game) && is_disc_zar(&zar));
        for (path, source, size) in [
            (&game, Ps3Source::Folder, dir_bytes(&game).unwrap()),
            (&zar, Ps3Source::Zar, file_len(&zar)),
        ] {
            let info = read_folder_info(path).unwrap();
            assert_eq!((info.source, info.size_bytes), (source, size));
            assert_eq!(info.title.as_deref(), Some("Test Game"));
            assert_eq!(info.title_id.as_deref(), Some("BLES00000"));
            assert_eq!(info.region.as_deref(), Some("Europe"));
            assert_eq!(info.content_kind, Some(ContentKind::Game));
            assert_eq!(info.encrypted, None);
            let root: Vec<_> = info
                .root_files
                .iter()
                .map(|entry| (entry.name.as_str(), entry.size, entry.is_dir))
                .collect();
            let want = [
                (DISC_SFB, 0x40, false),
                (PS3_GAME, 0, true),
                ("PS3_UPDATE", 0, true),
            ];
            assert_eq!(root, want);
        }

        let out = work.path().join("out");
        extract_zar(&zar, &out, &NoProgress, CancelToken::new())
            .await
            .unwrap();
        assert!(out.join("PS3_UPDATE").is_dir());
        for file in FILES {
            let read = |root: &Path| std::fs::read(root.join(file)).unwrap();
            assert!(read(&out) == read(&game), "{file}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn rejects_a_folder_that_is_not_a_ps3_disc() {
        let work = tempfile::tempdir().unwrap();
        let game = work.path().join("game");
        write_disc_folder(&game);
        let mut inputs = vec![work.path().to_path_buf(), game.join(PS3_GAME)];
        for file in &FILES[..2] {
            let missing = work.path().join(format!("no {}", inputs.len()));
            write_disc_folder(&missing);
            std::fs::remove_file(missing.join(file)).unwrap();
            inputs.push(missing);
            let corrupt = work.path().join(format!("bad {}", inputs.len()));
            write_disc_folder(&corrupt);
            std::fs::write(corrupt.join(file), b"neither of the two").unwrap();
            inputs.push(corrupt);
        }
        let image = work.path().join("game.iso");
        std::fs::write(&image, b"x").unwrap();
        inputs.push(image);

        let zar = work.path().join("out.zar");
        for input in &inputs {
            let result = pack(input, &zar).await;
            assert!(
                matches!(result, Err(Ps3Error::NotDiscFolder(_))),
                "{input:?}"
            );
            assert!(!zar.exists(), "{input:?}");
        }
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn rejects_a_folder_with_a_link_and_still_reads_its_metadata() {
        let work = tempfile::tempdir().unwrap();
        let game = work.path().join("game");
        write_disc_folder(&game);
        let private = work.path().join("private.txt");
        std::fs::write(&private, b"secret").unwrap();
        let size = dir_bytes(&game).unwrap();
        std::os::unix::fs::symlink(&private, game.join("PS3_GAME/USRDIR/member")).unwrap();

        let zar = work.path().join("game.zar");
        let err = pack(&game, &zar).await.unwrap_err();
        assert!(err.to_string().contains("member"), "{err}");
        assert!(!zar.exists());
        assert_eq!(read_folder_info(&game).unwrap().size_bytes, size);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_cancelled_folder_leaves_no_output() {
        let work = tempfile::tempdir().unwrap();
        let game = work.path().join("game");
        write_disc_folder(&game);
        let cancel = CancelToken::new();
        cancel.cancel();
        let result = to_zar(&game, &work.path().join("game.zar"), &NoProgress, cancel).await;
        assert!(Cancelled::in_chain(&result.unwrap_err().into()));
        assert_eq!(std::fs::read_dir(work.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_tree_is_searched_to_its_depth_and_not_inside_a_game() {
        let work = tempfile::tempdir().unwrap();
        let root = work.path().join("games");
        for game in ["a", "a/PS3_EXTRA/copy", "more/b", "$RECYCLE.BIN/c"] {
            write_disc_folder(&root.join(game));
        }
        std::fs::create_dir(root.join("other")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("a"), root.join("link")).unwrap();

        let find = |max_depth| find_disc_folders(&root, max_depth, &CancelToken::new()).unwrap();
        assert_eq!(find(None), [root.join("a"), root.join("more/b")]);
        assert_eq!(find(Some(1)), [root.join("a")]);

        let cancel = CancelToken::new();
        cancel.cancel();
        let err = find_disc_folders(&root, None, &cancel).unwrap_err();
        assert!(Cancelled::in_chain(&err.into()));
    }
}
