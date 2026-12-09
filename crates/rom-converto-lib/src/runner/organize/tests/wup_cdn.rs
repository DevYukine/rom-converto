use super::*;

use crate::info::{DetectedConsole, console_label};
use crate::nintendo::ctr::test_fixtures::write_encrypted_cdn_title;
use crate::nintendo::wup::test_fixtures::{WupTicketMode, write_wup_cdn_title};

const WUP_TID: u64 = 0x0005_0000_1010_1000;
const CTR_TID: u64 = 0x0004_0000_0003_0000;

async fn run_organize(req: RunRequest) -> OrganizeData {
    let response = organize(req, &RecordingProgress::default(), CancelToken::new())
        .await
        .unwrap();
    let Some(RunData::Organize(data)) = response.data else {
        panic!("expected organize data");
    };
    data
}

/// Every file under `dir`, relative and sorted.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                out.push(path.strip_prefix(root).unwrap().to_path_buf());
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

fn paths(items: &[&str]) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = items.iter().map(PathBuf::from).collect();
    paths.sort();
    paths
}

/// Zip the files of each `(title folder name, dir)` under that folder name.
fn zip_titles(zip_path: &Path, titles: &[(&str, &Path)]) {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(zip_path).unwrap());
    let opts: zip::write::SimpleFileOptions =
        zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, dir) in titles {
        for rel in files_under(dir) {
            zip.start_file(format!("{name}/{}", rel.display()), opts)
                .unwrap();
            zip.write_all(&std::fs::read(dir.join(&rel)).unwrap())
                .unwrap();
        }
    }
    zip.finish().unwrap();
}

fn wiiu_dir() -> &'static str {
    console_label(DetectedConsole::Wup).unwrap()
}

#[tokio::test]
async fn a_wii_u_cdn_folder_becomes_one_wua_and_none_of_its_files_are_stray_rows() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let folder = lib.path().join("Cool Game");
    write_wup_cdn_title(&folder, WUP_TID, WupTicketMode::Ticket, true);

    let data = run_organize(organize_request(lib.path(), Some(out.path()), false)).await;

    let wua = format!("{}/Cool Game.wua", wiiu_dir());
    assert_eq!(files_under(out.path()), paths(&[&wua]));
    assert!(
        std::fs::metadata(out.path().join(&wua)).is_ok_and(|meta| meta.len() > 0),
        "{:?}",
        data.rows
    );
    assert_eq!(data.failed, 0, "{:?}", data.rows);
    assert_eq!(data.rows.len(), 1, "{:?}", data.rows);
    assert_eq!(data.rows[0].status, FileStatus::Ok, "{:?}", data.rows);
    assert_eq!(
        data.rows[0].output.as_deref(),
        Some(out.path().join(&wua).as_path())
    );
}

#[tokio::test]
async fn a_zip_holding_one_wii_u_title_becomes_one_wua() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let stage = TempDir::new().unwrap();
    write_wup_cdn_title(
        &stage.path().join("t"),
        WUP_TID,
        WupTicketMode::Ticket,
        true,
    );
    zip_titles(
        &lib.path().join("Cool Game.zip"),
        &[("Inner Name", &stage.path().join("t"))],
    );

    let data = run_organize(organize_request(lib.path(), Some(out.path()), false)).await;

    let row = row_for(&data, "Cool Game.zip");
    assert_eq!(row.status, FileStatus::Ok, "{:?}", row.detail);
    let wua = format!("{}/Cool Game.wua", wiiu_dir());
    assert_eq!(files_under(out.path()), paths(&[&wua]));
    assert!(lib.path().join("Cool Game.zip").exists());
}

#[tokio::test]
async fn a_3ds_cdn_folder_still_becomes_a_zcia_beside_a_wii_u_one() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_wup_cdn_title(
        &lib.path().join("Wii U Game"),
        WUP_TID,
        WupTicketMode::Ticket,
        true,
    );
    write_encrypted_cdn_title(&lib.path().join("3DS Game"), CTR_TID, 0, true);

    let data = run_organize(organize_request(lib.path(), Some(out.path()), false)).await;

    let wua = format!("{}/Wii U Game.wua", wiiu_dir());
    assert_eq!(
        files_under(out.path()),
        paths(&["3DS/3DS Game.zcia", &wua]),
        "{:?}",
        data.rows
    );
    assert_eq!(data.failed, 0, "{:?}", data.rows);
}

