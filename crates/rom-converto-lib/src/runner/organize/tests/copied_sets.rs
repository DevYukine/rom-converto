use super::*;

const SHEET: &str = "FILE \"Orig Game (Track 1).bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\nFILE \"Orig Game (Track 2).bin\" BINARY\n  TRACK 02 AUDIO\n    INDEX 01 00:00:00\n";

const RENAMED: &str = "FILE \"Renamed Game (Track 1).bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\nFILE \"Renamed Game (Track 2).bin\" BINARY\n  TRACK 02 AUDIO\n    INDEX 01 00:00:00\n";

/// A raw MODE1/2352 Saturn track whose first sector carries the IP header
/// the sheet probe reads.
fn saturn_track() -> Vec<u8> {
    let mut track: Vec<u8> = (0..2352 * 4)
        .map(|i: usize| (i.wrapping_mul(31) ^ (i >> 3)) as u8)
        .collect();
    track[1..12].fill(0xFF);
    track[0x10..0x20].copy_from_slice(b"SEGA SEGASATURN ");
    track[0x20..0x30].copy_from_slice(b"SEGA TP T-000   ");
    track[0x50..0x5A].copy_from_slice(b"JTUE      ");
    track[0x70..0x79].copy_from_slice(b"TEST GAME");
    track
}

fn audio_track() -> Vec<u8> {
    (0..2352 * 2)
        .map(|i: usize| (i.wrapping_mul(7) ^ 0x5A) as u8)
        .collect()
}

/// Writes the `Orig Game` Saturn cue set into `dir`.
fn write_set(dir: &Path) {
    std::fs::write(dir.join("Orig Game.cue"), SHEET).unwrap();
    std::fs::write(dir.join("Orig Game (Track 1).bin"), saturn_track()).unwrap();
    std::fs::write(dir.join("Orig Game (Track 2).bin"), audio_track()).unwrap();
}

/// An organize request copying sets under `no_compress`, every Saturn set
/// named `Renamed Game`.
fn set_request(lib: &Path, out: &Path, dry_run: bool) -> RunRequest {
    let mut req = organize_request(lib, Some(out), dry_run);
    req.options.no_compress = Some(true);
    req.options.output_template = Some("{console}/Renamed Game.{ext}".to_string());
    req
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

fn assert_set(dir: &Path, stem: &str) {
    assert_eq!(
        std::fs::read_to_string(dir.join(format!("{stem}.cue"))).unwrap(),
        RENAMED.replace("Renamed Game", stem)
    );
    assert_eq!(
        std::fs::read(dir.join(format!("{stem} (Track 1).bin"))).unwrap(),
        saturn_track()
    );
    assert_eq!(
        std::fs::read(dir.join(format!("{stem} (Track 2).bin"))).unwrap(),
        audio_track()
    );
}

fn names(dir: &Path) -> BTreeSet<String> {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// A gdi set copies with every track and a sheet naming them, and two
/// copied discs of one game get a playlist.
#[tokio::test]
async fn no_compress_copies_gdi_sets_into_a_playlist() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    for disc in [1, 2] {
        let dir = lib.path().join(format!("d{disc}"));
        std::fs::create_dir(&dir).unwrap();
        let gdi = crate::sega::katana::tests::gdi_fixture(&dir);
        std::fs::rename(&gdi, dir.join(format!("Game (Disc {disc}).gdi"))).unwrap();
    }
    let mut req = organize_request(lib.path(), Some(out.path()), false);
    req.options.no_compress = Some(true);
    req.options.playlists = Some(true);

    let data = run(req).await;

    let dreamcast = out.path().join("Dreamcast");
    for disc in [1, 2] {
        let name = format!("Game (Disc {disc}).gdi");
        assert_eq!(row_for(&data, &name).status, FileStatus::Ok, "{data:?}");
        let stem = format!("Game (Disc {disc})");
        assert_eq!(
            std::fs::read_to_string(dreamcast.join(&name)).unwrap(),
            format!(
                "4\n1 0 4 2352 \"{stem} (Track 1).bin\" 0\n2 1798 0 2352 \"{stem} (Track 2).raw\" 0\n3 45000 4 2048 \"{stem} (Track 3).bin\" 0\n4 250000 0 2352 \"{stem} (Track 4).bin\" 0\n"
            )
        );
        assert_eq!(
            std::fs::read(dreamcast.join(format!("{stem} (Track 3).bin"))).unwrap(),
            crate::sega::katana::tests::cooked_sector()
        );
    }
    let playlist = names(&dreamcast)
        .into_iter()
        .find(|name| name.ends_with(".m3u"))
        .expect("a playlist for the two discs");
    let listed = std::fs::read_to_string(dreamcast.join(playlist)).unwrap();
    assert!(listed.contains("Game (Disc 1).gdi"), "{listed}");
    assert!(listed.contains("Game (Disc 2).gdi"), "{listed}");
}

/// A link cannot carry a rewritten sheet: the set is copied and the row
/// says why.
#[tokio::test]
async fn link_mode_copies_a_set() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_set(lib.path());
    let mut req = set_request(lib.path(), out.path(), false);
    req.options.link_mode = Some("hardlink".to_string());

    let data = run(req).await;

    let row = row_for(&data, "Orig Game.cue");
    assert_eq!(row.status, FileStatus::Ok, "{row:?}");
    assert_eq!(row.action, "copy");
    assert!(
        row.detail
            .as_deref()
            .is_some_and(|detail| detail.contains("rewritten sheet")),
        "{row:?}"
    );
    let saturn = out.path().join("Saturn");
    assert_set(&saturn, "Renamed Game");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let track = std::fs::metadata(saturn.join("Renamed Game (Track 1).bin")).unwrap();
        assert_eq!(track.nlink(), 1, "a copy, not a link");
    }
}

