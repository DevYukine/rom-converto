use super::*;
#[cfg(unix)]
use crate::util::fs::same_volume;
use crate::util::hash::Reshape;
use crate::util::{ZipMember, write_archive};

const MEMBER: &str = "Test Game.gba";

const TORRENTZIP: ArchiveFormat = ArchiveFormat::Zip(ZipFormat::TorrentZip);

/// Writes `archive` into `dir` as a `format` archive whose only member is
/// `member`. The payload is staged in its own folder, never in `dir`.
fn write_source(dir: &Path, archive: &str, member: &str, format: ArchiveFormat) -> PathBuf {
    let scratch = TempDir::new().unwrap();
    let payload = scratch.path().join("payload");
    std::fs::write(&payload, gba_bytes()).unwrap();
    let path = dir.join(archive);
    write_archive(
        &ZipMember {
            name: member.to_string(),
            path: payload,
            reshape: Reshape::default(),
        },
        &path,
        format,
        &crate::util::NoProgress,
        &CancelToken::new(),
    )
    .unwrap();
    path
}

async fn run(req: RunRequest) -> OrganizeData {
    let response = organize(req, &RecordingProgress::default(), CancelToken::new())
        .await
        .unwrap();
    let Some(RunData::Organize(data)) = response.data else {
        panic!("expected organize data");
    };
    data
}

fn link_request(lib: &Path, out: &Path, link_mode: &str, dry_run: bool) -> RunRequest {
    let mut req = organize_request(lib, Some(out), dry_run);
    req.options.link_mode = Some(link_mode.to_string());
    req
}

/// Where a `Test Game` archive lands under the default layout.
fn placed(out: &Path, file: &str) -> PathBuf {
    out.join("Game Boy Advance").join(file)
}

#[cfg(unix)]
fn inode(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).unwrap().ino()
}

#[cfg(unix)]
fn assert_symlink_to(output: &Path, source: &Path) {
    assert!(output.is_symlink(), "{} is not a symlink", output.display());
    assert_eq!(
        std::fs::canonicalize(output).unwrap(),
        std::fs::canonicalize(source).unwrap()
    );
}

/// A TorrentZip already holding the planned member is hard linked, and the
/// row keeps the already torrentzip detail.
#[cfg(unix)]
#[tokio::test]
async fn hardlink_places_a_torrentzip_as_a_link() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let archive = write_source(lib.path(), "Test Game.zip", MEMBER, TORRENTZIP);

    let data = run(link_request(lib.path(), out.path(), "hardlink", false)).await;

    let row = row_for(&data, "Test Game.zip");
    assert_eq!(row.status, FileStatus::Ok, "{row:?}");
    assert_eq!(row.action, "link", "{row:?}");
    assert_eq!(row.detail.as_deref(), Some("already torrentzip"), "{row:?}");
    assert_eq!(inode(row.output.as_deref().unwrap()), inode(&archive));
}

/// A symlink placement of a TorrentZip points at the source archive.
#[cfg(unix)]
#[tokio::test]
async fn symlink_places_a_torrentzip_as_a_link_to_the_archive() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let archive = write_source(lib.path(), "Test Game.zip", MEMBER, TORRENTZIP);

    let data = run(link_request(lib.path(), out.path(), "symlink", false)).await;

    let row = row_for(&data, "Test Game.zip");
    assert_eq!(row.status, FileStatus::Ok, "{row:?}");
    assert_eq!(row.action, "link", "{row:?}");
    assert_symlink_to(row.output.as_deref().unwrap(), &archive);
}

/// A reflink places a TorrentZip as a clone where the filesystem clones
/// files. Elsewhere the row fails and writes no output.
#[tokio::test]
async fn reflink_places_a_torrentzip_as_a_clone_or_fails() {
    let root = TempDir::new().unwrap();
    // The probe, library and output share one volume, so the probe answers
    // for the placement.
    let probe = root.path().join("probe");
    std::fs::create_dir(&probe).unwrap();
    std::fs::write(probe.join("a"), b"probe").unwrap();
    let clones = reflink_copy::reflink(probe.join("a"), probe.join("b")).is_ok();
    let lib = root.path().join("lib");
    let out = root.path().join("out");
    std::fs::create_dir_all(&lib).unwrap();
    let archive = write_source(&lib, "Test Game.zip", MEMBER, TORRENTZIP);

    let data = run(link_request(&lib, &out, "reflink", false)).await;

    let row = row_for(&data, "Test Game.zip");
    assert_eq!(row.action, "link", "{row:?}");
    let output = placed(&out, "Test Game.zip");
    if clones {
        assert_eq!(row.status, FileStatus::Ok, "{row:?}");
        assert_eq!(
            std::fs::read(&output).unwrap(),
            std::fs::read(&archive).unwrap()
        );
        assert!(!output.is_symlink());
        #[cfg(unix)]
        assert_ne!(inode(&output), inode(&archive));
    } else {
        assert_eq!(row.status, FileStatus::Failed, "{row:?}");
        assert!(!output.exists(), "{}", output.display());
    }
}

