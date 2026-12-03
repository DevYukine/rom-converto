//! `info --keys <disc key>` worked in v0.25.0: the disc key goes to `--key`
//! with a deprecation warning.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const DEPRECATED: &str = "--keys with a disc key is deprecated; use --key";

fn run(args: &[&str], dir: &Path) -> String {
    let output: Output = Command::new(env!("CARGO_BIN_EXE_rom-converto"))
        .env("ROM_CONVERTO_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
}

fn setup(image: &str, len: usize) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(image), vec![0u8; len]).unwrap();
    fs::write(
        dir.path().join("custom.dkey"),
        "3A9107C45E28B6D17F02E94C60AD158B",
    )
    .unwrap();
    dir
}

#[test]
fn ps3_info_takes_a_disc_key_given_as_keys() {
    let dir = setup("game.iso", 1 << 20);

    let text = run(
        &["ps3", "info", "--keys", "custom.dkey", "game.iso"],
        dir.path(),
    );

    assert!(text.contains(DEPRECATED), "{text}");
    assert!(text.contains("Data key:  resolved"), "{text}");
}

#[test]
fn info_takes_a_disc_key_given_as_keys() {
    let dir = setup("game.iso", 1 << 20);

    let text = run(&["info", "--keys", "custom.dkey", "game.iso"], dir.path());

    assert!(text.contains(DEPRECATED), "{text}");
}

#[test]
fn wup_info_takes_a_disc_key_given_as_keys() {
    let dir = setup("game.wud", 100_000);

    let text = run(
        &["wup", "info", "--keys", "custom.dkey", "game.wud"],
        dir.path(),
    );

    assert!(text.contains(DEPRECATED), "{text}");
}
