use super::*;

use crate::nintendo::ctr::bundle::{bundle_async, list_bundle, plan_bundle};
use crate::nintendo::ctr::models::cia::CiaFile;
#[cfg(feature = "embedded-keys")]
use crate::nintendo::ctr::test_fixtures::{
    make_encrypted_fake_ncsd, write_cdn_title, write_encrypted_cdn_title, write_encrypted_cia,
    write_undecryptable_cia,
};
use crate::nintendo::ctr::test_fixtures::{make_fake_ncsd, write_synth_cia};

const BASE_TID: u64 = 0x0004_0000_0003_0000;
const UPDATE_TID: u64 = 0x0004_000E_0003_0000;
const DLC_TID: u64 = 0x0004_008C_0003_0000;
const VER_BASE: u16 = 0x0000;
const VER_DLC: u16 = 0x0100;
const VER_OLD: u16 = 0x0100;
const VER1: u16 = 0x0400;
const VER2: u16 = 0x0800;

/// An organize request with the `bundle` toggle on. `RunOptions` denies
/// unknown fields, so the toggle goes through serde and the request
/// compiles before the field exists.
fn bundle_request(input: &Path, output_dir: &Path, dry_run: bool) -> RunRequest {
    let mut req = organize_request(input, Some(output_dir), dry_run);
    let mut options = serde_json::to_value(&req.options).unwrap();
    options["bundle"] = serde_json::Value::Bool(true);
    req.options = serde_json::from_value(options).expect("RunOptions accepts the bundle toggle");
    req
}

async fn run_organize(req: RunRequest) -> OrganizeData {
    let response = organize(req, &RecordingProgress::default(), CancelToken::new())
        .await
        .unwrap();
    let Some(RunData::Organize(data)) = response.data else {
        panic!("expected organize data");
    };
    data
}

#[cfg(feature = "embedded-keys")]
fn rows_under<'a>(data: &'a OrganizeData, dir: &Path) -> Vec<&'a OrganizeRow> {
    data.rows
        .iter()
        .filter(|row| row.input.starts_with(dir))
        .collect()
}

/// Every file and folder under `dir` with its bytes (`None` for a folder),
/// keyed by path relative to `dir`.
fn tree(dir: &Path) -> std::collections::BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn walk(
        root: &Path,
        dir: &Path,
        out: &mut std::collections::BTreeMap<PathBuf, Option<Vec<u8>>>,
    ) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path.strip_prefix(root).unwrap().to_path_buf();
            if path.is_dir() {
                out.insert(rel, None);
                walk(root, &path, out);
            } else {
                out.insert(rel, Some(std::fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = std::collections::BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// The files under `dir`, relative and sorted.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    tree(dir)
        .into_iter()
        .filter_map(|(path, bytes)| bytes.map(|_| path))
        .collect()
}

fn paths(items: &[&str]) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = items.iter().map(PathBuf::from).collect();
    paths.sort();
    paths
}

/// Zip the files of each `(title folder name, dir)` under that folder name.
#[cfg(feature = "embedded-keys")]
fn zip_cdn_titles(zip_path: &Path, titles: &[(&str, &Path)]) {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(zip_path).unwrap());
    let opts: zip::write::SimpleFileOptions =
        zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, dir) in titles {
        for (rel, bytes) in tree(dir) {
            if let Some(bytes) = bytes {
                zip.start_file(format!("{name}/{}", rel.display()), opts)
                    .unwrap();
                zip.write_all(&bytes).unwrap();
            }
        }
    }
    zip.finish().unwrap();
}

/// The original ROM inside the Z3DS file at `path`, or the bytes
/// themselves when they are not Z3DS.
async fn plain_bytes(raw: &[u8]) -> Vec<u8> {
    if !raw.starts_with(b"Z3DS") {
        return raw.to_vec();
    }
    let tmp = TempDir::new().unwrap();
    let (input, output) = (tmp.path().join("in.z3ds"), tmp.path().join("plain"));
    std::fs::write(&input, raw).unwrap();
    crate::nintendo::ctr::z3ds::decompress_rom(
        &input,
        &output,
        &crate::util::NoProgress,
        CancelToken::new(),
    )
    .await
    .unwrap();
    std::fs::read(output).unwrap()
}

fn parse_cia(bytes: &[u8]) -> Option<CiaFile> {
    use binrw::BinRead as _;
    CiaFile::read_options(&mut std::io::Cursor::new(bytes), binrw::Endian::Little, ()).ok()
}

/// A CIA whose TMD marks no content encrypted and whose NCCH reads in the
/// clear.
#[cfg(feature = "embedded-keys")]
fn assert_decrypted_cia(bytes: &[u8]) {
    use crate::nintendo::ctr::constants::{NCCH_FLAGS_OFFSET, NCCH_FLAGS7_NOCRYPTO};
    let cia = parse_cia(bytes).expect("a parseable CIA");
    assert!(
        cia.tmd
            .content_chunk_records
            .iter()
            .all(|record| !record.content_type.is_encrypted()),
        "the TMD still marks content encrypted"
    );
    assert_eq!(&cia.content_data[0x100..0x104], b"NCCH");
    assert_ne!(
        cia.content_data[NCCH_FLAGS_OFFSET + 7] & NCCH_FLAGS7_NOCRYPTO,
        0
    );
}

async fn decompressed(path: &Path) -> Vec<u8> {
    plain_bytes(&std::fs::read(path).unwrap()).await
}

/// The `(raw name, raw bytes)` of every file member of the bundle at `path`.
fn bundle_members(path: &Path) -> Vec<(String, Vec<u8>)> {
    let bytes = std::fs::read(path).unwrap();
    list_bundle(path)
        .unwrap()
        .entries
        .into_iter()
        .filter(|entry| entry.regular)
        .map(|entry| {
            let range = entry.offset as usize..(entry.offset + entry.size) as usize;
            (entry.name, bytes[range].to_vec())
        })
        .collect()
}

/// `(title id, title version)` of every member of the bundle at `path`,
/// sorted. A cartridge member reports the NCCH title id with version 0.
async fn bundle_titles(path: &Path) -> Vec<(u64, u16)> {
    let mut titles = Vec::new();
    for (name, raw) in bundle_members(path) {
        let plain = plain_bytes(&raw).await;
        titles.push(match parse_cia(&plain) {
            Some(cia) => (cia.tmd.header.title_id, cia.tmd.header.title_version),
            None => {
                assert_eq!(&plain[0x100..0x104], b"NCSD", "member {name} is no ROM");
                (
                    u64::from_le_bytes(plain[0x908..0x910].try_into().unwrap()),
                    0,
                )
            }
        });
    }
    titles.sort_unstable();
    titles
}

/// Write a bundle of `members` at `path` the way an earlier run left it.
async fn write_bundle(path: &Path, members: &[PathBuf]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    bundle_async(
        plan_bundle(members).unwrap(),
        path.to_path_buf(),
        &crate::util::NoProgress,
        CancelToken::new(),
    )
    .await
    .unwrap();
}

/// A base CIA, its update, and its DLC in `dir`.
fn write_base_update_dlc(dir: &Path) {
    write_synth_cia(dir, "Game.cia", BASE_TID, VER_BASE);
    write_synth_cia(dir, "Game Update.cia", UPDATE_TID, VER1);
    write_synth_cia(dir, "Game DLC.cia", DLC_TID, VER_DLC);
}

#[test]
fn the_bundle_option_reaches_run_options() {
    let options: RunOptions = serde_json::from_value(serde_json::json!({ "bundle": true }))
        .expect("RunOptions accepts the bundle toggle");
    assert_eq!(serde_json::to_value(&options).unwrap()["bundle"], true);
}

#[cfg(feature = "embedded-keys")]
async fn cdn_folder_converts_untouched(with_cetk: bool) {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let folder = lib.path().join("Cool Game");
    write_encrypted_cdn_title(&folder, BASE_TID, VER_BASE, with_cetk);
    let before = tree(lib.path());

    let data = run_organize(organize_request(lib.path(), Some(out.path()), false)).await;

    assert_eq!(files_under(out.path()), paths(&["3DS/Cool Game.zcia"]));
    let zcia = out.path().join("3DS/Cool Game.zcia");
    let rows = rows_under(&data, &folder);
    assert!(
        rows.iter().any(
            |row| row.status == FileStatus::Ok && row.output.as_deref() == Some(zcia.as_path())
        ),
        "{rows:?}"
    );
    assert_eq!(data.failed, 0, "{:?}", data.rows);
    assert_decrypted_cia(&decompressed(&zcia).await);
    assert_eq!(tree(lib.path()), before, "the input folder changed");
}

