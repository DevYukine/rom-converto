use super::*;

use crate::nintendo::ctr::test_fixtures::write_cdn_title;
use crate::runner::plan_entry::{PlanStatus, plan_entries};

const CTR_TID: u64 = 0x0004_0000_0003_0000;
const CTR_UPDATE_TID: u64 = 0x0004_000E_0003_0000;

async fn run_organize(req: RunRequest) -> RunResponse {
    organize(req, &RecordingProgress::default(), CancelToken::new())
        .await
        .unwrap()
}

fn organize_data(response: &RunResponse) -> &OrganizeData {
    let Some(RunData::Organize(data)) = &response.data else {
        panic!("expected organize data");
    };
    data
}

/// The row that stands for the game folder `dir`. A CDN title's row is named
/// after its TMD, so folder rows are found by the folder they carry.
fn row_for_folder<'a>(data: &'a OrganizeData, dir: &Path) -> &'a OrganizeRow {
    data.rows
        .iter()
        .find(|row| {
            row.folder
                .as_ref()
                .is_some_and(|folder| folder.path.as_path() == dir)
        })
        .unwrap_or_else(|| panic!("no row for folder {}: {:?}", dir.display(), data.rows))
}

fn write_file(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// A loadiine game folder: the three files the layout is recognized by,
/// plus two content files.
fn write_loadiine_folder(dir: &Path) {
    for name in [
        "meta/meta.xml",
        "code/app.xml",
        "code/cos.xml",
        "content/a.bin",
        "content/b.bin",
    ] {
        write_file(&dir.join(name), b"loadiine");
    }
}

/// A 3DS CDN folder `Game` with an unlisted content and a certificate, and
/// a ticket `Game.tik` beside it. Returns the folder.
fn write_game_with_leftovers(lib: &Path) -> PathBuf {
    let game = lib.join("Game");
    write_cdn_title(&game, CTR_TID);
    write_file(&game.join("00000019"), b"unlisted content");
    write_file(&game.join("title.cert"), b"certificate");
    write_file(&lib.join("Game.tik"), b"ticket");
    game
}

/// The sum of the steps reported in `events`.
fn steps(events: &[ProgressEvent]) -> u64 {
    events
        .iter()
        .filter_map(|event| match event {
            ProgressEvent::Advance { delta, .. } => Some(*delta),
            _ => None,
        })
        .sum()
}

/// Each game folder is one entry: exactly one row sits under its path, and
/// that row counts the folder's five files.
fn assert_one_entry_per_game(data: &OrganizeData, games: &[&Path]) {
    for &game in games {
        let under = data
            .rows
            .iter()
            .filter(|row| row.input.starts_with(game))
            .count();
        assert_eq!(under, 1, "{}: {:?}", game.display(), data.rows);
        let row = row_for_folder(data, game);
        assert_eq!(
            row.folder.as_ref().map(|folder| folder.files),
            Some(5),
            "{row:?}"
        );
    }
}

/// A stray file has its own row, or the row of the folder it sits in does.
fn stray_is_covered(data: &OrganizeData, stray: &Path, dir: &Path) -> bool {
    data.rows.iter().any(|row| {
        row.input.as_path() == stray
            || row
                .folder
                .as_ref()
                .is_some_and(|folder| folder.path.as_path() == dir)
    })
}

#[tokio::test]
async fn a_3ds_cdn_folder_with_leftovers_is_one_dry_run_row() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let game = write_game_with_leftovers(lib.path());

    let response = run_organize(organize_request(lib.path(), Some(out.path()), true)).await;
    let data = organize_data(&response);

    assert_eq!(data.rows.len(), 1, "{:?}", data.rows);
    let row = &data.rows[0];
    assert_eq!(row.status, FileStatus::Ok, "{row:?}");
    let folder = row.folder.as_ref().expect("the row names its game folder");
    assert_eq!(folder.path, game);
    assert_eq!(folder.files, 6);
    assert_eq!(folder.unused, 3);
    assert_eq!((data.ok, data.skipped), (1, 0));
    assert_eq!(response.totals.as_ref().unwrap().total_files, 1);
    assert_eq!(response.records.len(), 1);
}