/// Under `no_decrypt` a 3DS CDN title becomes an encrypted `.cia`, under
/// `no_compress` alone a decrypted one, and a Wii U one, which only
/// converts to a decrypted, compressed WUA, is skipped naming the flag.
#[tokio::test]
async fn no_decrypt_or_no_compress_keeps_a_3ds_cdn_title_a_cia_and_skips_a_wii_u_one() {
    for (no_decrypt, no_compress, encrypted, skip_flag) in [
        (true, false, true, "--no-decrypt"),
        (false, true, false, "--no-compress"),
        (true, true, true, "--no-decrypt"),
    ] {
        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        write_wup_cdn_title(
            &lib.path().join("Wii U Game"),
            WUP_TID,
            WupTicketMode::Ticket,
            true,
        );
        write_encrypted_cdn_title(&lib.path().join("3DS Game"), CTR_TID, 0, true);
        let mut req = organize_request(lib.path(), Some(out.path()), false);
        req.options.no_decrypt = Some(no_decrypt);
        req.options.no_compress = Some(no_compress);

        let data = run_organize(req).await;

        assert_eq!(
            files_under(out.path()),
            paths(&["3DS/3DS Game.cia"]),
            "{skip_flag}: {:?}",
            data.rows
        );
        assert_eq!(data.failed, 0, "{:?}", data.rows);
        let info = crate::info::read_info(
            &out.path().join("3DS/3DS Game.cia"),
            &crate::info::InfoOptions::default(),
        )
        .unwrap();
        let crate::info::InfoResult::Ctr(ctr) = info else {
            panic!("expected 3DS info, got {info:?}");
        };
        assert!(
            !ctr.cia_contents.is_empty()
                && ctr
                    .cia_contents
                    .iter()
                    .all(|content| content.encrypted == encrypted),
            "{no_decrypt} {no_compress}: {:?}",
            ctr.cia_contents
        );
        let wup = data
            .rows
            .iter()
            .find(|row| row.input.starts_with(lib.path().join("Wii U Game")))
            .expect("a row for the Wii U title");
        assert_eq!(wup.status, FileStatus::Skipped, "{wup:?}");
        assert!(
            wup.detail.as_deref().is_some_and(|d| d.contains(skip_flag)),
            "{wup:?}"
        );
    }
}

#[tokio::test]
async fn a_zip_holding_a_3ds_and_a_wii_u_title_is_skipped_and_writes_nothing() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let stage = TempDir::new().unwrap();
    let (wup, ctr) = (stage.path().join("wup"), stage.path().join("ctr"));
    write_wup_cdn_title(&wup, WUP_TID, WupTicketMode::Ticket, true);
    write_encrypted_cdn_title(&ctr, CTR_TID, 0, true);
    zip_titles(&lib.path().join("Mixed.zip"), &[("W", &wup), ("C", &ctr)]);

    let data = run_organize(organize_request(lib.path(), Some(out.path()), false)).await;

    let row = row_for(&data, "Mixed.zip");
    assert_eq!(row.status, FileStatus::Skipped, "{row:?}");
    assert!(row.detail.is_some(), "a skip names its reason");
    assert!(files_under(out.path()).is_empty());
    assert!(lib.path().join("Mixed.zip").exists());
}

#[tokio::test]
async fn a_wii_u_cdn_folder_with_the_canonical_names_becomes_one_wua() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_wup_cdn_title(
        &lib.path().join("Cool Game"),
        WUP_TID,
        WupTicketMode::Ticket,
        false,
    );

    let data = run_organize(organize_request(lib.path(), Some(out.path()), false)).await;

    let wua = format!("{}/Cool Game.wua", wiiu_dir());
    assert_eq!(files_under(out.path()), paths(&[&wua]), "{:?}", data.rows);
    assert_eq!(data.failed, 0, "{:?}", data.rows);
    assert_eq!(data.rows.len(), 1, "{:?}", data.rows);
    assert_eq!(data.rows[0].status, FileStatus::Ok, "{:?}", data.rows);
}

#[tokio::test]
async fn move_removes_a_clean_wii_u_cdn_folder_after_the_wua_exists() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let folder = lib.path().join("Cool Game");
    write_wup_cdn_title(&folder, WUP_TID, WupTicketMode::Ticket, true);

    let mut req = organize_request(lib.path(), Some(out.path()), false);
    req.options.move_source = Some(true);
    run_organize(req).await;

    let wua = format!("{}/Cool Game.wua", wiiu_dir());
    assert_eq!(files_under(out.path()), paths(&[&wua]));
    for name in [
        "tmd",
        "cetk",
        "00000000",
        "00000000.h3",
        "00000001",
        "00000001.h3",
    ] {
        assert!(!folder.join(name).exists(), "{name} was not removed");
    }
}

#[tokio::test]
async fn move_keeps_notes_in_a_wii_u_cdn_folder() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let folder = lib.path().join("Cool Game");
    write_wup_cdn_title(&folder, WUP_TID, WupTicketMode::Ticket, true);
    std::fs::write(folder.join("notes.txt"), b"keep me").unwrap();

    let mut req = organize_request(lib.path(), Some(out.path()), false);
    req.options.move_source = Some(true);
    run_organize(req).await;

    let wua = format!("{}/Cool Game.wua", wiiu_dir());
    assert_eq!(files_under(out.path()), paths(&[&wua]));
    assert_eq!(std::fs::read(folder.join("notes.txt")).unwrap(), b"keep me");
}
