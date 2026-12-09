use super::*;

use crate::info::{DetectedConsole, console_label};
use crate::nintendo::wup::test_fixtures::{WupTicketMode, write_wup_cdn_title};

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

fn wua(out: &Path, name: &str) -> PathBuf {
    out.join(console_label(DetectedConsole::Wup).unwrap())
        .join(format!("{name}.wua"))
}

/// Zip the files of `dir` under `folder/`, plus each extra `(name, bytes)`.
fn zip_title(zip_path: &Path, folder: &str, dir: &Path, extra: &[(&str, &[u8])]) {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(zip_path).unwrap());
    let opts: zip::write::SimpleFileOptions =
        zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        zip.start_file(format!("{folder}/{name}"), opts).unwrap();
        zip.write_all(&std::fs::read(&path).unwrap()).unwrap();
    }
    for (name, bytes) in extra {
        zip.start_file(*name, opts).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
}

#[tokio::test]
async fn move_leaves_the_files_a_wua_does_not_pack_in_a_wii_u_cdn_folder() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let old_tmd = lib.path().join("Old TMD");
    write_wup_cdn_title(&old_tmd, WUP_TID, WupTicketMode::Ticket, true);
    std::fs::copy(old_tmd.join("tmd"), old_tmd.join("tmd.31")).unwrap();
    let twin = lib.path().join("Twin");
    write_wup_cdn_title(&twin, WUP_TID + 0x100, WupTicketMode::Ticket, false);
    std::fs::copy(twin.join("00000001.app"), twin.join("00000001")).unwrap();
    let hashes = lib.path().join("Unlisted Hashes");
    write_wup_cdn_title(&hashes, WUP_TID + 0x200, WupTicketMode::Ticket, true);
    std::fs::write(hashes.join("00000002.h3"), [7u8; 20]).unwrap();
    let extras = [
        (
            old_tmd.join("tmd.31"),
            std::fs::read(old_tmd.join("tmd")).unwrap(),
        ),
        (
            twin.join("00000001"),
            std::fs::read(twin.join("00000001.app")).unwrap(),
        ),
        (hashes.join("00000002.h3"), vec![7u8; 20]),
    ];

    let data = run_organize(move_request(lib.path(), out.path())).await;

    assert_eq!(data.failed, 0, "{:?}", data.rows);
    for name in ["Old TMD", "Twin", "Unlisted Hashes"] {
        assert!(wua(out.path(), name).exists(), "{name}: {:?}", data.rows);
    }
    for (path, bytes) in extras {
        assert_eq!(std::fs::read(&path).ok(), Some(bytes), "{path:?}");
    }
}

#[tokio::test]
async fn move_removes_a_clean_wii_u_title_zip() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let stage = TempDir::new().unwrap();
    write_wup_cdn_title(stage.path(), WUP_TID, WupTicketMode::Ticket, true);
    let zip = lib.path().join("Cool Game.zip");
    zip_title(&zip, "Cool Game", stage.path(), &[]);

    let data = run_organize(move_request(lib.path(), out.path())).await;

    let row = row_for(&data, "Cool Game.zip");
    assert_eq!(row.status, FileStatus::Ok, "{:?}", row.detail);
    assert!(wua(out.path(), "Cool Game").exists());
    assert!(!zip.exists());
}

#[tokio::test]
async fn move_keeps_a_wii_u_title_zip_with_an_entry_the_wua_does_not_pack() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let stage = TempDir::new().unwrap();
    write_wup_cdn_title(stage.path(), WUP_TID, WupTicketMode::Ticket, true);
    std::fs::copy(stage.path().join("tmd"), stage.path().join("tmd.31")).unwrap();
    let zip = lib.path().join("Cool Game.zip");
    zip_title(&zip, "Cool Game", stage.path(), &[]);

    let data = run_organize(move_request(lib.path(), out.path())).await;

    let row = row_for(&data, "Cool Game.zip");
    assert_eq!(row.status, FileStatus::Ok, "{:?}", row.detail);
    assert!(wua(out.path(), "Cool Game").exists());
    assert!(zip.exists());
}

#[tokio::test]
async fn a_loadiine_title_folder_is_no_wii_u_cdn_title() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let stage = TempDir::new().unwrap();
    write_wup_cdn_title(stage.path(), WUP_TID, WupTicketMode::Ticket, false);
    let title = lib.path().join("Loadiine Game");
    for dir in ["code", "content", "meta"] {
        std::fs::create_dir_all(title.join(dir)).unwrap();
    }
    for name in ["title.tmd", "title.tik"] {
        std::fs::copy(stage.path().join(name), title.join("code").join(name)).unwrap();
    }
    std::fs::write(title.join("code/app.xml"), b"<app></app>").unwrap();
    std::fs::write(title.join("code/cos.xml"), b"<app></app>").unwrap();
    std::fs::write(title.join("code/title.cert"), [0u8; 64]).unwrap();
    std::fs::write(title.join("content/x"), b"x").unwrap();
    std::fs::write(title.join("meta/meta.xml"), b"<menu></menu>").unwrap();

    let data = run_organize(organize_request(lib.path(), Some(out.path()), false)).await;

    assert!(
        data.rows.iter().all(|row| row.action != "wup.cdn_to_wua"),
        "{:?}",
        data.rows
    );
    assert_eq!(data.failed, 0, "{:?}", data.rows);
}