#[tokio::test]
async fn a_real_run_keeps_a_row_for_each_leftover_of_a_cdn_folder() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_game_with_leftovers(lib.path());

    let response = run_organize(organize_request(lib.path(), Some(out.path()), false)).await;
    let data = organize_data(&response);

    let mut rows: Vec<(PathBuf, FileStatus)> = data
        .rows
        .iter()
        .map(|row| {
            let input = row.input.strip_prefix(lib.path()).unwrap();
            (input.to_path_buf(), row.status)
        })
        .collect();
    // The TMD row fails: its content is not an NCCH, so decrypting it cannot succeed.
    let mut expected = vec![
        (PathBuf::from("Game/00000019"), FileStatus::Skipped),
        (PathBuf::from("Game/title.cert"), FileStatus::Skipped),
        (PathBuf::from("Game/tmd"), FileStatus::Failed),
        (PathBuf::from("Game.tik"), FileStatus::Skipped),
    ];
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    expected.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(rows, expected, "{:?}", data.rows);
    assert!(
        data.rows.iter().all(|row| row.folder.is_none()),
        "{:?}",
        data.rows
    );
}

#[tokio::test]
async fn a_clean_3ds_cdn_folder_is_one_dry_run_row_with_no_unused_files() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let game = lib.path().join("Clean Game");
    write_cdn_title(&game, CTR_TID);

    let response = run_organize(organize_request(lib.path(), Some(out.path()), true)).await;
    let data = organize_data(&response);

    assert_eq!(data.rows.len(), 1, "{:?}", data.rows);
    let folder = data.rows[0]
        .folder
        .as_ref()
        .expect("the row names its game folder");
    assert_eq!(folder.path, game);
    assert_eq!(folder.files, 3);
    assert_eq!(folder.unused, 0);
}

#[tokio::test]
async fn an_extracted_game_folder_is_one_skipped_dry_run_row() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let folder = lib.path().join("Extracted Game");
    write_loadiine_folder(&folder);

    let response = run_organize(organize_request(lib.path(), Some(out.path()), true)).await;
    let data = organize_data(&response);

    assert_eq!(data.rows.len(), 1, "{:?}", data.rows);
    let row = &data.rows[0];
    assert_eq!(row.status, FileStatus::Skipped, "{row:?}");
    assert_eq!(row.action, "skip", "{row:?}");
    assert_eq!(row.input, folder);
    let info = row.folder.as_ref().expect("the row names its game folder");
    assert_eq!(info.path, folder);
    assert_eq!(info.files, 5);
}

#[tokio::test]
async fn a_folder_of_unrecognized_files_is_one_skipped_row_beside_root_files() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let saves = lib.path().join("Saves");
    write_file(&saves.join("slot1.sav"), b"save");
    write_file(&saves.join("nested/slot2.sav"), b"save");
    write_file(&saves.join("nested/deeper/slot3.sav"), b"save");
    write_file(&lib.path().join("notes.txt"), b"notes");

    let response = run_organize(organize_request(lib.path(), Some(out.path()), true)).await;
    let data = organize_data(&response);

    assert_eq!(data.rows.len(), 2, "{:?}", data.rows);
    let folder_row = row_for_folder(data, &saves);
    assert_eq!(folder_row.status, FileStatus::Skipped, "{folder_row:?}");
    let notes = row_for(data, "notes.txt");
    assert!(notes.folder.is_none(), "{notes:?}");
}

