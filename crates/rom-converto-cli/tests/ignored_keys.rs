//! A `--keys` file with no keys for the console is ignored with one warning
//! per run, however many files the run reads.

use std::fs;
use std::path::Path;
use std::process::Command;

fn run(args: &[&str], dir: &Path) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_rom-converto"))
        .env("ROM_CONVERTO_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
}

#[test]
fn an_ignored_keys_file_warns_once_per_run() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("games")).unwrap();
    for name in ["a.iso", "b.iso", "a.cia", "b.cia"] {
        fs::write(dir.path().join("games").join(name), [0u8; 4096]).unwrap();
    }
    fs::write(dir.path().join("notes.keys"), "something_else = 00\n").unwrap();

    for args in [
        &["info", "--keys", "notes.keys", "games/a.iso"][..],
        &["info", "--batch", "--keys", "notes.keys", "games"],
        &["ctr", "decrypt", "-R", "--keys", "notes.keys", "games"],
    ] {
        let text = run(args, dir.path());
        assert_eq!(
            text.matches("ignoring notes.keys").count(),
            1,
            "{args:?}: {text}"
        );
    }
}
