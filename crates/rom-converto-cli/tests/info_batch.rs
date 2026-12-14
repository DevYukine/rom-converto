//! `rom-converto info --batch` over a folder of title folders, firmware and
//! ROMs, and `info` on a folder no layout claims. Every input is synthetic.

mod common;

use std::fs;
use std::io::Write;
use std::path::Path;

use common::nx::*;
use serde_json::Value;

const SYSTEM_UPDATE: u64 = 0x0100_0000_0000_0816;
const SYSTEM_VERSION: u64 = 0x0100_0000_0000_0809;

/// The NCAs of a plaintext firmware 23.0.1 dump.
fn firmware_files() -> Vec<Entry> {
    let mut sysver = vec![0u8; 0x100];
    sysver[..3].copy_from_slice(&[23, 0, 1]);
    sysver[0x68..0x6E].copy_from_slice(b"23.0.1");
    let image = romfs(&[("file".into(), sysver)]).0;
    vec![
        (
            format!("{}.cnmt.nca", "22".repeat(16)),
            nca(NCA_META, SYSTEM_UPDATE, &[pfs0_section(&[])]),
        ),
        (
            format!("{}.nca", "99".repeat(16)),
            nca(NCA_DATA, SYSTEM_VERSION, &[romfs_section(&image)]),
        ),
    ]
}

fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// A loadiine Wii U title folder, with a ROM inside it the batch must not
/// pick up on its own.
fn write_loadiine(dir: &Path) {
    write(
        &dir.join("code/app.xml"),
        b"<app><title_id>0005000010102000</title_id><title_version>0010</title_version>\
          <os_version>000500101000400A</os_version><sdk_version>21204</sdk_version></app>",
    );
    write(&dir.join("code/cos.xml"), b"<app></app>");
    write(&dir.join("meta/meta.xml"), b"<menu></menu>");
    write(&dir.join("content/inner.nes"), &nes_rom());
}

fn nes_rom() -> Vec<u8> {
    let mut rom = b"NES\x1a\x01\x00".to_vec();
    rom.resize(16 + 0x4000, 0);
    rom
}

#[test]
fn batch_reads_title_folders_and_firmware_zips_as_one_entry_each() {
    let env = Env::new();
    let library = env.dir.path().join("library");
    let title = library.join("Game [0005000010102000]");
    write_loadiine(&title);
    write(&library.join("game.nes"), &nes_rom());
    write(&library.join("sub/other.nes"), &nes_rom());
    let firmware_zip = library.join("Firmware 23.0.1.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&firmware_zip).unwrap());
    for (name, data) in firmware_files() {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&data).unwrap();
    }
    zip.finish().unwrap();
    // A linked folder is neither walked nor read.
    #[cfg(unix)]
    std::os::unix::fs::symlink(&title, library.join("link")).unwrap();

    let output = run(&[
        &"info", &"--batch", &library, &"--json", &"--keys", &env.keys,
    ]);
    assert_ok(&output);
    let rows: Vec<Value> = serde_json::from_slice(&output.stdout).expect("batch json");
    let kind_of = |path: &Path| -> Vec<Value> {
        rows.iter()
            .filter(|row| row["path"] == path.display().to_string())
            .map(|row| row["info"]["kind"].clone())
            .collect()
    };
    assert_eq!(kind_of(&title), ["wup"], "{rows:#?}");
    assert_eq!(kind_of(&firmware_zip), ["nx_firmware"], "{rows:#?}");
    assert_eq!(kind_of(&library.join("game.nes")), ["retro"], "{rows:#?}");
    assert_eq!(
        kind_of(&library.join("sub/other.nes")),
        ["retro"],
        "{rows:#?}"
    );
    assert_eq!(rows.len(), 4, "{rows:#?}");
}

/// An `EBOOT.PBP` whose eight segments are all empty.
fn eboot() -> Vec<u8> {
    let mut bytes = b"\0PBP".to_vec();
    bytes.extend_from_slice(&0x1_0000u32.to_le_bytes());
    for _ in 0..8 {
        bytes.extend_from_slice(&0x28u32.to_le_bytes());
    }
    bytes
}

/// Runs `info --batch --json` on `dir` and returns its rows.
fn batch_rows(env: &Env, dir: &Path) -> Vec<Value> {
    let output = run(&[&"info", &"--batch", &dir, &"--json", &"--keys", &env.keys]);
    assert_ok(&output);
    serde_json::from_slice(&output.stdout).expect("batch json")
}

fn row_paths(rows: &[Value]) -> Vec<String> {
    let mut paths: Vec<String> = rows
        .iter()
        .map(|row| row["path"].as_str().unwrap().to_string())
        .collect();
    paths.sort();
    paths
}

#[test]
fn batch_reads_each_game_folder_of_a_psp_game_folder() {
    let env = Env::new();
    let games = env.dir.path().join("PSP/GAME");
    write(&games.join("A/EBOOT.PBP"), &eboot());
    write(&games.join("B/EBOOT.PBP"), &eboot());
    write(&games.join("game.nes"), &nes_rom());

    // The batch root is never read whole, so the game folder sits below it.
    let rows = batch_rows(&env, &env.dir.path().join("PSP"));
    let want: Vec<String> = ["A", "B", "game.nes"]
        .iter()
        .map(|name| games.join(name).display().to_string())
        .collect();
    assert_eq!(row_paths(&rows), want, "{rows:#?}");
    for row in &rows {
        assert_eq!(row["ok"], true, "{row:#?}");
    }
}

#[test]
fn batch_walks_a_game_folder_with_a_stray_nca() {
    let env = Env::new();
    let library = env.dir.path().join("library");
    write(&library.join("switch/game.nsp"), b"not a real nsp");
    write(&library.join("switch/stray.nca"), b"not a real nca");

    let rows = batch_rows(&env, &library);
    let want = [library.join("switch/game.nsp").display().to_string()];
    assert_eq!(row_paths(&rows), want, "{rows:#?}");
}

#[test]
fn info_on_a_folder_no_layout_claims_names_the_layouts_it_reads() {
    let env = Env::new();
    let empty = env.dir.path().join("empty");
    fs::create_dir_all(&empty).unwrap();

    let output = run(&[&"info", &empty]);
    assert_failed(&output);
    let text = combined(&output);
    assert!(text.contains("is not a folder layout info reads"), "{text}");
    assert!(text.contains("Wii U loadiine folders"), "{text}");
    assert!(text.contains("Switch RAW dumps"), "{text}");
}