#[tokio::test]
async fn a_cdn_update_inside_a_cdn_folder_keeps_its_own_row() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let game = lib.path().join("Game");
    write_cdn_title(&game, CTR_TID);
    write_file(&game.join("00000019"), b"unlisted content");
    let update = game.join("Update");
    write_cdn_title(&update, CTR_UPDATE_TID);
    write_file(&update.join("00000019"), b"unlisted content");

    let response = run_organize(organize_request(lib.path(), Some(out.path()), true)).await;
    let data = organize_data(&response);

    assert_eq!(data.rows.len(), 2, "{:?}", data.rows);
    for dir in [&game, &update] {
        let row = row_for_folder(data, dir);
        assert_eq!(
            row.folder.as_ref().map(|folder| folder.unused),
            Some(1),
            "{row:?}"
        );
    }
}

#[tokio::test]
async fn a_stray_default_xbe_in_the_root_does_not_swallow_game_folders() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_file(&lib.path().join("default.xbe"), b"xbe");
    let cdn = lib.path().join("Cool Game");
    write_cdn_title(&cdn, CTR_TID);
    let loadiine = lib.path().join("Extracted Game");
    write_loadiine_folder(&loadiine);

    let response = run_organize(organize_request(lib.path(), Some(out.path()), true)).await;
    let data = organize_data(&response);

    row_for_folder(data, &cdn);
    row_for_folder(data, &loadiine);
}

#[tokio::test]
async fn a_file_inside_an_extracted_game_keeps_its_own_row() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let folder = lib.path().join("Extracted Game");
    write_loadiine_folder(&folder);
    write_file(&folder.join("content/extra.gba"), b"gba");

    let response = run_organize(organize_request(lib.path(), Some(out.path()), true)).await;
    let data = organize_data(&response);

    assert_eq!(data.rows.len(), 2, "{:?}", data.rows);
    row_for_folder(data, &folder);
    let gba = row_for(data, "extra.gba");
    assert_ne!(gba.action, "skip", "{gba:?}");
    assert!(gba.folder.is_none(), "{gba:?}");
}

#[tokio::test]
async fn a_dry_run_steps_progress_once_per_unit_before_it_finishes() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    for name in ["a.txt", "b.txt", "c.txt"] {
        write_file(&lib.path().join(name), b"text");
    }
    let progress = RecordingProgress::default();

    organize(
        organize_request(lib.path(), Some(out.path()), true),
        &progress,
        CancelToken::new(),
    )
    .await
    .unwrap();
    let events = progress.take_events();

    let Some((total, label)) = events.iter().find_map(|event| match event {
        ProgressEvent::Start { total, message } => Some((*total, message.as_str())),
        _ => None,
    }) else {
        panic!("no start event: {events:?}");
    };
    assert_eq!(label, "Reading games", "{events:?}");
    assert_eq!(total, 3, "{events:?}");
    let finish = events
        .iter()
        .position(|event| matches!(event, ProgressEvent::Finish))
        .expect("a finish event");
    let stepped = steps(&events[..finish]);
    assert_eq!(stepped, total, "{events:?}");

    let checked = events
        .iter()
        .position(|event| {
            matches!(event, ProgressEvent::Phase { message } if message.as_str() == "Checking the output folder")
        })
        .expect("the dry run announces the output folder check");
    assert_eq!(steps(&events[..checked]), total, "{events:?}");
    assert!(
        !events[checked..]
            .iter()
            .any(|event| matches!(event, ProgressEvent::Advance { .. })),
        "{events:?}"
    );
}

