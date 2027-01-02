mod common;

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::path::Path;
use std::process::Output;

use common::nx::{assert_failed, assert_ok, bin, combined};
use rom_converto_lib::zar::ZarReader;
use serde_json::Value;

const GAME: &str = "Game v1.02";
const GAME_ZAR: &str = "Game v1.02.zar";
const EBOOT_LEN: usize = 200_000;
const TITLE: &str = "Synthetic Game";
const TITLE_ID: &str = "PPSA00001";
const CONTENT_VERSION: &str = "01.000.000";
const PARAM_JSON: &str = r#"{"applicationCategoryType":0,"contentId":"UP9000-PPSA00001_00-SYNTHETICPS5000","contentVersion":"01.000.000","localizedParameters":{"defaultLanguage":"en-US","en-US":{"titleName":"Synthetic Game"}},"masterVersion":"01.00","titleId":"PPSA00001"}"#;

/// Relative `/`-joined path to file bytes, `None` for a folder.
type Tree = BTreeMap<String, Option<Vec<u8>>>;

fn run(args: &[&dyn AsRef<OsStr>]) -> Output {
    bin()
        .args(args.iter().map(|a| a.as_ref()))
        .output()
        .unwrap()
}

fn run_ok(args: &[&dyn AsRef<OsStr>]) -> Output {
    let output = run(args);
    assert_ok(&output);
    output
}

fn info_json(args: &[&dyn AsRef<OsStr>]) -> Value {
    serde_json::from_slice(&run_ok(args).stdout).expect("info json")
}

fn write_game(dir: &Path) {
    let pattern: Vec<u8> = (0..4099u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    let eboot: Vec<u8> = pattern.iter().cycle().take(EBOOT_LEN).copied().collect();
    fs::create_dir_all(dir.join("sce_sys")).unwrap();
    fs::create_dir_all(dir.join("sce_module")).unwrap();
    fs::create_dir_all(dir.join("data").join("none")).unwrap();
    fs::write(dir.join("eboot.bin"), eboot).unwrap();
    fs::write(dir.join("sce_sys").join("param.json"), PARAM_JSON).unwrap();
    fs::write(dir.join("sce_module").join("libc.prx"), b"prx\0").unwrap();
    fs::write(dir.join("data").join("empty.dat"), b"").unwrap();
}

fn with_bom(json: &str) -> Vec<u8> {
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(json.as_bytes());
    bytes
}

fn tree(root: &Path) -> Tree {
    fn walk(root: &Path, dir: &Path, out: &mut Tree) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if path.is_dir() {
                out.insert(name, None);
                walk(root, &path, out);
            } else {
                out.insert(name, Some(fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = Tree::new();
    walk(root, root, &mut out);
    out
}

fn assert_same_tree(actual: &Tree, expected: &Tree) {
    assert_eq!(
        actual.keys().collect::<Vec<_>>(),
        expected.keys().collect::<Vec<_>>()
    );
    for (name, content) in expected {
        assert!(actual[name] == *content, "{name} differs");
    }
}

fn assert_ps5_info(json: &Value, source: &str) {
    assert_eq!(json["kind"], "ps5_pkg", "{json}");
    assert_eq!(json["source"], source, "{json}");
    assert_eq!(json["title"], TITLE, "{json}");
    assert_eq!(json["title_id"], TITLE_ID, "{json}");
    assert_eq!(json["content_version"], CONTENT_VERSION, "{json}");
}

#[test]
fn compress_verify_and_extract_round_trip_a_game_folder() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join(GAME);
    write_game(&game);
    let source = tree(&game);

    run_ok(&[&"ps5", &"compress", &game]);
    let zar = dir.path().join(GAME_ZAR);
    assert!(zar.is_file());
    run_ok(&[&"ps5", &"verify", &zar]);

    let out = dir.path().join("out");
    run_ok(&[&"ps5", &"extract", &zar, &out]);
    assert_same_tree(&tree(&out), &source);
}

#[test]
fn zar_holds_eboot_at_its_root() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join(GAME);
    write_game(&game);
    run_ok(&[&"ps5", &"compress", &game]);

    let mut reader = ZarReader::open(File::open(dir.path().join(GAME_ZAR)).unwrap()).unwrap();
    let expected = fs::read(game.join("eboot.bin")).unwrap();
    let actual = reader.read_small_file("eboot.bin", u64::MAX);
    assert!(
        actual.as_deref() == Some(expected.as_slice()),
        "eboot.bin differs"
    );
}

#[test]
fn verify_fails_on_a_damaged_archive() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join(GAME);
    write_game(&game);
    run_ok(&[&"ps5", &"compress", &game]);
    let zar = dir.path().join(GAME_ZAR);
    run_ok(&[&"ps5", &"verify", &zar]);

    let mut bytes = fs::read(&zar).unwrap();
    bytes[100] ^= 0xFF;
    let damaged = dir.path().join("damaged.zar");
    fs::write(&damaged, bytes).unwrap();

    assert_failed(&run(&[&"ps5", &"verify", &damaged]));
}

#[test]
fn folder_missing_eboot_or_param_json_is_refused_with_or_without_dry_run() {
    let dir = tempfile::tempdir().unwrap();
    let no_eboot = dir.path().join("no_eboot");
    write_game(&no_eboot);
    fs::remove_file(no_eboot.join("eboot.bin")).unwrap();
    let no_param = dir.path().join("no_param");
    write_game(&no_param);
    fs::remove_file(no_param.join("sce_sys").join("param.json")).unwrap();
    let before = tree(dir.path());

    for game in [&no_eboot, &no_param] {
        for output in [
            run(&[&"ps5", &"compress", game]),
            run(&[&"--dry-run", &"ps5", &"compress", game]),
        ] {
            assert_failed(&output);
            let text = combined(&output);
            assert!(
                text.contains("eboot.bin") && text.contains("param.json"),
                "{text}"
            );
        }
    }
    assert!(
        tree(dir.path()) == before,
        "a refused folder left files behind"
    );
}

#[test]
fn dry_run_plans_a_game_and_writes_no_zar() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join(GAME);
    write_game(&game);
    let before = tree(dir.path());

    run_ok(&[&"--dry-run", &"ps5", &"compress", &game]);

    assert!(tree(dir.path()) == before, "dry run wrote files");
}