/// A 7z, tar, tar.gz or tgz already in the chosen format is hard linked, and
/// a tgz lands as tar.gz.
#[cfg(unix)]
#[tokio::test]
async fn hardlink_places_other_archive_formats_as_links() {
    for (format, value, input, output) in [
        (ArchiveFormat::SevenZ, "7z", "Test Game.7z", "Test Game.7z"),
        (ArchiveFormat::Tar, "tar", "Test Game.tar", "Test Game.tar"),
        (
            ArchiveFormat::TarGz,
            "tar.gz",
            "Test Game.tar.gz",
            "Test Game.tar.gz",
        ),
        (
            ArchiveFormat::TarGz,
            "tar.gz",
            "Test Game.tgz",
            "Test Game.tar.gz",
        ),
    ] {
        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        let archive = write_source(lib.path(), input, MEMBER, format);
        let mut req = link_request(lib.path(), out.path(), "hardlink", false);
        req.options.archive_format = Some(value.to_string());

        let data = run(req).await;

        let row = row_for(&data, input);
        assert_eq!(row.status, FileStatus::Ok, "{input}: {row:?}");
        assert_eq!(row.action, "link", "{input}: {row:?}");
        let detail = format!("already {value}");
        assert_eq!(row.detail.as_deref(), Some(detail.as_str()), "{input}");
        let linked = placed(out.path(), output);
        assert_eq!(row.output.as_deref(), Some(linked.as_path()), "{input}");
        assert_eq!(inode(&linked), inode(&archive), "{input}");
    }
}

/// A dry run reports a linked archive as a link, writes nothing, and leaves
/// the source as it was.
#[tokio::test]
async fn a_dry_run_previews_a_link_and_writes_nothing() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let archive = write_source(lib.path(), "Test Game.zip", MEMBER, TORRENTZIP);
    let before = std::fs::read(&archive).unwrap();

    let data = run(link_request(lib.path(), out.path(), "hardlink", true)).await;

    let row = row_for(&data, "Test Game.zip");
    assert_eq!(row.status, FileStatus::Ok, "{row:?}");
    assert_eq!(row.action, "link", "{row:?}");
    assert!(row.planned, "{row:?}");
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);
    assert_eq!(std::fs::read(&archive).unwrap(), before);
}

/// Under overwrite-invalid a linked archive that still verifies is kept: a
/// dry run and a rerun both skip it as valid, and the output stays linked.
#[cfg(unix)]
#[tokio::test]
async fn a_linked_archive_that_verifies_is_kept_on_rerun() {
    for link_mode in ["hardlink", "symlink"] {
        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        let archive = write_source(lib.path(), "Test Game.zip", MEMBER, TORRENTZIP);
        let request = |dry_run| {
            let mut req = link_request(lib.path(), out.path(), link_mode, dry_run);
            req.options.on_conflict = Some("overwrite-invalid".to_string());
            req
        };

        let first = row_for(&run(request(false)).await, "Test Game.zip").clone();
        assert_eq!(first.status, FileStatus::Ok, "{link_mode}: {first:?}");
        let preview = row_for(&run(request(true)).await, "Test Game.zip").clone();
        assert_eq!(
            preview.status,
            FileStatus::Skipped,
            "{link_mode}: {preview:?}"
        );
        assert_eq!(
            preview.detail.as_deref(),
            Some(VERIFIED_VALID),
            "{link_mode}: {preview:?}"
        );
        let rerun = row_for(&run(request(false)).await, "Test Game.zip").clone();
        assert_eq!(rerun.status, FileStatus::Skipped, "{link_mode}: {rerun:?}");
        assert_eq!(
            rerun.detail.as_deref(),
            Some(VERIFIED_VALID),
            "{link_mode}: {rerun:?}"
        );

        let output = placed(out.path(), "Test Game.zip");
        if link_mode == "symlink" {
            assert_symlink_to(&output, &archive);
        } else {
            assert_eq!(inode(&output), inode(&archive), "{link_mode}");
        }
    }
}

