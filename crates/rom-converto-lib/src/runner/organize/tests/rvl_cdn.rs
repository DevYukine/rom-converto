use super::*;

use crate::info::{DetectedConsole, console_label};
use crate::nintendo::rvl::test_fixtures::{WiiTicketMode, write_wii_cdn_title};
use crate::nintendo::wup::test_fixtures::{WupTicketMode, write_wup_cdn_title};

const RVL_TID: u64 = 0x0001_0001_5241_4241;
const WUP_TID: u64 = 0x0005_0000_1010_1000;

async fn run_organize(req: RunRequest) -> OrganizeData {
    let response = organize(req, &RecordingProgress::default(), CancelToken::new())
        .await
        .unwrap();
    let Some(RunData::Organize(data)) = response.data else {
        panic!("expected organize data");
    };
    data
}

fn move_request(lib: &Path, out: &Path) -> RunRequest {
    let mut req = organize_request(lib, Some(out), false);
    req.options.move_source = Some(true);
    req
}

fn wii_dir() -> &'static str {
    console_label(DetectedConsole::Rvl).unwrap()
}

fn wad(out: &Path, name: &str) -> PathBuf {
    out.join(wii_dir()).join(format!("{name}.wad"))
}

/// Zip the flat files of `dir` under `folder/`.
fn zip_title(zip_path: &Path, folder: &str, dir: &Path) {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(zip_path).unwrap());
    let opts: zip::write::SimpleFileOptions =
        zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        zip.start_file(format!("{folder}/{name}"), opts).unwrap();
        zip.write_all(&std::fs::read(&path).unwrap()).unwrap();
    }
    zip.finish().unwrap();
}

/// A `.wad` starts with the installable header and is not empty.
fn assert_installable_wad(path: &Path) {
    let bytes = std::fs::read(path).unwrap_or_else(|err| panic!("{path:?}: {err}"));
    assert!(bytes.len() > 0x40, "{path:?}");
    assert_eq!(bytes[..8], [0x00, 0x00, 0x00, 0x20, 0x49, 0x73, 0x00, 0x00]);
}

#[tokio::test]
async fn a_wii_cdn_folder_becomes_one_wad_in_the_wii_folder() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let folder = lib.path().join("Cool Game");
    write_wii_cdn_title(&folder, RVL_TID, WiiTicketMode::Ticket);

    let data = run_organize(organize_request(lib.path(), Some(out.path()), false)).await;

    assert_installable_wad(&wad(out.path(), "Cool Game"));
    assert_eq!(data.failed, 0, "{:?}", data.rows);
    assert_eq!(data.rows.len(), 1, "{:?}", data.rows);
    assert_eq!(data.rows[0].status, FileStatus::Ok, "{:?}", data.rows);
    assert_eq!(
        data.rows[0].output.as_deref(),
        Some(wad(out.path(), "Cool Game").as_path())
    );
    assert!(folder.join("tmd").exists(), "copy mode keeps the source");
    assert!(folder.join("cetk").exists());
}

#[tokio::test]
async fn a_zip_holding_one_wii_title_becomes_one_wad() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let stage = TempDir::new().unwrap();
    write_wii_cdn_title(stage.path(), RVL_TID, WiiTicketMode::Ticket);
    zip_title(
        &lib.path().join("Cool Game.zip"),
        "Inner Name",
        stage.path(),
    );

    let data = run_organize(organize_request(lib.path(), Some(out.path()), false)).await;

    let row = row_for(&data, "Cool Game.zip");
    assert_eq!(row.status, FileStatus::Ok, "{:?}", row.detail);
    assert_installable_wad(&wad(out.path(), "Cool Game"));
    assert!(lib.path().join("Cool Game.zip").exists());
}