/// `--clean` keeps every track of a copied set and still sweeps a stale
/// file beside it.
#[tokio::test]
async fn clean_keeps_every_track() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_set(lib.path());
    let saturn = out.path().join("Saturn");
    std::fs::create_dir_all(&saturn).unwrap();
    std::fs::write(saturn.join("Stale (Track 1).bin"), b"stale").unwrap();
    let mut req = set_request(lib.path(), out.path(), false);
    req.options.clean = Some(true);

    run(req).await;

    assert_set(&saturn, "Renamed Game");
    assert_eq!(
        names(&saturn),
        BTreeSet::from([
            "Renamed Game.cue".to_string(),
            "Renamed Game (Track 1).bin".to_string(),
            "Renamed Game (Track 2).bin".to_string(),
        ])
    );
}

/// An existing track occupies the set's slot: rename picks a stem free for
/// the sheet and every track (and the dry run previews it), skip and error
/// leave the existing file alone and write nothing.
#[tokio::test]
async fn a_conflict_looks_at_every_track() {
    for policy in ["rename", "skip", "error"] {
        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        write_set(lib.path());
        let saturn = out.path().join("Saturn");
        std::fs::create_dir_all(&saturn).unwrap();
        let taken = saturn.join("Renamed Game (Track 2).bin");
        std::fs::write(&taken, b"existing").unwrap();
        let request = |dry_run| {
            let mut req = set_request(lib.path(), out.path(), dry_run);
            req.options.on_conflict = Some(policy.to_string());
            req
        };

        let preview = run(request(true)).await;
        let row = row_for(&preview, "Orig Game.cue");
        if policy == "rename" {
            assert_eq!(row.status, FileStatus::Ok, "{row:?}");
            assert_eq!(
                row.output.as_deref(),
                Some(saturn.join("Renamed Game (1).cue").as_path())
            );
        } else {
            assert_eq!(row.status, FileStatus::Skipped, "{policy}: {row:?}");
        }
        assert_eq!(names(&saturn).len(), 1, "a dry run writes nothing");

        let data = run(request(false)).await;
        let row = row_for(&data, "Orig Game.cue");
        assert_eq!(std::fs::read(&taken).unwrap(), b"existing", "{policy}");
        if policy == "rename" {
            assert_eq!(row.status, FileStatus::Ok, "{row:?}");
            assert_set(&saturn, "Renamed Game (1)");
            assert!(!saturn.join("Renamed Game.cue").exists());
        } else {
            assert_eq!(row.status, FileStatus::Skipped, "{policy}: {row:?}");
            assert_eq!(names(&saturn).len(), 1, "{policy}");
        }
    }
}