#[test]
fn output_inside_the_game_folder_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join(GAME);
    write_game(&game);
    let before = tree(dir.path());

    assert_failed(&run(&[
        &"ps5",
        &"compress",
        &game,
        &game.join("inside.zar"),
    ]));
    assert!(tree(dir.path()) == before, "a refused output was written");

    let outside = dir.path().join("outside.zar");
    run_ok(&[&"ps5", &"compress", &game, &outside]);
    assert!(outside.is_file());
}

#[test]
fn recursive_packs_each_game_and_skips_other_folders() {
    let dir = tempfile::tempdir().unwrap();
    let lib = dir.path().join("lib");
    write_game(&lib.join("A"));
    write_game(&lib.join("shelf").join("B"));
    fs::create_dir_all(lib.join("notes")).unwrap();
    fs::write(lib.join("notes").join("readme.txt"), b"notes").unwrap();
    let before = tree(&lib);
    let out = dir.path().join("out");

    run_ok(&[&"ps5", &"compress", &"-R", &lib, &"--output-dir", &out]);

    assert_eq!(
        tree(&out).into_keys().collect::<Vec<_>>(),
        ["A.zar", "shelf", "shelf/B.zar"]
    );
    assert!(tree(&lib) == before, "a source folder changed");
}

#[test]
fn delete_source_removes_the_game_folder_after_packing() {
    let dir = tempfile::tempdir().unwrap();
    let lib = dir.path().join("lib");
    let game = lib.join(GAME);
    write_game(&game);

    run_ok(&[&"ps5", &"compress", &game, &"--delete-source"]);

    assert!(!game.exists());
    let zar = lib.join(GAME_ZAR);
    assert!(zar.is_file());
    run_ok(&[&"ps5", &"verify", &zar]);
}

#[test]
fn existing_output_is_kept_unless_forced() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join(GAME);
    write_game(&game);
    let zar = dir.path().join(GAME_ZAR);
    run_ok(&[&"ps5", &"compress", &game]);
    fs::write(&zar, b"original contents").unwrap();

    assert_failed(&run(&[&"ps5", &"compress", &game]));
    assert_eq!(fs::read(&zar).unwrap(), b"original contents");

    run_ok(&[&"ps5", &"compress", &game, &"-f"]);
    run_ok(&[&"ps5", &"verify", &zar]);
}

#[test]
fn info_reads_a_game_folder_and_a_zar_as_ps5() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join(GAME);
    write_game(&game);
    let zar = dir.path().join(GAME_ZAR);
    run_ok(&[&"ps5", &"compress", &game]);

    for (input, source) in [(&game, "folder"), (&zar, "zar")] {
        assert_ps5_info(&info_json(&[&"info", &"--json", input]), source);
        assert_ps5_info(&info_json(&[&"ps5", &"info", &"--json", input]), source);
    }
}

#[test]
fn utf8_bom_in_param_json_still_compresses_and_reads_the_title() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join(GAME);
    write_game(&game);
    fs::write(
        game.join("sce_sys").join("param.json"),
        with_bom(PARAM_JSON),
    )
    .unwrap();
    let zar = dir.path().join(GAME_ZAR);

    run_ok(&[&"ps5", &"compress", &game]);

    for input in [&game, &zar] {
        let json = info_json(&[&"info", &"--json", input]);
        assert_eq!(json["title"], TITLE, "{json}");
    }
}