#[tokio::test]
async fn plan_entries_lists_each_game_folder_and_unrecognized_file_once() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let game = write_game_with_leftovers(lib.path());
    let readme = lib.path().join("readme.txt");
    write_file(&readme, b"read me");

    let response = run_organize(organize_request(lib.path(), Some(out.path()), true)).await;
    let entries = plan_entries(&response);

    assert_eq!(entries.len(), 2, "{entries:?}");
    let title = entries
        .iter()
        .find(|entry| entry.source == game)
        .unwrap_or_else(|| panic!("{entries:?}"));
    assert_eq!(title.status, PlanStatus::Write, "{title:?}");
    assert_eq!(title.files, Some(6), "{title:?}");
    let output = title.output.as_ref().expect("the title has an output");
    assert_eq!(output.extension().and_then(|e| e.to_str()), Some("zcia"));
    assert!(
        !title.label.contains("ctr.") && !title.label.contains('_'),
        "{}",
        title.label
    );

    let entry = entries
        .iter()
        .find(|entry| entry.source == readme)
        .unwrap_or_else(|| panic!("{entries:?}"));
    assert_eq!(entry.status, PlanStatus::Skip, "{entry:?}");
    assert_eq!(entry.label, "Not recognized", "{entry:?}");
    assert_eq!(entry.output, None, "{entry:?}");
}

#[tokio::test]
async fn plan_entries_marks_a_dry_run_overwrite_as_attention() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let game = lib.path().join("Game");
    write_cdn_title(&game, CTR_TID);
    let existing = out.path().join("3DS/Game.zcia");
    write_file(&existing, b"old output");

    let mut req = organize_request(lib.path(), Some(out.path()), true);
    req.options.on_conflict = Some("overwrite".to_string());
    let response = run_organize(req).await;
    let entries = plan_entries(&response);

    let title = entries
        .iter()
        .find(|entry| entry.source == game)
        .unwrap_or_else(|| panic!("{entries:?}"));
    assert_eq!(title.status, PlanStatus::Attention, "{title:?}");
    assert_eq!(title.output, Some(existing), "{title:?}");
}

#[tokio::test]
async fn a_stray_xbe_in_the_root_keeps_each_extracted_game_its_own_entry() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let first = lib.path().join("First Title");
    let second = lib.path().join("Second Title");
    write_loadiine_folder(&first);
    write_loadiine_folder(&second);
    let stray = lib.path().join("default.xbe");
    write_file(&stray, b"xbe");

    let response = run_organize(organize_request(lib.path(), Some(out.path()), true)).await;
    let data = organize_data(&response);

    assert_one_entry_per_game(data, &[first.as_path(), second.as_path()]);
    assert!(
        stray_is_covered(data, &stray, lib.path()),
        "{:?}",
        data.rows
    );
}

#[tokio::test]
async fn a_stray_xbe_in_a_games_folder_keeps_each_extracted_game_its_own_entry() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let games = lib.path().join("games");
    let first = games.join("First Title");
    let second = games.join("Second Title");
    write_loadiine_folder(&first);
    write_loadiine_folder(&second);
    let stray = games.join("default.xbe");
    write_file(&stray, b"xbe");

    let response = run_organize(organize_request(lib.path(), Some(out.path()), true)).await;
    let data = organize_data(&response);

    assert_one_entry_per_game(data, &[first.as_path(), second.as_path()]);
    assert!(stray_is_covered(data, &stray, &games), "{:?}", data.rows);
}

#[tokio::test]
async fn a_dry_run_announces_reading_patches_when_patches_are_given() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let patches = TempDir::new().unwrap();
    let bytes: &[u8] = b"gba";
    write_file(&lib.path().join("Kept Game (USA).gba"), bytes);
    let crc = crate::util::hash::CRC32.checksum(bytes);
    let mut ips = b"PATCH".to_vec();
    ips.extend_from_slice(&[0, 0, 0, 0, 4]);
    ips.extend_from_slice(b"ZZZZ");
    ips.extend_from_slice(b"EOF");
    write_file(&patches.path().join(format!("Hack [{crc:08X}].ips")), &ips);

    let mut req = organize_request(lib.path(), Some(out.path()), true);
    req.options.patch = Some(vec![patches.path().to_path_buf()]);
    let progress = RecordingProgress::default();
    organize(req, &progress, CancelToken::new()).await.unwrap();
    let events = progress.take_events();

    assert!(
        events.iter().any(|event| {
            matches!(event, ProgressEvent::Phase { message } if message.as_str() == "Reading patches")
        }),
        "{events:?}"
    );
}