/// `--verify-after` checks the sheet and every track, and
/// `overwrite-invalid` uses the same notion of a valid set: a corrupt
/// track is rewritten, an intact set is kept.
#[tokio::test]
async fn verify_after_and_overwrite_invalid_check_every_file() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_set(lib.path());
    let saturn = out.path().join("Saturn");
    let track = saturn.join("Renamed Game (Track 2).bin");

    let mut req = set_request(lib.path(), out.path(), false);
    req.options.verify_after = Some(true);
    let row = row_for(&run(req).await, "Orig Game.cue").clone();
    assert_eq!(row.status, FileStatus::Ok, "{row:?}");
    assert_eq!(row.verify, Some(VerifyVerdict::Verified));
    let set_bytes = (RENAMED.len() + saturn_track().len() + audio_track().len()) as u64;
    assert_eq!(row.output_bytes, set_bytes);

    let mut corrupt = audio_track();
    corrupt[7] ^= 0xFF;
    std::fs::write(&track, &corrupt).unwrap();
    let files = vec![
        (
            saturn.join("Renamed Game.cue"),
            crate::util::hash::CRC32.checksum(RENAMED.as_bytes()),
            RENAMED.len() as u64,
        ),
        (
            track.clone(),
            crate::util::hash::CRC32.checksum(&audio_track()),
            audio_track().len() as u64,
        ),
    ];
    let verdict = crate::util::verify_existing_output(
        &crate::util::NoProgress,
        &saturn.join("Renamed Game.cue"),
        crate::util::OutputVerify::Files(files),
        CancelToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(verdict, crate::util::VerifyOutcome::Invalid);

    let mut req = set_request(lib.path(), out.path(), false);
    req.options.on_conflict = Some("overwrite-invalid".to_string());
    let row = row_for(&run(req.clone()).await, "Orig Game.cue").clone();
    assert_eq!(row.status, FileStatus::Ok, "{row:?}");
    assert_set(&saturn, "Renamed Game");

    let row = row_for(&run(req).await, "Orig Game.cue").clone();
    assert_eq!(row.status, FileStatus::Skipped, "{row:?}");
    assert_eq!(row.detail.as_deref(), Some(VERIFIED_VALID));
}

/// Under `--move` a track that fails to land keeps every source and
/// removes the tracks already written; once every file lands, the sources
/// go.
#[tokio::test]
async fn move_releases_a_set_only_once_every_file_landed() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_set(lib.path());
    let saturn = out.path().join("Saturn");
    // A folder where track 2 lands makes its copy fail after track 1.
    let blocker = saturn.join("Renamed Game (Track 2).bin");
    std::fs::create_dir_all(&blocker).unwrap();
    let mut req = set_request(lib.path(), out.path(), false);
    req.options.move_source = Some(true);
    req.options.on_conflict = Some("overwrite".to_string());

    let row = row_for(&run(req.clone()).await, "Orig Game.cue").clone();
    assert_eq!(row.status, FileStatus::Failed, "{row:?}");
    assert!(!saturn.join("Renamed Game (Track 1).bin").exists());
    assert!(!saturn.join("Renamed Game.cue").exists());
    assert_eq!(names(lib.path()).len(), 3, "every source stays");

    std::fs::remove_dir(&blocker).unwrap();
    let row = row_for(&run(req).await, "Orig Game.cue").clone();
    assert_eq!(row.status, FileStatus::Ok, "{row:?}");
    assert_eq!(row.action, "move");
    assert_set(&saturn, "Renamed Game");
    assert!(names(lib.path()).is_empty(), "{:?}", names(lib.path()));
}