#[cfg(feature = "embedded-keys")]
#[tokio::test]
async fn a_cdn_folder_becomes_one_decrypted_zcia_and_the_input_is_untouched() {
    cdn_folder_converts_untouched(true).await;
}

#[cfg(feature = "embedded-keys")]
#[tokio::test]
async fn a_cdn_folder_without_a_cetk_converts_without_writing_into_the_input() {
    cdn_folder_converts_untouched(false).await;
}

#[cfg(feature = "embedded-keys")]
#[tokio::test]
async fn a_zip_holding_one_cdn_title_becomes_one_decrypted_zcia() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let stage = TempDir::new().unwrap();
    write_encrypted_cdn_title(&stage.path().join("t"), BASE_TID, VER_BASE, true);
    zip_cdn_titles(
        &lib.path().join("Cool Game.zip"),
        &[("Inner Name", &stage.path().join("t"))],
    );
    let before = tree(lib.path());

    let data = run_organize(organize_request(lib.path(), Some(out.path()), false)).await;

    let row = row_for(&data, "Cool Game.zip");
    assert_eq!(row.status, FileStatus::Ok, "{:?}", row.detail);
    assert_eq!(files_under(out.path()), paths(&["3DS/Cool Game.zcia"]));
    assert_decrypted_cia(&decompressed(&out.path().join("3DS/Cool Game.zcia")).await);
    assert_eq!(tree(lib.path()), before, "the archive changed");
}

#[cfg(feature = "embedded-keys")]
#[tokio::test]
async fn a_zip_holding_two_cdn_titles_is_skipped_and_writes_nothing() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let stage = TempDir::new().unwrap();
    let (a, b, single) = (
        stage.path().join("a"),
        stage.path().join("b"),
        stage.path().join("single"),
    );
    write_encrypted_cdn_title(&a, BASE_TID, VER_BASE, true);
    write_encrypted_cdn_title(&b, BASE_TID + 1, VER_BASE, true);
    write_encrypted_cdn_title(&single, BASE_TID + 2, VER_BASE, true);
    zip_cdn_titles(&lib.path().join("Pair.zip"), &[("A", &a), ("B", &b)]);
    zip_cdn_titles(&lib.path().join("Single.zip"), &[("S", &single)]);

    let data = run_organize(organize_request(lib.path(), Some(out.path()), false)).await;

    let pair = row_for(&data, "Pair.zip");
    assert_eq!(pair.status, FileStatus::Skipped, "{pair:?}");
    assert!(pair.detail.is_some(), "a skip names its reason");
    assert_eq!(row_for(&data, "Single.zip").status, FileStatus::Ok);
    assert_eq!(files_under(out.path()), paths(&["3DS/Single.zcia"]));
    assert!(lib.path().join("Pair.zip").exists());
}

#[cfg(feature = "embedded-keys")]
#[tokio::test]
async fn a_folder_whose_tmd_is_not_a_3ds_title_is_not_converted() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let other = lib.path().join("Other Console");
    write_cdn_title(&other, 0x0005_0000_1010_1000);
    write_encrypted_cdn_title(&lib.path().join("3DS Game"), BASE_TID, VER_BASE, true);
    let before = tree(&other);

    let data = run_organize(organize_request(lib.path(), Some(out.path()), false)).await;

    assert_eq!(files_under(out.path()), paths(&["3DS/3DS Game.zcia"]));
    assert!(
        rows_under(&data, &other)
            .iter()
            .all(|row| row.status != FileStatus::Ok),
        "{:?}",
        data.rows
    );
    assert_eq!(tree(&other), before);
}

#[cfg(feature = "embedded-keys")]
#[tokio::test]
async fn move_removes_the_cdn_folder_files_after_success() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let folder = lib.path().join("Cool Game");
    write_encrypted_cdn_title(&folder, BASE_TID, VER_BASE, true);

    let mut req = organize_request(lib.path(), Some(out.path()), false);
    req.options.move_source = Some(true);
    run_organize(req).await;

    assert_eq!(files_under(out.path()), paths(&["3DS/Cool Game.zcia"]));
    for name in ["tmd", "cetk", "00000000"] {
        assert!(!folder.join(name).exists(), "{name} was not removed");
    }
}

#[cfg(feature = "embedded-keys")]
#[tokio::test]
async fn move_keeps_the_cdn_folder_files_when_the_conversion_fails() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let folder = lib.path().join("Cool Game");
    write_encrypted_cdn_title(&folder, BASE_TID, VER_BASE, true);
    std::fs::remove_file(folder.join("00000000")).unwrap();
    let before = tree(lib.path());

    let mut req = organize_request(lib.path(), Some(out.path()), false);
    req.options.move_source = Some(true);
    let data = run_organize(req).await;

    assert!(
        rows_under(&data, &folder)
            .iter()
            .all(|row| row.status != FileStatus::Ok),
        "{:?}",
        data.rows
    );
    assert!(files_under(out.path()).is_empty());
    assert_eq!(tree(lib.path()), before);
}

#[cfg(feature = "embedded-keys")]
#[tokio::test]
async fn move_removes_the_cdn_archive_after_success() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let stage = TempDir::new().unwrap();
    write_encrypted_cdn_title(&stage.path().join("t"), BASE_TID, VER_BASE, true);
    zip_cdn_titles(
        &lib.path().join("Cool Game.zip"),
        &[("Inner", &stage.path().join("t"))],
    );

    let mut req = organize_request(lib.path(), Some(out.path()), false);
    req.options.move_source = Some(true);
    run_organize(req).await;

    assert_eq!(files_under(out.path()), paths(&["3DS/Cool Game.zcia"]));
    assert!(!lib.path().join("Cool Game.zip").exists());
}

#[cfg(feature = "embedded-keys")]
#[tokio::test]
async fn dry_run_plans_a_zcia_for_a_cdn_folder_without_writing() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let folder = lib.path().join("Cool Game");
    write_encrypted_cdn_title(&folder, BASE_TID, VER_BASE, true);
    let before = tree(lib.path());

    let data = run_organize(organize_request(lib.path(), Some(out.path()), true)).await;

    let planned = out.path().join("3DS/Cool Game.zcia");
    assert!(
        rows_under(&data, &folder).iter().any(|row| row.planned
            && row.status == FileStatus::Ok
            && row.output.as_deref() == Some(planned.as_path())),
        "{:?}",
        data.rows
    );
    assert!(files_under(out.path()).is_empty());
    assert_eq!(tree(lib.path()), before);
}

#[cfg(feature = "embedded-keys")]
#[tokio::test]
async fn an_encrypted_cia_becomes_a_decrypted_zcia() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_encrypted_cia(lib.path(), "Game.cia", BASE_TID);

    let data = run_organize(organize_request(lib.path(), Some(out.path()), false)).await;

    let row = row_for(&data, "Game.cia");
    assert_eq!(row.status, FileStatus::Ok, "{:?}", row.detail);
    assert_eq!(files_under(out.path()), paths(&["3DS/Game.zcia"]));
    assert_decrypted_cia(&decompressed(&out.path().join("3DS/Game.zcia")).await);
}

#[cfg(feature = "embedded-keys")]
#[tokio::test]
async fn an_undecryptable_cia_fails_unless_allow_encrypted() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let bytes = std::fs::read(write_undecryptable_cia(lib.path(), "Game.cia", BASE_TID)).unwrap();

    let data = run_organize(organize_request(lib.path(), Some(out.path()), false)).await;

    let row = row_for(&data, "Game.cia");
    assert_eq!(row.action, "ctr.decrypt");
    assert_eq!(row.status, FileStatus::Failed, "{:?}", row.detail);
    assert!(files_under(out.path()).is_empty());

    let mut req = organize_request(lib.path(), Some(out.path()), false);
    req.options.allow_encrypted = Some(true);
    let progress = RecordingProgress::default();
    let response = organize(req, &progress, CancelToken::new()).await.unwrap();
    let Some(RunData::Organize(data)) = response.data else {
        panic!("expected organize data");
    };
    assert_eq!(row_for(&data, "Game.cia").status, FileStatus::Ok);
    assert_eq!(decompressed(&out.path().join("3DS/Game.zcia")).await, bytes);
    let warned = warnings(&progress);
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert!(warned[0].contains("Game.cia"), "{warned:?}");
}