/// An ordinary zip that is not a TorrentZip is repacked under a link mode.
#[cfg(unix)]
#[tokio::test]
async fn link_mode_repacks_an_ordinary_zip() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let archive = lib.path().join("Test Game.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
    let options: zip::write::SimpleFileOptions =
        zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file(MEMBER, options).unwrap();
    zip.write_all(&gba_bytes()).unwrap();
    zip.finish().unwrap();

    for dry_run in [true, false] {
        let data = run(link_request(lib.path(), out.path(), "hardlink", dry_run)).await;
        let row = row_for(&data, "Test Game.zip");
        assert_eq!(row.status, FileStatus::Ok, "{row:?}");
        assert_eq!(row.action, "zip", "{row:?}");
    }
    let output = placed(out.path(), "Test Game.zip");
    assert_ne!(inode(&output), inode(&archive));
}

/// A TorrentZip whose member has another name than the planned member is
/// repacked under a link mode.
#[cfg(unix)]
#[tokio::test]
async fn link_mode_repacks_a_torrentzip_with_another_member_name() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let archive = write_source(lib.path(), "Test Game.zip", "other.gba", TORRENTZIP);
    let mut req = link_request(lib.path(), out.path(), "hardlink", false);
    // Pins the planned stem, so the planned member name differs from the
    // archive's.
    req.options.output_template = Some("{console}/Test Game.{ext}".to_string());

    let data = run(req).await;

    let row = row_for(&data, "Test Game.zip");
    assert_eq!(row.status, FileStatus::Ok, "{row:?}");
    assert_eq!(row.action, "zip", "{row:?}");
    assert_ne!(inode(row.output.as_deref().unwrap()), inode(&archive));
}

/// A zip links only in the requested flavour: under rvzstd an RVZSTD input
/// is linked and a TorrentZip is repacked.
#[tokio::test]
async fn link_mode_follows_the_zip_format() {
    for (format, action) in [
        (ArchiveFormat::Zip(ZipFormat::RvZstd), "link"),
        (TORRENTZIP, "zip"),
    ] {
        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        write_source(lib.path(), "Test Game.zip", MEMBER, format);
        let mut req = link_request(lib.path(), out.path(), "hardlink", false);
        req.options.zip_format = Some("rvzstd".to_string());

        let data = run(req).await;

        let row = row_for(&data, "Test Game.zip");
        assert_eq!(row.status, FileStatus::Ok, "{format:?}: {row:?}");
        assert_eq!(row.action, action, "{format:?}: {row:?}");
    }
}

/// Moving deletes the source of a hard linked archive, and the output keeps
/// its bytes.
#[tokio::test]
async fn move_removes_the_source_of_a_linked_archive() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let archive = write_source(lib.path(), "Test Game.zip", MEMBER, TORRENTZIP);
    let before = std::fs::read(&archive).unwrap();
    let mut req = link_request(lib.path(), out.path(), "hardlink", false);
    req.options.move_source = Some(true);

    let data = run(req).await;

    let row = row_for(&data, "Test Game.zip");
    assert_eq!(row.status, FileStatus::Ok, "{row:?}");
    assert_eq!(row.action, "link", "{row:?}");
    assert!(!archive.exists());
    assert_eq!(
        std::fs::read(row.output.as_deref().unwrap()).unwrap(),
        before
    );
}

/// `verify_after` checks nothing for a linked archive and claims no verdict.
#[tokio::test]
async fn verify_after_skips_a_linked_archive() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_source(lib.path(), "Test Game.zip", MEMBER, TORRENTZIP);
    let mut req = link_request(lib.path(), out.path(), "hardlink", false);
    req.options.verify_after = Some(true);

    let data = run(req).await;

    let row = row_for(&data, "Test Game.zip");
    assert_eq!(row.status, FileStatus::Ok, "{row:?}");
    assert_eq!(row.action, "link", "{row:?}");
    assert_eq!(row.verify, None, "{row:?}");
}

/// Overwriting a copy with a symlink works on one volume.
#[cfg(unix)]
#[tokio::test]
async fn a_symlink_replaces_an_old_copy() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let archive = write_source(lib.path(), "Test Game.zip", MEMBER, TORRENTZIP);
    run(organize_request(lib.path(), Some(out.path()), false)).await;
    let mut req = link_request(lib.path(), out.path(), "symlink", false);
    req.options.on_conflict = Some("overwrite".to_string());

    let data = run(req).await;

    let row = row_for(&data, "Test Game.zip");
    assert_eq!(row.status, FileStatus::Ok, "{row:?}");
    assert_symlink_to(&placed(out.path(), "Test Game.zip"), &archive);
}

