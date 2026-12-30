//! Xbox One and Xbox Series X|S dump folders and the `.x1z` container, one
//! compressed file per package that Mezcal runs without unpacking. [`pack`]
//! turns a base game or DLC folder into a container, [`extract`] restores the
//! folder, and [`verify`] checks every byte. Updates and bundles are
//! recognized but not supported.

mod casefold;
mod casefold_table;
mod dump;
mod error;
mod extract;
mod format;
mod info;
mod manifest;
mod pack;
mod reader;
mod verify;

#[cfg(test)]
mod test_fixtures;

pub(crate) use dump::{has_manifest, subfolder_has_manifest};
pub use error::{X1zError, X1zResult};
pub use info::{X1zContainerInfo, X1zContent, X1zInfo, read_info};
pub(crate) use pack::ensure_output_outside;
pub use verify::X1zVerifyResult;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use tokio::task;

use self::reader::{Container, Package, node_totals};
use crate::util::{CancelToken, ProgressReporter, await_with_progress_cancel, run_scratch_write};

/// The zstd level used when none is chosen.
pub const DEFAULT_COMPRESSION_LEVEL: i32 = 19;
/// Lowest zstd level [`pack`] accepts.
pub const MIN_COMPRESSION_LEVEL: i32 = 1;
/// Highest zstd level [`pack`] accepts.
pub const MAX_COMPRESSION_LEVEL: i32 = 22;