/// Without the embedded keys nothing can decrypt, so an encrypted CIA is
/// refused until `allow_encrypted` compresses it as it is.
#[cfg(not(feature = "embedded-keys"))]
#[tokio::test]
async fn an_encrypted_cia_is_refused_without_keys_unless_allow_encrypted() {
    use crate::nintendo::ctr::test_fixtures::{make_ncch_header_bytes, synth_cia_with_content};
    let lib = TempDir::new().unwrap();
    let content = make_ncch_header_bytes(BASE_TID);
    let hash = <sha2::Sha256 as sha2::Digest>::digest(&content).into();
    let (_tmp, built) =
        synth_cia_with_content(BASE_TID, vec![(0, 0, content.clone(), hash)], content, true);
    let bytes = std::fs::read(built).unwrap();
    std::fs::write(lib.path().join("Game.cia"), &bytes).unwrap();

    let out = TempDir::new().unwrap();
    let data = run_organize(organize_request(lib.path(), Some(out.path()), false)).await;
    assert_eq!(row_for(&data, "Game.cia").status, FileStatus::Failed);
    assert!(files_under(out.path()).is_empty());

    let mut req = organize_request(lib.path(), Some(out.path()), false);
    req.options.allow_encrypted = Some(true);
    let data = run_organize(req).await;
    assert_eq!(row_for(&data, "Game.cia").status, FileStatus::Ok);
    assert_eq!(decompressed(&out.path().join("3DS/Game.zcia")).await, bytes);
}

#[tokio::test]
async fn bundle_packs_a_base_cia_with_its_update_and_dlc_into_one_bcia() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_base_update_dlc(lib.path());

    let data = run_organize(bundle_request(lib.path(), out.path(), false)).await;

    assert_eq!(files_under(out.path()), paths(&["3DS/Game.bcia"]));
    let bundle = out.path().join("3DS/Game.bcia");
    assert_eq!(
        bundle_titles(&bundle).await,
        vec![(BASE_TID, VER_BASE), (UPDATE_TID, VER1), (DLC_TID, VER_DLC)]
    );
    for name in ["Game.cia", "Game Update.cia", "Game DLC.cia"] {
        let row = row_for(&data, name);
        assert_eq!(row.status, FileStatus::Ok, "{name}: {:?}", row.detail);
        assert_eq!(row.output.as_deref(), Some(bundle.as_path()), "{name}");
        assert!(lib.path().join(name).exists());
    }
}

#[tokio::test]
async fn bundle_packs_a_cci_base_with_its_update_into_a_bcci() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    std::fs::write(lib.path().join("Game.cci"), make_fake_ncsd(BASE_TID)).unwrap();
    write_synth_cia(lib.path(), "Game Update.cia", UPDATE_TID, VER1);

    let data = run_organize(bundle_request(lib.path(), out.path(), false)).await;

    assert_eq!(files_under(out.path()), paths(&["3DS/Game.bcci"]));
    assert_eq!(
        bundle_titles(&out.path().join("3DS/Game.bcci")).await,
        vec![(BASE_TID, 0), (UPDATE_TID, VER1)]
    );
    assert_eq!(row_for(&data, "Game.cci").status, FileStatus::Ok);
    assert_eq!(row_for(&data, "Game Update.cia").status, FileStatus::Ok);
}

#[tokio::test]
async fn bundle_leaves_an_update_without_a_base_as_a_zcia() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_synth_cia(lib.path(), "Game Update.cia", UPDATE_TID, VER1);

    let data = run_organize(bundle_request(lib.path(), out.path(), false)).await;

    assert_eq!(files_under(out.path()), paths(&["3DS/Game Update.zcia"]));
    assert_eq!(row_for(&data, "Game Update.cia").status, FileStatus::Ok);
}

#[tokio::test]
async fn bundle_keeps_two_bases_of_one_title_separate() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_synth_cia(lib.path(), "Game A.cia", BASE_TID, VER_BASE);
    write_synth_cia(lib.path(), "Game B.cia", BASE_TID, VER_OLD);
    write_synth_cia(lib.path(), "Game Update.cia", UPDATE_TID, VER1);

    run_organize(bundle_request(lib.path(), out.path(), false)).await;

    assert_eq!(
        files_under(out.path()),
        paths(&["3DS/Game A.zcia", "3DS/Game B.zcia", "3DS/Game Update.zcia"])
    );
}

/// The control: without `bundle` every title stays its own `.zcia`.
#[tokio::test]
async fn without_bundle_each_title_stays_a_separate_zcia() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_base_update_dlc(lib.path());

    run_organize(organize_request(lib.path(), Some(out.path()), false)).await;

    assert_eq!(
        files_under(out.path()),
        paths(&["3DS/Game.zcia", "3DS/Game Update.zcia", "3DS/Game DLC.zcia"])
    );
}

#[tokio::test]
async fn bundle_with_move_deletes_the_sources_once_the_bundle_exists() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_base_update_dlc(lib.path());

    let mut req = bundle_request(lib.path(), out.path(), false);
    req.options.move_source = Some(true);
    run_organize(req).await;

    assert_eq!(files_under(out.path()), paths(&["3DS/Game.bcia"]));
    assert!(files_under(lib.path()).is_empty());
}

#[tokio::test]
async fn bundle_with_move_keeps_the_sources_when_the_bundle_cannot_be_written() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_base_update_dlc(lib.path());
    std::fs::create_dir_all(out.path().join("3DS/Game.bcia")).unwrap();

    let mut req = bundle_request(lib.path(), out.path(), false);
    req.options.move_source = Some(true);
    let data = run_organize(req).await;

    assert!(
        data.rows.iter().all(|row| row.status != FileStatus::Ok),
        "{:?}",
        data.rows
    );
    assert_eq!(
        files_under(lib.path()),
        paths(&["Game.cia", "Game DLC.cia", "Game Update.cia"])
    );
}

#[tokio::test]
async fn bundle_dry_run_plans_the_bundle_without_writing() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_base_update_dlc(lib.path());

    let data = run_organize(bundle_request(lib.path(), out.path(), true)).await;

    let planned = out.path().join("3DS/Game.bcia");
    for name in ["Game.cia", "Game Update.cia", "Game DLC.cia"] {
        let row = row_for(&data, name);
        assert!(row.planned, "{name}");
        assert_eq!(row.status, FileStatus::Ok, "{name}: {:?}", row.detail);
        assert_eq!(row.output.as_deref(), Some(planned.as_path()), "{name}");
    }
    assert!(files_under(out.path()).is_empty());
}

/// An output folder whose `Old Name.bcia` holds the base and update v1,
/// plus the base's bytes.
async fn output_with_base_and_update_v1(out: &Path) -> (PathBuf, Vec<u8>) {
    let stage = TempDir::new().unwrap();
    let base = write_synth_cia(stage.path(), "Old Base.cia", BASE_TID, VER_BASE);
    let update = write_synth_cia(stage.path(), "Old Update.cia", UPDATE_TID, VER1);
    let bundle = out.join("3DS/Old Name.bcia");
    write_bundle(&bundle, &[base.clone(), update]).await;
    (bundle, std::fs::read(base).unwrap())
}

#[tokio::test]
async fn a_newer_update_replaces_the_old_one_in_the_existing_bundle() {
    for policy in ["error", "skip", "rename"] {
        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        let (bundle, base_bytes) = output_with_base_and_update_v1(out.path()).await;
        write_synth_cia(lib.path(), "Game Update.cia", UPDATE_TID, VER2);

        let mut req = bundle_request(lib.path(), out.path(), false);
        req.options.on_conflict = Some(policy.to_string());
        let data = run_organize(req).await;

        assert_eq!(
            files_under(out.path()),
            paths(&["3DS/Old Name.bcia"]),
            "{policy}"
        );
        assert_eq!(
            bundle_titles(&bundle).await,
            vec![(BASE_TID, VER_BASE), (UPDATE_TID, VER2)],
            "{policy}"
        );
        assert!(
            bundle_members(&bundle)
                .iter()
                .any(|(name, raw)| name == "Old Base.cia" && *raw == base_bytes),
            "{policy}: the base member changed"
        );
        let row = row_for(&data, "Game Update.cia");
        assert_eq!(row.status, FileStatus::Ok, "{policy}: {:?}", row.detail);
        assert_eq!(row.output.as_deref(), Some(bundle.as_path()), "{policy}");
    }
}