/// A track whose output is its own source stays in place and is never
/// deleted under `--move`; only the old sheet goes.
#[tokio::test]
async fn move_keeps_a_track_that_is_its_own_output() {
    let lib = TempDir::new().unwrap();
    std::fs::write(
        lib.path().join("disc.cue"),
        SHEET.replace("Orig Game", "Game"),
    )
    .unwrap();
    std::fs::write(lib.path().join("Game (Track 1).bin"), saturn_track()).unwrap();
    std::fs::write(lib.path().join("Game (Track 2).bin"), audio_track()).unwrap();
    let mut req = organize_request(lib.path(), Some(lib.path()), false);
    req.options.no_compress = Some(true);
    req.options.output_template = Some("Game.{ext}".to_string());
    req.options.move_source = Some(true);
    req.options.on_conflict = Some("overwrite".to_string());

    let row = row_for(&run(req).await, "disc.cue").clone();

    assert_eq!(row.status, FileStatus::Ok, "{row:?}");
    assert_set(lib.path(), "Game");
    assert_eq!(names(lib.path()).len(), 3, "{:?}", names(lib.path()));
}

/// A dry run lists the set with its sheet output and writes nothing.
#[tokio::test]
async fn a_dry_run_lists_a_set_without_writing() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_set(lib.path());

    let data = run(set_request(lib.path(), out.path(), true)).await;

    let row = row_for(&data, "Orig Game.cue");
    assert_eq!(row.status, FileStatus::Ok, "{row:?}");
    assert_eq!(row.action, "copy");
    assert_eq!(row.detail.as_deref(), Some("new"));
    assert_eq!(
        row.output.as_deref(),
        Some(out.path().join("Saturn").join("Renamed Game.cue").as_path())
    );
    assert!(names(out.path()).is_empty());
}

/// A cue set staged out of an archive is copied as a set like a scanned
/// one, verified, and previewed by a dry run that writes nothing. Under
/// `--move` the archive holds several entries and is kept.
#[tokio::test]
async fn a_set_in_an_archive_is_copied_as_a_set() {
    for move_source in [false, true] {
        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        let archive = lib.path().join("Orig Game.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        let options: zip::write::SimpleFileOptions = zip::write::FileOptions::default();
        for (name, bytes) in [
            ("Orig Game.cue", SHEET.as_bytes().to_vec()),
            ("Orig Game (Track 1).bin", saturn_track()),
            ("Orig Game (Track 2).bin", audio_track()),
        ] {
            zip.start_file(name, options).unwrap();
            zip.write_all(&bytes).unwrap();
        }
        zip.finish().unwrap();
        let saturn = out.path().join("Saturn");

        let preview = run(set_request(lib.path(), out.path(), true)).await;
        let row = row_for(&preview, "Orig Game.zip");
        assert_eq!(row.status, FileStatus::Ok, "{row:?}");
        assert_eq!(
            row.output.as_deref(),
            Some(saturn.join("Renamed Game.cue").as_path())
        );
        assert!(names(out.path()).is_empty());

        let mut req = set_request(lib.path(), out.path(), false);
        req.options.move_source = Some(move_source);
        req.options.verify_after = Some(true);
        let data = run(req).await;

        let row = row_for(&data, "Orig Game.zip");
        assert_eq!(row.status, FileStatus::Ok, "{row:?}");
        assert_eq!(row.verify, Some(VerifyVerdict::Verified));
        assert_set(&saturn, "Renamed Game");
        assert_eq!(names(&saturn).len(), 3, "{:?}", names(&saturn));
        assert!(archive.exists(), "move_source: {move_source}");
    }
}

/// Under overwrite a copy that fails part way, on an unreadable second
/// track, leaves the set already at the output byte for byte.
#[cfg(unix)]
#[tokio::test]
async fn a_failed_copy_keeps_the_existing_set() {
    use std::os::unix::fs::PermissionsExt;

    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_set(lib.path());
    let saturn = out.path().join("Saturn");
    std::fs::create_dir_all(&saturn).unwrap();
    let existing = [
        ("Renamed Game.cue", RENAMED.as_bytes().to_vec()),
        ("Renamed Game (Track 1).bin", b"old track 1".to_vec()),
        ("Renamed Game (Track 2).bin", b"old track 2".to_vec()),
    ];
    for (name, bytes) in &existing {
        std::fs::write(saturn.join(name), bytes).unwrap();
    }
    let unreadable = lib.path().join("Orig Game (Track 2).bin");
    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o000)).unwrap();
    // Root reads it anyway: nothing fails then.
    if std::fs::File::open(&unreadable).is_ok() {
        return;
    }
    let mut req = set_request(lib.path(), out.path(), false);
    req.options.on_conflict = Some("overwrite".to_string());

    let row = row_for(&run(req).await, "Orig Game.cue").clone();
    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o644)).unwrap();

    assert_eq!(row.status, FileStatus::Failed, "{row:?}");
    for (name, bytes) in &existing {
        assert_eq!(&std::fs::read(saturn.join(name)).unwrap(), bytes, "{name}");
    }
    assert_eq!(names(&saturn).len(), 3, "{:?}", names(&saturn));
}