/// Packs the dump folder `input` into the container `output`, which only
/// appears once it is complete.
///
/// # Errors
///
/// Fails when `input` is not a dump folder or holds something the container
/// cannot store, when `output` lies inside it, and when `level` is out of
/// range.
pub async fn pack(
    input: &Path,
    output: &Path,
    level: i32,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> X1zResult<()> {
    if !(MIN_COMPRESSION_LEVEL..=MAX_COMPRESSION_LEVEL).contains(&level) {
        return Err(X1zError::InvalidCompressionLevel {
            level,
            min: MIN_COMPRESSION_LEVEL,
            max: MAX_COMPRESSION_LEVEL,
        });
    }
    let (dump, listing) = {
        let input = input.to_path_buf();
        let output = output.to_path_buf();
        let cancel = cancel.clone();
        task::spawn_blocking(move || {
            let dump = dump::inspect(&input)?;
            ensure_output_outside(&input, &output)?;
            X1zResult::Ok((dump, pack::list(&input, &cancel)?))
        })
        .await??
    };
    progress.start(
        listing.total_bytes,
        "Packing Xbox One / Series X|S dump folder",
    );

    let source_name = with_folder_name(input)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let executable_dropped = run_scratch_write(
        output,
        true,
        progress,
        &cancel,
        move |file, bytes_done, cancel| {
            pack::pack_blocking(
                &dump,
                listing,
                &source_name,
                file,
                level,
                &bytes_done,
                &cancel,
            )
        },
    )
    .await?;
    if executable_dropped {
        progress.warn(
            "the path of the main executable is too long for the .x1z header and was left out",
        );
    }
    Ok(())
}

/// Extracts the container `input` into `output_dir`. Every file is checked
/// before it gets its name; files that are already extracted stay when a
/// later one fails or the run is cancelled.
///
/// # Errors
///
/// Fails for updates and bundles, for damaged data, and for names this system
/// or volume cannot hold.
pub async fn extract(
    input: &Path,
    output_dir: &Path,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> X1zResult<()> {
    let package = open_package(input).await?;
    progress.start(package.logical_bytes, "Extracting .x1z");

    let output_dir = output_dir.to_path_buf();
    let bytes_done = Arc::new(AtomicU64::new(0));
    let handle = task::spawn_blocking({
        let bytes_done = bytes_done.clone();
        let cancel = cancel.clone();
        move || extract::extract_blocking(&package, &output_dir, &bytes_done, &cancel)
    });
    await_with_progress_cancel(progress, &bytes_done, handle, &cancel).await
}

/// Checks every section, block, and file of the container `input`. A damaged
/// header copy is a warning as long as the other copy is good.
///
/// # Errors
///
/// Fails for updates and bundles, and with the first damage found.
pub async fn verify(
    input: &Path,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> X1zResult<X1zVerifyResult> {
    let package = open_package(input).await?;
    progress.start(package.logical_bytes, "Verifying .x1z");
    if let Some(note) = package.container.header_note {
        progress.warn(note);
    }

    let bytes_done = Arc::new(AtomicU64::new(0));
    let handle = task::spawn_blocking({
        let bytes_done = bytes_done.clone();
        let cancel = cancel.clone();
        move || verify::verify_blocking(&package, &bytes_done, &cancel)
    });
    await_with_progress_cancel(progress, &bytes_done, handle, &cancel).await
}

async fn open_package(input: &Path) -> X1zResult<Package> {
    let input = input.to_path_buf();
    task::spawn_blocking(move || Package::open(File::open(&input)?)).await?
}

/// The size of every file [`pack`] would store from the dump folder `input`.
///
/// # Errors
///
/// Fails when `input` is not a dump folder or holds something the container
/// cannot store.
pub fn total_input_bytes(input: &Path, cancel: &CancelToken) -> X1zResult<u64> {
    dump::inspect(input)?;
    Ok(pack::list(input, cancel)?.total_bytes)
}

/// The path of the first file or folder in the dump folder `input` that the
/// container `packed` does not hold as it is on disk now, or `None` when the
/// folder can be deleted without losing anything.
///
/// # Errors
///
/// Fails when the folder or the container cannot be read.
pub(crate) fn first_unpacked(
    input: &Path,
    packed: &Path,
    cancel: &CancelToken,
) -> X1zResult<Option<String>> {
    pack::first_unpacked(input, &Package::open(File::open(packed)?)?.tree, cancel)
}

/// The size of every file [`extract`] would write from the container `input`.
///
/// # Errors
///
/// Fails for updates and bundles, and when the header or node table is
/// damaged.
pub fn logical_size(input: &Path) -> X1zResult<u64> {
    let (_, bytes) = node_totals(&Container::open(File::open(input)?)?)?;
    Ok(bytes)
}

/// Default output of [`pack`]: the folder's whole name with `.x1z` appended,
/// beside the folder. Dump names hold dots, so no extension is replaced.
pub fn derive_output(input: &Path) -> PathBuf {
    let folder = with_folder_name(input);
    let mut name = folder.file_name().unwrap_or_default().to_os_string();
    name.push(".x1z");
    folder.with_file_name(name)
}

/// `input` in a spelling that ends in the folder's name, which `.` and `..`
/// do not.
fn with_folder_name(input: &Path) -> PathBuf {
    [
        Ok(input.to_path_buf()),
        std::path::absolute(input),
        input.canonicalize(),
    ]
    .into_iter()
    .flatten()
    .find(|path| path.file_name().is_some())
    .unwrap_or_else(|| input.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::format::{
        META_ALLOWED_PRODUCT, META_IDENTITY_NAME, META_PUBLISHER_HASH, SectionType, meta_records,
    };
    use super::test_fixtures::{base_dump, dlc_dump, text, tree_of, write_files};
    use super::*;
    use crate::util::NoProgress;
    use std::process::Command;
    use std::sync::Mutex;

    /// Keeps the warnings of a run.
    #[derive(Default)]
    struct Warnings(Mutex<Vec<String>>);

    impl ProgressReporter for Warnings {
        fn start(&self, _total: u64, _msg: &str) {}
        fn inc(&self, _delta: u64) {}
        fn finish(&self) {}
        fn warn(&self, message: &str) {
            self.0.lock().unwrap().push(message.to_string());
        }
    }

    fn header_of(path: &Path) -> format::Header {
        Container::open(File::open(path).unwrap()).unwrap().header
    }

    /// The metadata records that describe the package, not the tool or folder.
    fn meta_of(path: &Path) -> Vec<(u16, Vec<u8>)> {
        let container = Container::open(File::open(path).unwrap()).unwrap();
        let meta = container.section(SectionType::Meta).unwrap().unwrap();
        let mut records: Vec<_> = meta_records(&meta)
            .unwrap()
            .into_iter()
            .filter(|(tag, _)| {
                [
                    META_ALLOWED_PRODUCT,
                    META_IDENTITY_NAME,
                    META_PUBLISHER_HASH,
                ]
                .contains(tag)
            })
            .map(|(tag, value)| (tag, value.to_vec()))
            .collect();
        records.sort();
        records
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pack_verify_and_extract_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let dump = base_dump(dir.path());
        let output = derive_output(&dump);
        let warnings = Warnings::default();
        pack(&dump, &output, 3, &warnings, CancelToken::new())
            .await
            .unwrap();

        let total = total_input_bytes(&dump, &CancelToken::new()).unwrap();
        assert_eq!(logical_size(&output).unwrap(), total);
        let result = verify(&output, &warnings, CancelToken::new())
            .await
            .unwrap();
        assert_eq!(result.logical_bytes, total);
        let out = dir.path().join("new/out");
        extract(&output, &out, &warnings, CancelToken::new())
            .await
            .unwrap();
        assert!(tree_of(&out) == tree_of(&dump));
        assert!(warnings.0.lock().unwrap().is_empty());
        assert_eq!(header_of(&output).executable, "Mount/Racer.exe");

        let mut damaged = std::fs::read(&output).unwrap();
        damaged[100] ^= 1;
        std::fs::write(&output, damaged).unwrap();
        verify(&output, &warnings, CancelToken::new())
            .await
            .unwrap();
        assert_eq!(warnings.0.lock().unwrap().len(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_pack_leaves_no_output() {
        let dir = tempfile::tempdir().unwrap();
        let dump = base_dump(dir.path());
        let output = dir.path().join("out/game.x1z");
        for level in [0, 23] {
            let result = pack(&dump, &output, level, &NoProgress, CancelToken::new()).await;
            assert!(matches!(
                result,
                Err(X1zError::InvalidCompressionLevel { .. })
            ));
        }

        let empty = dir.path().join("empty");
        std::fs::create_dir(&empty).unwrap();
        let result = pack(&empty, &output, 3, &NoProgress, CancelToken::new()).await;
        assert!(matches!(result, Err(X1zError::NotADump(path)) if path == empty));

        let result = pack(
            &dump,
            &dump.join("a.x1z"),
            3,
            &NoProgress,
            CancelToken::new(),
        )
        .await;
        assert!(matches!(result, Err(X1zError::OutputInsideInput(_))));

        assert!(!dir.path().join("out").exists());
    }

    /// Cancels the run as soon as its data pass starts.
    struct CancelOnStart(CancelToken);

    impl ProgressReporter for CancelOnStart {
        fn start(&self, _total: u64, _msg: &str) {
            self.0.cancel();
        }
        fn inc(&self, _delta: u64) {}
        fn finish(&self) {}
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_cancel_stops_every_operation_and_removes_partial_output() {
        let dir = tempfile::tempdir().unwrap();
        let dump = base_dump(dir.path());
        let output = dir.path().join("game.x1z");
        pack(&dump, &output, 3, &NoProgress, CancelToken::new())
            .await
            .unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();

        let cancel = CancelToken::new();
        let progress = CancelOnStart(cancel.clone());
        let result = pack(&dump, &out.join("game.x1z"), 3, &progress, cancel).await;
        assert!(matches!(result, Err(X1zError::Cancelled(_))));
        assert!(tree_of(&out).is_empty());

        let cancel = CancelToken::new();
        let progress = CancelOnStart(cancel.clone());
        let result = verify(&output, &progress, cancel).await;
        assert!(matches!(result, Err(X1zError::Cancelled(_))));

        let cancel = CancelToken::new();
        let progress = CancelOnStart(cancel.clone());
        let result = extract(&output, &out, &progress, cancel).await;
        assert!(matches!(result, Err(X1zError::Cancelled(_))));
        assert!(tree_of(&out).values().all(Option::is_none));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_executable_path_that_does_not_fit_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let folder = "f".repeat(56);
        let output = dir.path().join("game.x1z");
        for (name, fits) in [("a.exe", true), ("ab.exe", false)] {
            let dump = dir.path().join(name);
            // 64 bytes with `a.exe`, the whole field, and 65 with `ab.exe`.
            let path = format!("{folder}/12{name}");
            let manifest =
                test_fixtures::BASE_MANIFEST.replace("Racer.exe", &path.replace('/', "\\"));
            write_files(
                &dump,
                &[("AppxManifest.xml", manifest.into()), (&path, text(9))],
            );
            assert_eq!(path.len() <= 64, fits);
            let warnings = Warnings::default();
            pack(&dump, &output, 1, &warnings, CancelToken::new())
                .await
                .unwrap();
            let expected = if fits { path } else { String::new() };
            assert_eq!(header_of(&output).executable, expected);
            assert_eq!(warnings.0.lock().unwrap().is_empty(), fits);
        }
    }

    #[test]
    fn the_default_output_keeps_the_whole_folder_name() {
        for (input, output) in [
            (
                "/dumps/Game_1.0.0.20_x64__abc",
                "/dumps/Game_1.0.0.20_x64__abc.x1z",
            ),
            ("/dumps/Game.v1/", "/dumps/Game.v1.x1z"),
            ("Game", "Game.x1z"),
        ] {
            assert_eq!(derive_output(Path::new(input)), Path::new(output));
        }
        let dir = std::env::current_dir().unwrap();
        let mut name = dir.file_name().unwrap().to_os_string();
        name.push(".x1z");
        assert_eq!(derive_output(Path::new(".")), dir.with_file_name(name));
    }

    /// Cross-checks against the reference tool; set ROMCONVERTO_X1Z to the
    /// binary path to enable. It must verify and unpack our file, its file
    /// must verify and extract here, and both must agree on the content id.
    #[tokio::test(flavor = "multi_thread")]
    async fn reference_tool_parity() {
        let Some(tool) = std::env::var_os("ROMCONVERTO_X1Z") else {
            return;
        };
        let run = |args: &[&std::ffi::OsStr]| {
            let output = Command::new(&tool).args(args).output().expect("run x1z");
            assert!(
                output.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        let dir = tempfile::tempdir().unwrap();
        for dump in [base_dump(dir.path()), dlc_dump(dir.path())] {
            let work = tempfile::tempdir().unwrap();
            let ours = work.path().join("ours.x1z");
            pack(&dump, &ours, 3, &NoProgress, CancelToken::new())
                .await
                .unwrap();
            run(&["verify".as_ref(), ours.as_ref()]);
            let unpacked = work.path().join("unpacked");
            run(&["unpack".as_ref(), ours.as_ref(), unpacked.as_ref()]);
            assert!(tree_of(&unpacked) == tree_of(&dump));

            let theirs = work.path().join("theirs.x1z");
            run(&[
                "pack".as_ref(),
                dump.as_ref(),
                "-o".as_ref(),
                theirs.as_ref(),
            ]);
            let result = verify(&theirs, &NoProgress, CancelToken::new())
                .await
                .unwrap();
            let extracted = work.path().join("extracted");
            extract(&theirs, &extracted, &NoProgress, CancelToken::new())
                .await
                .unwrap();
            assert!(tree_of(&extracted) == tree_of(&dump));

            let (our_meta, their_meta) = (meta_of(&ours), meta_of(&theirs));
            assert!(!our_meta.is_empty());
            assert_eq!(our_meta, their_meta);

            let (ours, theirs) = (header_of(&ours), header_of(&theirs));
            assert_eq!(result.content_id, hex::encode(ours.content_id));
            assert_eq!(ours.content_id, theirs.content_id);
            assert_eq!(
                (ours.kind, ours.platform, ours.scid, ours.pkg_version),
                (
                    theirs.kind,
                    theirs.platform,
                    theirs.scid,
                    theirs.pkg_version
                )
            );
            assert_eq!(
                (ours.pfn, ours.display_name, ours.executable),
                (theirs.pfn, theirs.display_name, theirs.executable)
            );
        }
    }
}