#[tokio::test]
async fn an_update_that_is_not_newer_leaves_the_existing_bundle_untouched() {
    for version in [VER1, VER_OLD] {
        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        let (bundle, _) = output_with_base_and_update_v1(out.path()).await;
        let before = std::fs::read(&bundle).unwrap();
        write_synth_cia(lib.path(), "Game Update.cia", UPDATE_TID, version);

        let data = run_organize(bundle_request(lib.path(), out.path(), false)).await;

        assert_eq!(std::fs::read(&bundle).unwrap(), before, "{version:#x}");
        assert_eq!(
            files_under(out.path()),
            paths(&["3DS/Old Name.bcia"]),
            "{version:#x}"
        );
        let row = row_for(&data, "Game Update.cia");
        assert_eq!(row.status, FileStatus::Skipped, "{version:#x}: {row:?}");
    }
}

#[tokio::test]
async fn two_existing_bundles_with_one_base_skip_the_group_without_writing() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let (first, _) = output_with_base_and_update_v1(out.path()).await;
    let stage = TempDir::new().unwrap();
    let base = write_synth_cia(stage.path(), "Old Base.cia", BASE_TID, VER_BASE);
    let second = out.path().join("3DS/Other Name.bcia");
    write_bundle(&second, &[base]).await;
    let before = (
        std::fs::read(&first).unwrap(),
        std::fs::read(&second).unwrap(),
    );
    write_synth_cia(lib.path(), "Game Update.cia", UPDATE_TID, VER2);

    let data = run_organize(bundle_request(lib.path(), out.path(), false)).await;

    assert_eq!(
        (
            std::fs::read(&first).unwrap(),
            std::fs::read(&second).unwrap()
        ),
        before
    );
    assert_eq!(
        files_under(out.path()),
        paths(&["3DS/Old Name.bcia", "3DS/Other Name.bcia"])
    );
    let row = row_for(&data, "Game Update.cia");
    assert_eq!(row.status, FileStatus::Skipped, "{row:?}");
    assert!(row.detail.is_some(), "a skip names its reason");
}

/// Zip the files of `dir` at the archive root, with no title folder.
#[cfg(feature = "embedded-keys")]
fn zip_cdn_root(zip_path: &Path, dir: &Path) {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(zip_path).unwrap());
    let opts: zip::write::SimpleFileOptions =
        zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (rel, bytes) in tree(dir) {
        if let Some(bytes) = bytes {
            zip.start_file(rel.display().to_string(), opts).unwrap();
            zip.write_all(&bytes).unwrap();
        }
    }
    zip.finish().unwrap();
}

/// An IPS patch keyed on the CRC of `bytes` that overwrites its last four
/// bytes with `ZZZZ`, so the patched ROM keeps its layout. Returns the
/// file name organize gives the patched output (`<name> [<crc>]`).
fn ips_over_the_tail(patches: &TempDir, name: &str, bytes: &[u8]) -> String {
    let crc = crate::util::hash::CRC32.checksum(bytes);
    let offset = (bytes.len() - 4) as u32;
    let mut ips = b"PATCH".to_vec();
    ips.extend_from_slice(&offset.to_be_bytes()[1..]);
    ips.extend_from_slice(&[0, 4]);
    ips.extend_from_slice(b"ZZZZ");
    ips.extend_from_slice(b"EOF");
    let stem = format!("{name} [{crc:08X}]");
    std::fs::write(patches.path().join(format!("{stem}.ips")), ips).unwrap();
    stem
}

// ---- G1 and G2: more inputs ----

#[cfg(feature = "embedded-keys")]
#[tokio::test]
async fn a_zip_with_cdn_files_at_its_root_becomes_one_decrypted_zcia() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let stage = TempDir::new().unwrap();
    write_encrypted_cdn_title(stage.path(), BASE_TID, VER_BASE, true);
    zip_cdn_root(&lib.path().join("Root Game.zip"), stage.path());
    let before = tree(lib.path());

    let data = run_organize(organize_request(lib.path(), Some(out.path()), false)).await;

    let row = row_for(&data, "Root Game.zip");
    assert_eq!(row.status, FileStatus::Ok, "{:?}", row.detail);
    assert_eq!(files_under(out.path()), paths(&["3DS/Root Game.zcia"]));
    assert_decrypted_cia(&decompressed(&out.path().join("3DS/Root Game.zcia")).await);
    assert_eq!(tree(lib.path()), before, "the archive changed");
}

#[cfg(feature = "embedded-keys")]
#[tokio::test]
async fn a_zip_holding_a_non_3ds_tmd_title_is_not_converted() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let stage = TempDir::new().unwrap();
    write_cdn_title(&stage.path().join("t"), 0x0005_0000_1010_1000);
    zip_cdn_titles(
        &lib.path().join("Other Console.zip"),
        &[("Inner", &stage.path().join("t"))],
    );
    let before = tree(lib.path());

    let data = run_organize(organize_request(lib.path(), Some(out.path()), false)).await;

    assert_ne!(
        row_for(&data, "Other Console.zip").status,
        FileStatus::Ok,
        "{:?}",
        data.rows
    );
    assert!(files_under(out.path()).is_empty());
    assert_eq!(tree(lib.path()), before);
}

#[cfg(feature = "embedded-keys")]
#[tokio::test]
async fn input_exclude_of_one_cdn_file_drops_the_whole_title() {
    for pattern in ["**/cetk", "**/00000000"] {
        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        write_encrypted_cdn_title(&lib.path().join("Cool Game"), BASE_TID, VER_BASE, true);
        let before = tree(lib.path());

        let mut req = organize_request(lib.path(), Some(out.path()), false);
        req.options.input_exclude = Some(vec![pattern.to_string()]);
        let data = run_organize(req).await;

        assert!(files_under(out.path()).is_empty(), "{pattern}");
        assert!(
            data.rows.iter().all(|row| row.status != FileStatus::Ok),
            "{pattern}: {:?}",
            data.rows
        );
        assert_eq!(tree(lib.path()), before, "{pattern}");
    }
}

#[cfg(feature = "embedded-keys")]
#[tokio::test]
async fn an_encrypted_cci_becomes_a_decrypted_zcci() {
    use crate::nintendo::ctr::constants::{NCCH_FLAGS_OFFSET, NCCH_FLAGS7_NOCRYPTO};
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    std::fs::write(
        lib.path().join("Game.cci"),
        make_encrypted_fake_ncsd(BASE_TID),
    )
    .unwrap();

    let data = run_organize(organize_request(lib.path(), Some(out.path()), false)).await;

    let row = row_for(&data, "Game.cci");
    assert_eq!(row.status, FileStatus::Ok, "{:?}", row.detail);
    assert_eq!(files_under(out.path()), paths(&["3DS/Game.zcci"]));
    let plain = decompressed(&out.path().join("3DS/Game.zcci")).await;
    assert_eq!(&plain[0x100..0x104], b"NCSD");
    assert_ne!(
        plain[0x800 + NCCH_FLAGS_OFFSET + 7] & NCCH_FLAGS7_NOCRYPTO,
        0
    );
}