#[tokio::test]
async fn a_wii_title_becomes_a_wad_beside_a_wii_u_title_that_still_becomes_a_wua() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_wii_cdn_title(
        &lib.path().join("Wii Game"),
        RVL_TID,
        WiiTicketMode::NoTicketDerivedKey,
    );
    write_wup_cdn_title(
        &lib.path().join("Wii U Game"),
        WUP_TID,
        WupTicketMode::Ticket,
        true,
    );

    let data = run_organize(organize_request(lib.path(), Some(out.path()), false)).await;

    assert_installable_wad(&wad(out.path(), "Wii Game"));
    let wua = out
        .path()
        .join(console_label(DetectedConsole::Wup).unwrap())
        .join("Wii U Game.wua");
    assert!(
        std::fs::metadata(&wua).is_ok_and(|meta| meta.len() > 0),
        "{:?}",
        data.rows
    );
    assert_eq!(data.failed, 0, "{:?}", data.rows);
    assert_eq!(data.rows.len(), 2, "{:?}", data.rows);
}

#[tokio::test]
async fn move_removes_a_wii_cdn_folder_and_a_wii_title_zip_after_the_wad_exists() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let folder = lib.path().join("Folder Game");
    write_wii_cdn_title(&folder, RVL_TID, WiiTicketMode::Ticket);
    let stage = TempDir::new().unwrap();
    write_wii_cdn_title(stage.path(), RVL_TID + 1, WiiTicketMode::Ticket);
    let zip = lib.path().join("Zip Game.zip");
    zip_title(&zip, "Zip Game", stage.path());

    let data = run_organize(move_request(lib.path(), out.path())).await;

    assert_eq!(data.failed, 0, "{:?}", data.rows);
    assert_installable_wad(&wad(out.path(), "Folder Game"));
    assert_installable_wad(&wad(out.path(), "Zip Game"));
    for name in ["tmd", "cetk", "00000000", "0000000a", "00000003"] {
        assert!(!folder.join(name).exists(), "{name} was not removed");
    }
    assert!(!zip.exists());
}

#[tokio::test]
async fn move_keeps_notes_in_a_wii_cdn_folder() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let folder = lib.path().join("Cool Game");
    write_wii_cdn_title(&folder, RVL_TID, WiiTicketMode::Ticket);
    std::fs::write(folder.join("notes.txt"), b"keep me").unwrap();

    run_organize(move_request(lib.path(), out.path())).await;

    assert_installable_wad(&wad(out.path(), "Cool Game"));
    assert_eq!(std::fs::read(folder.join("notes.txt")).unwrap(), b"keep me");
    assert!(!folder.join("tmd").exists());
}

#[tokio::test]
async fn move_keeps_the_decrypted_twin_in_a_wii_cdn_folder() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let folder = lib.path().join("Cool Game");
    write_wii_cdn_title(&folder, RVL_TID, WiiTicketMode::Ticket);
    std::fs::write(folder.join("0000000a.app"), vec![0xEE; 4147]).unwrap();

    let data = run_organize(move_request(lib.path(), out.path())).await;

    assert_eq!(data.failed, 0, "{:?}", data.rows);
    assert_installable_wad(&wad(out.path(), "Cool Game"));
    assert_eq!(
        std::fs::read(folder.join("0000000a.app")).unwrap(),
        vec![0xEE; 4147]
    );
    for name in ["tmd", "cetk", "00000000", "0000000a", "00000003"] {
        assert!(!folder.join(name).exists(), "{name} was not removed");
    }
}

#[tokio::test]
async fn move_keeps_a_wii_title_zip_with_an_extra_entry() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let stage = TempDir::new().unwrap();
    write_wii_cdn_title(stage.path(), RVL_TID, WiiTicketMode::Ticket);
    std::fs::write(stage.path().join("readme.txt"), b"hello").unwrap();
    let zip = lib.path().join("Cool Game.zip");
    zip_title(&zip, "Cool Game", stage.path());

    let data = run_organize(move_request(lib.path(), out.path())).await;

    let row = row_for(&data, "Cool Game.zip");
    assert_eq!(row.status, FileStatus::Ok, "{:?}", row.detail);
    assert_installable_wad(&wad(out.path(), "Cool Game"));
    assert!(zip.exists());
}