/// A symlink never replaces a file on another volume, which could be the
/// source itself, and a dry run says so. An old symlink there is replaced.
/// Runs only where a second volume is mounted.
#[cfg(unix)]
#[tokio::test]
async fn a_symlink_never_replaces_a_file_on_another_volume() {
    let lib = TempDir::new().unwrap();
    let Some(out) = ["/dev/shm", "/tmp"]
        .iter()
        .filter_map(|dir| TempDir::new_in(dir).ok())
        .find(|dir| !same_volume(dir.path(), lib.path()).unwrap())
    else {
        return;
    };
    let archive = write_source(lib.path(), "Test Game.zip", MEMBER, TORRENTZIP);
    let plain = lib.path().join("Plain Game.xiso");
    std::fs::write(&plain, b"plain").unwrap();
    let request = |link_mode: Option<&str>, dry_run| {
        let mut req = organize_request(lib.path(), Some(out.path()), dry_run);
        req.options.link_mode = link_mode.map(str::to_string);
        req.options.on_conflict = Some("overwrite".to_string());
        req
    };
    let copies = run(request(None, false)).await;
    let outputs =
        [("Test Game.zip", &archive), ("Plain Game.xiso", &plain)].map(|(name, source)| {
            let output = row_for(&copies, name).output.clone().unwrap();
            (name, source, output)
        });

    for dry_run in [true, false] {
        let data = run(request(Some("symlink"), dry_run)).await;
        for (name, source, output) in &outputs {
            let row = row_for(&data, name);
            assert_eq!(row.status, FileStatus::Failed, "{row:?}");
            assert_eq!(row.action, "link", "{row:?}");
            assert!(!output.is_symlink());
            assert!(source.exists());
        }
    }

    for (_, _, output) in &outputs {
        std::fs::remove_file(output).unwrap();
    }
    for _ in 0..2 {
        let data = run(request(Some("symlink"), false)).await;
        for (name, source, output) in &outputs {
            let row = row_for(&data, name);
            assert_eq!(row.status, FileStatus::Ok, "{row:?}");
            assert_symlink_to(output, source);
        }
    }
}

/// A symlink that loops can hide the source, so it is left alone. A dangling
/// one is replaced.
#[cfg(unix)]
#[tokio::test]
async fn a_symlink_never_replaces_a_looping_symlink() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let archive = write_source(lib.path(), "Test Game.zip", MEMBER, TORRENTZIP);
    let output = placed(out.path(), "Test Game.zip");
    std::fs::create_dir_all(output.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&output, &output).unwrap();
    let request = |dry_run| link_request(lib.path(), out.path(), "symlink", dry_run);

    for dry_run in [true, false] {
        let data = run(request(dry_run)).await;
        let row = row_for(&data, "Test Game.zip");
        assert_eq!(row.status, FileStatus::Failed, "{row:?}");
        assert_eq!(std::fs::read_link(&output).unwrap(), output);
    }

    std::fs::remove_file(&output).unwrap();
    std::os::unix::fs::symlink(lib.path().join("gone.zip"), &output).unwrap();
    let data = run(request(false)).await;
    let row = row_for(&data, "Test Game.zip");
    assert_eq!(row.status, FileStatus::Ok, "{row:?}");
    assert_symlink_to(&output, &archive);
}

/// Without a link mode a TorrentZip is copied byte for byte into a file of
/// its own.
#[cfg(unix)]
#[tokio::test]
async fn without_link_mode_a_torrentzip_is_copied() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let archive = write_source(lib.path(), "Test Game.zip", MEMBER, TORRENTZIP);

    let data = run(organize_request(lib.path(), Some(out.path()), false)).await;

    let row = row_for(&data, "Test Game.zip");
    assert_eq!(row.status, FileStatus::Ok, "{row:?}");
    assert_eq!(row.action, "zip", "{row:?}");
    assert_eq!(row.detail.as_deref(), Some("already torrentzip"), "{row:?}");
    let output = row.output.as_deref().unwrap();
    assert_ne!(inode(output), inode(&archive));
    assert_eq!(
        std::fs::read(output).unwrap(),
        std::fs::read(&archive).unwrap()
    );
}