/// Under `no_compress` an encrypted CIA and cartridge image are decrypted
/// to their own format instead of compressed.
#[cfg(feature = "embedded-keys")]
#[tokio::test]
async fn no_compress_only_decrypts_an_encrypted_cia_and_cci() {
    use crate::nintendo::ctr::constants::{NCCH_FLAGS_OFFSET, NCCH_FLAGS7_NOCRYPTO};
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_encrypted_cia(lib.path(), "Game.cia", BASE_TID);
    std::fs::write(
        lib.path().join("Cart.cci"),
        make_encrypted_fake_ncsd(BASE_TID),
    )
    .unwrap();
    let mut req = organize_request(lib.path(), Some(out.path()), false);
    req.options.no_compress = Some(true);

    let data = run_organize(req).await;

    for name in ["Game.cia", "Cart.cci"] {
        let row = row_for(&data, name);
        assert_eq!(row.action, "ctr.decrypt", "{name}");
        assert_eq!(row.status, FileStatus::Ok, "{name}: {:?}", row.detail);
    }
    assert_eq!(
        files_under(out.path()),
        paths(&["3DS/Cart.cci", "3DS/Game.cia"])
    );
    assert_decrypted_cia(&std::fs::read(out.path().join("3DS/Game.cia")).unwrap());
    let cart = std::fs::read(out.path().join("3DS/Cart.cci")).unwrap();
    assert_eq!(&cart[0x100..0x104], b"NCSD");
    assert_ne!(
        cart[0x800 + NCCH_FLAGS_OFFSET + 7] & NCCH_FLAGS7_NOCRYPTO,
        0
    );
}

// ---- G3: more grouping cases ----

fn write_base_and_two_updates(dir: &Path) {
    write_synth_cia(dir, "Game.cia", BASE_TID, VER_BASE);
    write_synth_cia(dir, "Game Update 1.cia", UPDATE_TID, VER1);
    write_synth_cia(dir, "Game Update 2.cia", UPDATE_TID, VER2);
}

#[tokio::test]
async fn bundle_holds_only_the_newest_of_two_updates() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_base_and_two_updates(lib.path());

    let data = run_organize(bundle_request(lib.path(), out.path(), false)).await;

    let bundle = out.path().join("3DS/Game.bcia");
    assert_eq!(files_under(out.path()), paths(&["3DS/Game.bcia"]));
    assert_eq!(
        bundle_titles(&bundle).await,
        vec![(BASE_TID, VER_BASE), (UPDATE_TID, VER2)]
    );
    for name in ["Game.cia", "Game Update 2.cia"] {
        let row = row_for(&data, name);
        assert_eq!(row.status, FileStatus::Ok, "{name}: {:?}", row.detail);
        assert_eq!(row.output.as_deref(), Some(bundle.as_path()), "{name}");
    }
    let old = row_for(&data, "Game Update 1.cia");
    assert_eq!(old.status, FileStatus::Skipped, "{old:?}");
    assert!(old.detail.is_some(), "a skip names its reason");
}

#[tokio::test]
async fn bundle_with_move_keeps_the_source_of_a_superseded_update() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_base_and_two_updates(lib.path());

    let mut req = bundle_request(lib.path(), out.path(), false);
    req.options.move_source = Some(true);
    run_organize(req).await;

    assert_eq!(files_under(out.path()), paths(&["3DS/Game.bcia"]));
    assert_eq!(files_under(lib.path()), paths(&["Game Update 1.cia"]));
}

#[cfg(feature = "embedded-keys")]
#[tokio::test]
async fn bundle_packs_a_cdn_update_folder_into_a_cci_base_bundle() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    std::fs::write(lib.path().join("Game.cci"), make_fake_ncsd(BASE_TID)).unwrap();
    let folder = lib.path().join("Game Update");
    write_encrypted_cdn_title(&folder, UPDATE_TID, VER1, true);
    let before = tree(&folder);

    let data = run_organize(bundle_request(lib.path(), out.path(), false)).await;

    let bundle = out.path().join("3DS/Game.bcci");
    assert_eq!(files_under(out.path()), paths(&["3DS/Game.bcci"]));
    assert_eq!(
        bundle_titles(&bundle).await,
        vec![(BASE_TID, 0), (UPDATE_TID, VER1)]
    );
    assert!(
        rows_under(&data, &folder)
            .iter()
            .any(|row| row.status == FileStatus::Ok
                && row.output.as_deref() == Some(bundle.as_path())),
        "{:?}",
        data.rows
    );
    assert_eq!(tree(&folder), before);
}

/// With keys, an encrypted base and update are decrypted on the way into
/// the bundle.
#[cfg(feature = "embedded-keys")]
#[tokio::test]
async fn bundle_decrypts_encrypted_members() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_encrypted_cia(lib.path(), "Game.cia", BASE_TID);
    write_encrypted_cia(lib.path(), "Game Update.cia", UPDATE_TID);

    run_organize(bundle_request(lib.path(), out.path(), false)).await;

    let bundle = out.path().join("3DS/Game.bcia");
    assert_eq!(files_under(out.path()), paths(&["3DS/Game.bcia"]));
    let members = bundle_members(&bundle);
    assert_eq!(members.len(), 2);
    for (_, raw) in members {
        assert_decrypted_cia(&plain_bytes(&raw).await);
    }
}

#[tokio::test]
async fn a_clean_rerun_keeps_the_bundle_in_place() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_base_update_dlc(lib.path());
    run_organize(bundle_request(lib.path(), out.path(), false)).await;
    let bundle = out.path().join("3DS/Game.bcia");
    assert!(bundle.exists(), "the first run writes the bundle");
    let before = std::fs::read(&bundle).unwrap();

    let mut req = bundle_request(lib.path(), out.path(), false);
    req.options.clean = Some(true);
    run_organize(req).await;

    assert_eq!(files_under(out.path()), paths(&["3DS/Game.bcia"]));
    assert_eq!(std::fs::read(&bundle).unwrap(), before);
}

/// Organize patches a 3DS ROM like any other: the patched base is its own
/// `<patch stem>.zcia` beside the bundle, and the bundle keeps the
/// unpatched base.
#[tokio::test]
async fn a_patched_base_is_not_bundled() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let patches = TempDir::new().unwrap();
    let base = write_synth_cia(lib.path(), "Game.cia", BASE_TID, VER_BASE);
    write_synth_cia(lib.path(), "Game Update.cia", UPDATE_TID, VER1);
    let stem = ips_over_the_tail(&patches, "Hack", &std::fs::read(base).unwrap());

    let mut req = bundle_request(lib.path(), out.path(), false);
    req.options.patch = Some(vec![patches.path().to_path_buf()]);
    run_organize(req).await;

    let patched = format!("3DS/{stem}.zcia");
    assert_eq!(
        files_under(out.path()),
        paths(&["3DS/Game.bcia", patched.as_str()])
    );
    let patched_rom = decompressed(&out.path().join(&patched)).await;
    assert_eq!(&patched_rom[patched_rom.len() - 4..], b"ZZZZ");

    let bundle = out.path().join("3DS/Game.bcia");
    assert_eq!(
        bundle_titles(&bundle).await,
        vec![(BASE_TID, VER_BASE), (UPDATE_TID, VER1)]
    );
    for (name, raw) in bundle_members(&bundle) {
        let plain = plain_bytes(&raw).await;
        assert_ne!(
            &plain[plain.len() - 4..],
            b"ZZZZ",
            "{name} carries the patch"
        );
    }
}

#[tokio::test]
async fn patch_only_writes_just_the_patched_variant_under_bundle() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let patches = TempDir::new().unwrap();
    let base = write_synth_cia(lib.path(), "Game.cia", BASE_TID, VER_BASE);
    write_synth_cia(lib.path(), "Game Update.cia", UPDATE_TID, VER1);
    let stem = ips_over_the_tail(&patches, "Hack", &std::fs::read(base).unwrap());

    let mut req = bundle_request(lib.path(), out.path(), false);
    req.options.patch = Some(vec![patches.path().to_path_buf()]);
    req.options.patch_only = Some(true);
    run_organize(req).await;

    assert_eq!(
        files_under(out.path()),
        paths(&[format!("3DS/{stem}.zcia").as_str()])
    );
}