/// A track the sheet names that is no regular file (a link to a device)
/// fails the row before anything reads it, and nothing is written.
#[cfg(unix)]
#[tokio::test]
async fn a_track_that_is_no_regular_file_fails_the_row() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    std::fs::write(lib.path().join("Orig Game.cue"), SHEET).unwrap();
    std::fs::write(lib.path().join("Orig Game (Track 1).bin"), saturn_track()).unwrap();
    std::os::unix::fs::symlink("/dev/zero", lib.path().join("Orig Game (Track 2).bin")).unwrap();

    let row = row_for(
        &run(set_request(lib.path(), out.path(), false)).await,
        "Orig Game.cue",
    )
    .clone();

    assert_eq!(row.status, FileStatus::Failed, "{row:?}");
    assert!(
        row.detail
            .as_deref()
            .is_some_and(|detail| detail.contains("is not a regular file")),
        "{row:?}"
    );
    assert!(names(out.path()).is_empty());
}

/// A sheet naming more tracks than a disc holds is skipped with the reason.
#[tokio::test]
async fn a_set_with_too_many_tracks_is_skipped() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let mut sheet = String::new();
    for number in 1..=crate::disc::cd::MAX_TRACKS + 1 {
        sheet.push_str(&format!(
            "FILE \"Orig Game (Track {number}).bin\" BINARY\n  TRACK {number:02} AUDIO\n    INDEX 01 00:00:00\n"
        ));
    }
    std::fs::write(lib.path().join("Orig Game.cue"), sheet).unwrap();
    std::fs::write(lib.path().join("Orig Game (Track 1).bin"), saturn_track()).unwrap();

    let data = run(set_request(lib.path(), out.path(), false)).await;

    let row = row_for(&data, "Orig Game.cue");
    assert_eq!(row.status, FileStatus::Skipped, "{row:?}");
    assert_eq!(
        row.detail.as_deref(),
        Some("a cue or gdi set with more than 99 tracks cannot be copied")
    );
    assert!(names(out.path()).is_empty());
}

/// Under `overwrite-invalid` a set whose sheet is gone but whose stale
/// track is left is verified as broken and rewritten, and a dry run says
/// so first.
#[tokio::test]
async fn overwrite_invalid_repairs_a_set_without_its_sheet() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_set(lib.path());
    let saturn = out.path().join("Saturn");
    std::fs::create_dir_all(&saturn).unwrap();
    std::fs::write(saturn.join("Renamed Game (Track 2).bin"), b"stale").unwrap();
    let request = |dry_run| {
        let mut req = set_request(lib.path(), out.path(), dry_run);
        req.options.on_conflict = Some("overwrite-invalid".to_string());
        req
    };

    let preview = run(request(true)).await;
    let row = row_for(&preview, "Orig Game.cue");
    assert_eq!(row.status, FileStatus::Ok, "{row:?}");
    assert_eq!(row.detail.as_deref(), Some("rewrite (invalid)"));
    assert_eq!(names(&saturn).len(), 1, "a dry run writes nothing");

    let row = row_for(&run(request(false)).await, "Orig Game.cue").clone();
    assert_eq!(row.status, FileStatus::Ok, "{row:?}");
    assert_set(&saturn, "Renamed Game");
}