/// Without keys an encrypted update cannot be decrypted, so with
/// `allow_encrypted` it stays its own `.zcia` while the decrypted base and
/// DLC still bundle.
#[cfg(not(feature = "embedded-keys"))]
#[tokio::test]
async fn an_encrypted_update_stays_separate_without_keys() {
    use crate::nintendo::ctr::test_fixtures::{make_ncch_header_bytes, synth_cia_with_content};
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_synth_cia(lib.path(), "Game.cia", BASE_TID, VER_BASE);
    write_synth_cia(lib.path(), "Game DLC.cia", DLC_TID, VER_DLC);
    let content = make_ncch_header_bytes(UPDATE_TID);
    let hash = <sha2::Sha256 as sha2::Digest>::digest(&content).into();
    let (_tmp, built) = synth_cia_with_content(
        UPDATE_TID,
        vec![(0, 0, content.clone(), hash)],
        content,
        true,
    );
    std::fs::copy(built, lib.path().join("Game Update.cia")).unwrap();

    let mut req = bundle_request(lib.path(), out.path(), false);
    req.options.allow_encrypted = Some(true);
    let data = run_organize(req).await;

    assert_eq!(
        files_under(out.path()),
        paths(&["3DS/Game.bcia", "3DS/Game Update.zcia"])
    );
    assert_eq!(
        bundle_titles(&out.path().join("3DS/Game.bcia")).await,
        vec![(BASE_TID, VER_BASE), (DLC_TID, VER_DLC)]
    );
    assert_eq!(row_for(&data, "Game Update.cia").status, FileStatus::Ok);
}

// ---- G4: more merge cases ----

#[tokio::test]
async fn a_new_dlc_is_added_to_the_existing_bundle() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let (bundle, base_bytes) = output_with_base_and_update_v1(out.path()).await;
    let update_before = bundle_members(&bundle)
        .into_iter()
        .find(|(name, _)| name == "Old Update.cia")
        .unwrap();
    write_synth_cia(lib.path(), "Game DLC.cia", DLC_TID, VER_DLC);

    let data = run_organize(bundle_request(lib.path(), out.path(), false)).await;

    assert_eq!(files_under(out.path()), paths(&["3DS/Old Name.bcia"]));
    assert_eq!(
        bundle_titles(&bundle).await,
        vec![(BASE_TID, VER_BASE), (UPDATE_TID, VER1), (DLC_TID, VER_DLC)]
    );
    let members = bundle_members(&bundle);
    assert!(
        members
            .iter()
            .any(|(name, raw)| name == "Old Base.cia" && *raw == base_bytes),
        "the base member changed"
    );
    assert!(
        members.contains(&update_before),
        "the update member changed"
    );
    let row = row_for(&data, "Game DLC.cia");
    assert_eq!(row.status, FileStatus::Ok, "{:?}", row.detail);
    assert_eq!(row.output.as_deref(), Some(bundle.as_path()));
}

#[tokio::test]
async fn move_after_a_merge_deletes_the_merged_source() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let (bundle, _) = output_with_base_and_update_v1(out.path()).await;
    write_synth_cia(lib.path(), "Game Update.cia", UPDATE_TID, VER2);

    let mut req = bundle_request(lib.path(), out.path(), false);
    req.options.move_source = Some(true);
    run_organize(req).await;

    assert_eq!(
        bundle_titles(&bundle).await,
        vec![(BASE_TID, VER_BASE), (UPDATE_TID, VER2)]
    );
    assert!(files_under(lib.path()).is_empty());
}

#[tokio::test]
async fn dry_run_plans_a_merge_into_the_existing_bundle_without_writing() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let (bundle, _) = output_with_base_and_update_v1(out.path()).await;
    let before = tree(out.path());
    write_synth_cia(lib.path(), "Game Update.cia", UPDATE_TID, VER2);

    let data = run_organize(bundle_request(lib.path(), out.path(), true)).await;

    let row = row_for(&data, "Game Update.cia");
    assert!(row.planned, "{row:?}");
    assert_eq!(row.status, FileStatus::Ok, "{:?}", row.detail);
    assert_eq!(row.output.as_deref(), Some(bundle.as_path()));
    assert_eq!(tree(out.path()), before);
}

#[tokio::test]
async fn an_input_base_already_held_by_a_bundle_is_a_skip_naming_the_bundle() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let (bundle, _) = output_with_base_and_update_v1(out.path()).await;
    let before = std::fs::read(&bundle).unwrap();
    write_synth_cia(lib.path(), "Game.cia", BASE_TID, VER_BASE);

    let mut req = bundle_request(lib.path(), out.path(), false);
    req.options.move_source = Some(true);
    let data = run_organize(req).await;

    let row = row_for(&data, "Game.cia");
    assert_eq!(row.status, FileStatus::Skipped, "{row:?}");
    assert_eq!(row.output.as_deref(), Some(bundle.as_path()));
    assert!(lib.path().join("Game.cia").exists(), "the source is kept");
    assert_eq!(std::fs::read(&bundle).unwrap(), before);
    assert_eq!(files_under(out.path()), paths(&["3DS/Old Name.bcia"]));
}

#[tokio::test]
async fn a_clean_rerun_keeps_a_bundle_the_run_skipped() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let (bundle, _) = output_with_base_and_update_v1(out.path()).await;
    let before = std::fs::read(&bundle).unwrap();
    write_synth_cia(lib.path(), "Game Update.cia", UPDATE_TID, VER1);

    let mut req = bundle_request(lib.path(), out.path(), false);
    req.options.clean = Some(true);
    let data = run_organize(req).await;

    assert_eq!(
        row_for(&data, "Game Update.cia").status,
        FileStatus::Skipped
    );
    assert_eq!(files_under(out.path()), paths(&["3DS/Old Name.bcia"]));
    assert_eq!(std::fs::read(&bundle).unwrap(), before);
}

#[tokio::test]
async fn bundle_wraps_a_lone_cia_base_in_a_one_member_bcia() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_synth_cia(lib.path(), "Game.cia", BASE_TID, VER_BASE);

    let data = run_organize(bundle_request(lib.path(), out.path(), false)).await;

    let bundle = out.path().join("3DS/Game.bcia");
    assert_eq!(files_under(out.path()), paths(&["3DS/Game.bcia"]));
    assert_eq!(bundle_titles(&bundle).await, vec![(BASE_TID, VER_BASE)]);
    let row = row_for(&data, "Game.cia");
    assert_eq!(row.status, FileStatus::Ok, "{:?}", row.detail);
    assert_eq!(row.output.as_deref(), Some(bundle.as_path()));
}

#[tokio::test]
async fn bundle_wraps_a_lone_cci_base_in_a_one_member_bcci() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    std::fs::write(lib.path().join("Game.cci"), make_fake_ncsd(BASE_TID)).unwrap();

    let data = run_organize(bundle_request(lib.path(), out.path(), false)).await;

    let bundle = out.path().join("3DS/Game.bcci");
    assert_eq!(files_under(out.path()), paths(&["3DS/Game.bcci"]));
    assert_eq!(bundle_titles(&bundle).await, vec![(BASE_TID, 0)]);
    let row = row_for(&data, "Game.cci");
    assert_eq!(row.status, FileStatus::Ok, "{:?}", row.detail);
    assert_eq!(row.output.as_deref(), Some(bundle.as_path()));
}

/// Run 1 bundles the base alone; run 2 sees only the update (the base was
/// moved away) and merges it into the same bundle.
#[tokio::test]
async fn a_later_update_merges_into_the_bundle_of_a_lone_base() {
    let out = TempDir::new().unwrap();
    let first = TempDir::new().unwrap();
    write_synth_cia(first.path(), "Game.cia", BASE_TID, VER_BASE);
    run_organize(bundle_request(first.path(), out.path(), false)).await;
    let bundle = out.path().join("3DS/Game.bcia");
    assert!(bundle.exists(), "the first run writes the base's bundle");
    let base_member = bundle_members(&bundle);
    assert_eq!(base_member.len(), 1);

    let second = TempDir::new().unwrap();
    write_synth_cia(second.path(), "Game Update.cia", UPDATE_TID, VER1);
    let data = run_organize(bundle_request(second.path(), out.path(), false)).await;

    assert_eq!(files_under(out.path()), paths(&["3DS/Game.bcia"]));
    assert_eq!(
        bundle_titles(&bundle).await,
        vec![(BASE_TID, VER_BASE), (UPDATE_TID, VER1)]
    );
    assert!(
        bundle_members(&bundle).contains(&base_member[0]),
        "the base member changed"
    );
    let row = row_for(&data, "Game Update.cia");
    assert_eq!(row.status, FileStatus::Ok, "{:?}", row.detail);
    assert_eq!(row.output.as_deref(), Some(bundle.as_path()));
}

// ---- fix cycle 1: write failures, path conflicts, overlap, ambiguity ----

/// R10: a directory that cannot be replaced sits at the bundle path under
/// `overwrite`, so the conflict check passes and the write itself fails
/// after the members converted.
#[tokio::test]
async fn bundle_write_failure_fails_every_row_and_keeps_the_sources() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_base_update_dlc(lib.path());
    let blocker = out.path().join("3DS/Game.bcia");
    std::fs::create_dir_all(&blocker).unwrap();
    std::fs::write(blocker.join("keep"), b"x").unwrap();
    let sources = tree(lib.path());

    let mut req = bundle_request(lib.path(), out.path(), false);
    req.options.on_conflict = Some("overwrite".to_string());
    req.options.move_source = Some(true);
    let data = run_organize(req).await;

    assert_eq!(data.rows.len(), 3, "{:?}", data.rows);
    for row in &data.rows {
        assert_eq!(row.status, FileStatus::Failed, "{row:?}");
        assert_eq!(row.output.as_deref(), Some(blocker.as_path()), "{row:?}");
    }
    assert_eq!(data.failed, 3);
    assert_eq!(files_under(out.path()), paths(&["3DS/Game.bcia/keep"]));
    assert_eq!(tree(lib.path()), sources, "a source was deleted");
}

/// R11: a file at a new bundle's path follows `--on-conflict`.
#[tokio::test]
async fn a_non_bundle_file_at_the_bundle_path_follows_on_conflict() {
    for policy in ["error", "skip", "overwrite", "rename"] {
        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        write_base_update_dlc(lib.path());
        let existing = out.path().join("3DS/Game.bcia");
        std::fs::create_dir_all(existing.parent().unwrap()).unwrap();
        std::fs::write(&existing, b"not a bundle").unwrap();

        let mut req = bundle_request(lib.path(), out.path(), false);
        req.options.on_conflict = Some(policy.to_string());
        req.options.move_source = Some(true);
        let data = run_organize(req).await;

        let sources = ["Game.cia", "Game Update.cia", "Game DLC.cia"];
        let expected = vec![(BASE_TID, VER_BASE), (UPDATE_TID, VER1), (DLC_TID, VER_DLC)];
        match policy {
            "error" | "skip" => {
                assert_eq!(
                    std::fs::read(&existing).unwrap(),
                    b"not a bundle",
                    "{policy}"
                );
                assert_eq!(
                    files_under(out.path()),
                    paths(&["3DS/Game.bcia"]),
                    "{policy}"
                );
                for name in sources {
                    let row = row_for(&data, name);
                    assert_eq!(row.status, FileStatus::Skipped, "{policy} {name}: {row:?}");
                    assert!(lib.path().join(name).exists(), "{policy}: {name} deleted");
                }
            }
            "overwrite" => {
                assert_eq!(
                    files_under(out.path()),
                    paths(&["3DS/Game.bcia"]),
                    "{policy}"
                );
                assert_eq!(bundle_titles(&existing).await, expected, "{policy}");
                assert!(files_under(lib.path()).is_empty(), "{policy}");
            }
            _ => {
                assert_eq!(
                    std::fs::read(&existing).unwrap(),
                    b"not a bundle",
                    "{policy}"
                );
                let written: Vec<PathBuf> = files_under(out.path())
                    .into_iter()
                    .filter(|path| path != Path::new("3DS/Game.bcia"))
                    .collect();
                assert_eq!(written.len(), 1, "{policy}: {written:?}");
                let renamed = out.path().join(&written[0]);
                assert_eq!(renamed.extension().unwrap(), "bcia", "{policy}");
                assert_eq!(bundle_titles(&renamed).await, expected, "{policy}");
                assert_eq!(
                    row_for(&data, "Game.cia").output.as_deref(),
                    Some(renamed.as_path()),
                    "{policy}"
                );
            }
        }
    }
}

/// R11: a bundle that holds other titles is no merge target for this title,
/// so it is a plain conflict at the path.
#[tokio::test]
async fn a_bundle_without_the_titles_base_at_the_bundle_path_follows_on_conflict() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_base_update_dlc(lib.path());
    let stage = TempDir::new().unwrap();
    let other = write_synth_cia(stage.path(), "Other.cia", BASE_TID + 1, VER_BASE);
    let existing = out.path().join("3DS/Game.bcia");
    write_bundle(&existing, &[other]).await;
    let before = std::fs::read(&existing).unwrap();

    let mut req = bundle_request(lib.path(), out.path(), false);
    req.options.move_source = Some(true);
    let data = run_organize(req).await;

    assert_eq!(std::fs::read(&existing).unwrap(), before);
    assert_eq!(files_under(out.path()), paths(&["3DS/Game.bcia"]));
    for name in ["Game.cia", "Game Update.cia", "Game DLC.cia"] {
        let row = row_for(&data, name);
        assert_eq!(row.status, FileStatus::Skipped, "{name}: {row:?}");
        assert!(lib.path().join(name).exists(), "{name} was deleted");
    }
}

/// R12: a bundle under the input root is a scanned input unit, never a
/// merge target. The newer update cannot merge, so it becomes its own
/// `.zcia` and the bundle is left in place.
#[tokio::test]
async fn a_bundle_under_the_input_root_is_never_a_merge_target() {
    for nested in [false, true] {
        let lib = TempDir::new().unwrap();
        let output_dir = if nested {
            lib.path().join("out")
        } else {
            lib.path().to_path_buf()
        };
        let stage = TempDir::new().unwrap();
        let base = write_synth_cia(stage.path(), "Old Base.cia", BASE_TID, VER_BASE);
        let update = write_synth_cia(stage.path(), "Old Update.cia", UPDATE_TID, VER1);
        let bundle = output_dir.join("3DS/Game.bcia");
        write_bundle(&bundle, &[base, update]).await;
        let before = std::fs::read(&bundle).unwrap();
        write_synth_cia(lib.path(), "Game Update.cia", UPDATE_TID, VER2);

        let data = run_organize(bundle_request(lib.path(), &output_dir, false)).await;

        assert_eq!(std::fs::read(&bundle).unwrap(), before, "nested={nested}");
        let row = row_for(&data, "Game Update.cia");
        assert_eq!(row.status, FileStatus::Ok, "nested={nested}: {row:?}");
        assert_eq!(
            row.output.as_deref(),
            Some(output_dir.join("3DS/Game Update.zcia").as_path()),
            "nested={nested}"
        );
        assert!(lib.path().join("Game Update.cia").exists());
    }
}

/// R13: a base whose conversion fails after planning fails its whole new
/// group: no bundle, and every source kept under move.
#[cfg(feature = "embedded-keys")]
#[tokio::test]
async fn a_failed_base_fails_every_row_of_its_group() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let folder = lib.path().join("Game");
    write_encrypted_cdn_title(&folder, BASE_TID, VER_BASE, true);
    std::fs::write(folder.join("00000000"), b"wrong size").unwrap();
    write_synth_cia(lib.path(), "Game Update.cia", UPDATE_TID, VER1);
    write_synth_cia(lib.path(), "Game DLC.cia", DLC_TID, VER_DLC);
    let sources = tree(lib.path());

    let mut req = bundle_request(lib.path(), out.path(), false);
    req.options.move_source = Some(true);
    let data = run_organize(req).await;

    assert_eq!(data.rows.len(), 3, "{:?}", data.rows);
    for row in &data.rows {
        assert_eq!(row.status, FileStatus::Failed, "{row:?}");
    }
    assert!(files_under(out.path()).is_empty());
    assert_eq!(tree(lib.path()), sources, "a source was deleted");
}