/// Tracks already at their outputs are their own sources, not a conflict:
/// placing a set in place under the default policy or rename writes its
/// sheet and nothing else.
#[tokio::test]
async fn tracks_in_place_are_no_conflict() {
    for policy in [None, Some("rename")] {
        let lib = TempDir::new().unwrap();
        std::fs::write(
            lib.path().join("disc.cue"),
            SHEET.replace("Orig Game", "Game"),
        )
        .unwrap();
        std::fs::write(lib.path().join("Game (Track 1).bin"), saturn_track()).unwrap();
        std::fs::write(lib.path().join("Game (Track 2).bin"), audio_track()).unwrap();
        let mut req = organize_request(lib.path(), Some(lib.path()), false);
        req.options.no_compress = Some(true);
        req.options.output_template = Some("Game.{ext}".to_string());
        req.options.on_conflict = policy.map(str::to_string);

        let row = row_for(&run(req).await, "disc.cue").clone();

        assert_eq!(row.status, FileStatus::Ok, "{policy:?}: {row:?}");
        assert_set(lib.path(), "Game");
        assert_eq!(
            names(lib.path()),
            BTreeSet::from([
                "disc.cue".to_string(),
                "Game.cue".to_string(),
                "Game (Track 1).bin".to_string(),
                "Game (Track 2).bin".to_string(),
            ]),
            "{policy:?}"
        );
    }
}

/// Under `--on-conflict overwrite` a dry run refuses a track output that is
/// another unit's source under the input, as the real run does.
#[tokio::test]
async fn a_dry_run_overwrite_refuses_a_track_like_the_real_run() {
    let lib = TempDir::new().unwrap();
    write_set(lib.path());
    let saturn = lib.path().join("Saturn");
    std::fs::create_dir_all(&saturn).unwrap();
    let foreign = saturn.join("Renamed Game (Track 2).bin");
    std::fs::write(&foreign, b"foreign").unwrap();
    let request = |dry_run| {
        let mut req = set_request(lib.path(), lib.path(), dry_run);
        req.options.on_conflict = Some("overwrite".to_string());
        req
    };

    let preview = row_for(&run(request(true)).await, "Orig Game.cue").clone();
    let row = row_for(&run(request(false)).await, "Orig Game.cue").clone();

    assert_eq!(row.status, FileStatus::Failed, "{row:?}");
    assert_eq!(preview.status, row.status, "{preview:?}");
    assert_eq!(preview.detail, row.detail);
    assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign");
    assert!(!saturn.join("Renamed Game.cue").exists());
}

/// An archived sheet naming a track outside its own folder, one track
/// twice, or a track the archive lacks fails its row in the dry run and
/// the real run alike, and nothing is written anywhere.
#[tokio::test]
async fn an_archived_set_with_unsafe_tracks_fails() {
    for (bad, detail) in [
        ("sub/x.bin", "outside its folder"),
        ("a/../y.bin", "outside its folder"),
        ("missing.bin", "holds no track missing.bin"),
        ("Orig Game (Track 1).bin", "twice"),
    ] {
        let root = TempDir::new().unwrap();
        let lib = root.path().join("lib");
        let out = root.path().join("out");
        std::fs::create_dir_all(&lib).unwrap();
        let sheet = format!(
            "FILE \"Orig Game (Track 1).bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\nFILE \"{bad}\" BINARY\n  TRACK 02 AUDIO\n    INDEX 01 00:00:00\n"
        );
        let mut zip =
            zip::ZipWriter::new(std::fs::File::create(lib.join("Orig Game.zip")).unwrap());
        let options: zip::write::SimpleFileOptions = zip::write::FileOptions::default();
        for (name, bytes) in [
            ("Orig Game.cue", sheet.into_bytes()),
            ("Orig Game (Track 1).bin", saturn_track()),
            ("sub/x.bin", audio_track()),
            ("x.bin", audio_track()),
            ("y.bin", audio_track()),
        ] {
            zip.start_file(name, options).unwrap();
            zip.write_all(&bytes).unwrap();
        }
        zip.finish().unwrap();

        for dry_run in [true, false] {
            let data = run(set_request(&lib, &out, dry_run)).await;
            let row = row_for(&data, "Orig Game.zip");
            assert_eq!(row.status, FileStatus::Failed, "{bad} {dry_run}: {row:?}");
            assert!(
                row.detail
                    .as_deref()
                    .is_some_and(|text| text.contains(detail)),
                "{bad} {dry_run}: {row:?}"
            );
        }
        assert_eq!(
            names(root.path()),
            BTreeSet::from(["lib".to_string()]),
            "{bad}"
        );
        assert_eq!(
            names(&lib),
            BTreeSet::from(["Orig Game.zip".to_string()]),
            "{bad}"
        );
    }
}