/// R13: a non-base member that fails after planning fails only its own row;
/// the bundle is written from the rest and the failed source is kept.
#[cfg(feature = "embedded-keys")]
#[tokio::test]
async fn a_failed_update_fails_only_its_own_row() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let folder = lib.path().join("Game Update");
    write_encrypted_cdn_title(&folder, UPDATE_TID, VER1, true);
    std::fs::write(folder.join("00000000"), b"wrong size").unwrap();
    let failed_source = tree(&folder);
    write_synth_cia(lib.path(), "Game.cia", BASE_TID, VER_BASE);
    write_synth_cia(lib.path(), "Game DLC.cia", DLC_TID, VER_DLC);

    let mut req = bundle_request(lib.path(), out.path(), false);
    req.options.move_source = Some(true);
    let data = run_organize(req).await;

    let bundle = out.path().join("3DS/Game.bcia");
    assert_eq!(files_under(out.path()), paths(&["3DS/Game.bcia"]));
    assert_eq!(
        bundle_titles(&bundle).await,
        vec![(BASE_TID, VER_BASE), (DLC_TID, VER_DLC)]
    );
    for name in ["Game.cia", "Game DLC.cia"] {
        let row = row_for(&data, name);
        assert_eq!(row.status, FileStatus::Ok, "{name}: {row:?}");
        assert_eq!(row.output.as_deref(), Some(bundle.as_path()), "{name}");
    }
    let failed = rows_under(&data, &folder);
    assert!(
        !failed.is_empty() && failed.iter().all(|row| row.status == FileStatus::Failed),
        "{failed:?}"
    );
    assert_eq!(data.failed, failed.len());
    assert_eq!(tree(&folder), failed_source, "the failed source changed");
    assert_eq!(files_under(lib.path()).len(), failed_source.len());
}

/// S4/A1: a bundle holding two bases is ambiguous as a merge target, so the
/// group is skipped, the bundle stays byte-identical and the update's source
/// is kept.
#[tokio::test]
async fn a_bundle_holding_two_bases_is_never_a_merge_target() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let stage = TempDir::new().unwrap();
    let first = write_synth_cia(stage.path(), "Base A.cia", BASE_TID, VER_BASE);
    let second = write_synth_cia(stage.path(), "Base B.cia", BASE_TID + 1, VER_BASE);
    let bundle = out.path().join("3DS/Two Games.bcia");
    write_bundle(&bundle, &[first, second]).await;
    let before = std::fs::read(&bundle).unwrap();
    write_synth_cia(lib.path(), "Game Update.cia", UPDATE_TID, VER2);

    let mut req = bundle_request(lib.path(), out.path(), false);
    req.options.move_source = Some(true);
    let data = run_organize(req).await;

    assert!(
        std::fs::read(&bundle).unwrap() == before,
        "the ambiguous bundle was rewritten"
    );
    assert_eq!(files_under(out.path()), paths(&["3DS/Two Games.bcia"]));
    let row = row_for(&data, "Game Update.cia");
    assert_eq!(row.status, FileStatus::Skipped, "{row:?}");
    assert!(row.detail.is_some(), "a skip names its reason");
    assert!(lib.path().join("Game Update.cia").exists());
}

/// Under `allow_encrypted`, a member whose decrypt fails is not compressed
/// still encrypted into the bundle: only its row fails, and the bundle is
/// written from the rest.
#[cfg(feature = "embedded-keys")]
#[tokio::test]
async fn an_undecryptable_update_fails_only_its_row_under_allow_encrypted() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    write_synth_cia(lib.path(), "Game.cia", BASE_TID, VER_BASE);
    write_undecryptable_cia(lib.path(), "Game Update.cia", UPDATE_TID);
    write_synth_cia(lib.path(), "Game DLC.cia", DLC_TID, VER_DLC);

    let mut req = bundle_request(lib.path(), out.path(), false);
    req.options.allow_encrypted = Some(true);
    let data = run_organize(req).await;

    let bundle = out.path().join("3DS/Game.bcia");
    assert_eq!(files_under(out.path()), paths(&["3DS/Game.bcia"]));
    assert_eq!(
        bundle_titles(&bundle).await,
        vec![(BASE_TID, VER_BASE), (DLC_TID, VER_DLC)]
    );
    let update = row_for(&data, "Game Update.cia");
    assert_eq!(update.status, FileStatus::Failed, "{update:?}");
    assert!(update.detail.is_some(), "{update:?}");
    for name in ["Game.cia", "Game DLC.cia"] {
        assert_eq!(row_for(&data, name).status, FileStatus::Ok, "{name}");
    }
}

/// A group's members own its bundle path: an input bundle that would be
/// copied to the same path is skipped as a duplicate and kept under move.
#[tokio::test]
async fn an_input_bundle_on_a_new_bundle_path_is_a_duplicate() {
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let stage = TempDir::new().unwrap();
    let other = write_synth_cia(stage.path(), "Other.cia", 0x0004_0000_0004_0000, VER_BASE);
    write_bundle(&lib.path().join("Game.bcia"), &[other]).await;
    write_synth_cia(lib.path(), "Game.cia", BASE_TID, VER_BASE);

    let mut req = bundle_request(lib.path(), out.path(), false);
    req.options.move_source = Some(true);
    let data = run_organize(req).await;

    let bundle = out.path().join("3DS/Game.bcia");
    assert_eq!(files_under(out.path()), paths(&["3DS/Game.bcia"]));
    assert_eq!(bundle_titles(&bundle).await, vec![(BASE_TID, VER_BASE)]);
    let base = row_for(&data, "Game.cia");
    assert_eq!(base.status, FileStatus::Ok, "{base:?}");
    assert_eq!(base.output.as_deref(), Some(bundle.as_path()));
    let copy = row_for(&data, "Game.bcia");
    assert_eq!(copy.status, FileStatus::Skipped, "{copy:?}");
    assert!(copy.detail.is_some(), "{copy:?}");
    assert_eq!(files_under(lib.path()), paths(&["Game.bcia"]));
}

/// A new bundle whose path is a held bundle of another title that is
/// merging: the merge writes the path, the new group writes nothing, and
/// its source is kept under move.
#[tokio::test]
async fn a_new_bundle_on_the_path_of_a_merging_bundle_writes_nothing() {
    const OTHER_BASE: u64 = 0x0004_0000_0004_0000;
    const OTHER_UPDATE: u64 = 0x0004_000E_0004_0000;
    let lib = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let stage = TempDir::new().unwrap();
    let held = [
        write_synth_cia(stage.path(), "Other.cia", OTHER_BASE, VER_BASE),
        write_synth_cia(stage.path(), "Other Update.cia", OTHER_UPDATE, VER1),
    ];
    let bundle = out.path().join("3DS/Game.bcia");
    write_bundle(&bundle, &held).await;
    write_synth_cia(lib.path(), "Game.cia", BASE_TID, VER_BASE);
    write_synth_cia(lib.path(), "Other Update v2.cia", OTHER_UPDATE, VER2);

    let mut req = bundle_request(lib.path(), out.path(), false);
    req.options.move_source = Some(true);
    let data = run_organize(req).await;

    assert_eq!(
        bundle_titles(&bundle).await,
        vec![(OTHER_BASE, VER_BASE), (OTHER_UPDATE, VER2)]
    );
    assert_eq!(files_under(out.path()), paths(&["3DS/Game.bcia"]));
    assert_eq!(row_for(&data, "Other Update v2.cia").status, FileStatus::Ok);
    assert_eq!(row_for(&data, "Game.cia").status, FileStatus::Skipped);
    assert_eq!(files_under(lib.path()), paths(&["Game.cia"]));
}

/// A bundle the run keeps is never replaced by another plan of the run,
/// whatever the conflict policy: a library bundle that would be copied to
/// its path is skipped, and the held bundle stays byte-identical.
#[tokio::test]
async fn a_kept_bundle_is_not_replaced_by_a_copy_under_overwrite() {
    for policy in ["overwrite", "overwrite-invalid"] {
        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        let stage = TempDir::new().unwrap();
        let (bundle, _) = output_with_base_and_update_v1(out.path()).await;
        let before = std::fs::read(&bundle).unwrap();
        write_synth_cia(lib.path(), "Game.cia", BASE_TID, VER_BASE);
        let other = write_synth_cia(stage.path(), "Other.cia", 0x0004_0000_0004_0000, VER_BASE);
        write_bundle(&lib.path().join("Old Name.bcia"), &[other]).await;

        let mut req = bundle_request(lib.path(), out.path(), false);
        req.options.on_conflict = Some(policy.to_string());
        let data = run_organize(req).await;

        assert_eq!(std::fs::read(&bundle).unwrap(), before, "{policy}");
        for name in ["Game.cia", "Old Name.bcia"] {
            let row = row_for(&data, name);
            assert_eq!(row.status, FileStatus::Skipped, "{policy} {name}: {row:?}");
        }
    }
}
