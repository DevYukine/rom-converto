use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn bin() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rom-converto"));
    cmd.env("ROM_CONVERTO_NO_UPDATE_CHECK", "1");
    cmd
}

fn combined(output: &Output) -> String {
    let mut s = String::from_utf8_lossy(&output.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&output.stderr));
    s
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(files_under(&path));
        } else {
            files.push(path);
        }
    }
    files
}

fn has_ext(dir: &Path, ext: &str) -> bool {
    files_under(dir)
        .iter()
        .any(|path| path.extension().and_then(|x| x.to_str()) == Some(ext))
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

fn index_of(lines: &[&str], name: &str) -> usize {
    lines
        .iter()
        .position(|line| line.trim() == name)
        .unwrap_or_else(|| panic!("no line {name:?} in:\n{}", lines.join("\n")))
}

/// The nearest line above `at` whose trimmed text ends in `/`.
fn folder_above(lines: &[&str], at: usize) -> usize {
    lines[..at]
        .iter()
        .rposition(|line| line.trim().ends_with('/'))
        .unwrap_or_else(|| panic!("no folder above {:?} in:\n{}", lines[at], lines.join("\n")))
}

fn count_lines(lines: &[&str], name: &str) -> usize {
    lines.iter().filter(|line| line.trim() == name).count()
}

fn last_non_empty(text: &str) -> &str {
    text.lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default()
}

/// A GBA cartridge with the header complement byte at 0xBD set, so organize
/// plans it as a GBA game.
fn gba_cart() -> Vec<u8> {
    let mut rom = vec![0u8; 0x1000];
    for (i, byte) in rom.iter_mut().enumerate().skip(0xC0) {
        *byte = (i.wrapping_mul(31) ^ (i >> 3)) as u8;
    }
    rom[0xA0..0xA8].copy_from_slice(b"TESTGAME");
    rom[0xAC..0xB0].copy_from_slice(b"ATSE");
    rom[0xB0..0xB2].copy_from_slice(b"01");
    rom[0xB2] = 0x96;
    rom[0xBC] = 1;
    rom[0xBD] = rom[0xA0..0xBD]
        .iter()
        .fold(0u8, |acc, &b| acc.wrapping_sub(b))
        .wrapping_sub(0x19);
    rom
}

/// A 3DS TMD with one content record, id 0. The CDN reader takes the title
/// ID and the record count from the header, so the signature and issuer are
/// left zeroed.
fn three_ds_tmd(title_id: u64) -> Vec<u8> {
    const TITLE_ID: usize = 0x18C;
    const TITLE_VERSION: usize = 0x1DC;
    const CONTENT_COUNT: usize = 0x1DE;
    const INFO_RECORDS: usize = 0x204;
    const CONTENT_RECORDS: usize = 0xB04;
    const CONTENT_RECORD_SIZE: usize = 48;
    let mut tmd = vec![0u8; CONTENT_RECORDS + CONTENT_RECORD_SIZE];
    // RSA-2048 with SHA-256 sets the signature and padding sizes the reader skips.
    tmd[..4].copy_from_slice(&0x0001_0004u32.to_be_bytes());
    tmd[TITLE_ID..TITLE_ID + 8].copy_from_slice(&title_id.to_be_bytes());
    tmd[TITLE_VERSION..TITLE_VERSION + 2].copy_from_slice(&0x0100u16.to_be_bytes());
    tmd[CONTENT_COUNT..CONTENT_COUNT + 2].copy_from_slice(&1u16.to_be_bytes());
    tmd[INFO_RECORDS + 2..INFO_RECORDS + 4].copy_from_slice(&1u16.to_be_bytes());
    tmd
}

/// Two ISOs in sibling folders, `a/one.iso` and `b/two.iso`.
fn two_isos() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    for (folder, name) in [("a", "one.iso"), ("b", "two.iso")] {
        let sub = root.path().join(folder);
        fs::create_dir(&sub).unwrap();
        fs::write(sub.join(name), b"x").unwrap();
    }
    root
}

fn recursive_cso_dry_run(root: &Path, extra: &[&str]) -> Output {
    bin()
        .args(["--dry-run", "cso", "compress", "-R"])
        .arg(root)
        .args(extra)
        .output()
        .unwrap()
}

#[test]
fn organize_dry_run_lists_each_game_once() {
    let library = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();

    let title = library.path().join("3ds").join("Arc Style (Japan)");
    fs::create_dir_all(&title).unwrap();
    fs::write(title.join("tmd"), three_ds_tmd(0x0004_0000_0003_0000)).unwrap();
    // The plan checks the ticket's name and size, so any bytes will do.
    fs::write(title.join("cetk"), [0u8; 0x350]).unwrap();
    fs::write(title.join("00000000"), [0u8; 0x400]).unwrap();
    // No TMD record names this content, so it must fold into the title's row.
    fs::write(title.join("00000019"), [0u8; 0x400]).unwrap();

    let wii_u = library.path().join("wiiu").join("Some Game");
    for name in [
        "meta/meta.xml",
        "code/app.xml",
        "code/cos.xml",
        "content/a.bin",
        "content/b.bin",
    ] {
        let path = wii_u.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"x").unwrap();
    }
    fs::write(library.path().join("readme.txt"), b"notes").unwrap();
    fs::write(library.path().join("Advance Game.gba"), gba_cart()).unwrap();

    let output = bin()
        .args(["--dry-run", "organize"])
        .arg(library.path())
        .arg("--output-dir")
        .arg(out.path())
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(
        fs::read_dir(out.path()).unwrap().count(),
        0,
        "{}",
        combined(&output)
    );

    let text = combined(&output);
    let lines: Vec<&str> = text.lines().collect();
    for hidden in ["00000019", "cetk", "cos.xml", "ctr."] {
        assert!(!text.contains(hidden), "{text}");
    }
    assert!(
        !lines
            .iter()
            .any(|line| line.trim_start().starts_with("Would ")),
        "{text}"
    );
    assert_eq!(text.matches("Arc Style (Japan)/").count(), 1, "{text}");
    assert_eq!(text.matches("Some Game/").count(), 1, "{text}");
    assert!(text.contains("Not recognized (1)"), "{text}");
    assert!(last_non_empty(&text).starts_with("Dry run:"), "{text}");

    let zip = index_of(&lines, "Advance Game.zip");
    let folder = folder_above(&lines, zip);
    assert!(indent(lines[zip]) > indent(lines[folder]), "{text}");
    assert!(zip < index_of(&lines, "Skipped"), "{text}");
}

#[test]
fn cso_recursive_dry_run_lists_each_output_under_its_folder() {
    let root = two_isos();

    let output = recursive_cso_dry_run(root.path(), &[]);

    assert!(output.status.success(), "{}", combined(&output));
    assert!(!has_ext(root.path(), "cso"), "{}", combined(&output));
    let text = combined(&output);
    let lines: Vec<&str> = text.lines().collect();
    for (name, folder) in [("one.cso", "a/"), ("two.cso", "b/")] {
        assert_eq!(count_lines(&lines, name), 1, "{text}");
        let at = index_of(&lines, name);
        assert_eq!(lines[folder_above(&lines, at)].trim(), folder, "{text}");
    }
    assert!(
        last_non_empty(&text).starts_with("Dry run: 2 files planned"),
        "{text}"
    );
}

#[test]
fn cso_recursive_dry_run_overwrite_lists_the_replaced_file_as_needs_attention() {
    let root = two_isos();
    let existing = root.path().join("a").join("one.cso");
    fs::write(&existing, b"original contents").unwrap();

    let output = recursive_cso_dry_run(root.path(), &["--on-conflict", "overwrite"]);

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(fs::read(&existing).unwrap(), b"original contents");
    let text = combined(&output);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(count_lines(&lines, "Needs attention"), 1, "{text}");
    assert!(text.contains("1 needs attention"), "{text}");
}

#[test]
fn cso_recursive_dry_run_skip_lists_the_kept_file_as_skipped() {
    let root = two_isos();
    let existing = root.path().join("a").join("one.cso");
    fs::write(&existing, b"original contents").unwrap();

    let output = recursive_cso_dry_run(root.path(), &["--on-conflict", "skip"]);

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(fs::read(&existing).unwrap(), b"original contents");
    let text = combined(&output);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(count_lines(&lines, "Skipped"), 1, "{text}");
    assert!(text.contains("1 skipped"), "{text}");
}

#[test]
fn single_file_dry_run_keeps_its_one_line() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("one.iso");
    fs::write(&input, b"x").unwrap();

    let output = bin()
        .args(["--dry-run", "cso", "compress"])
        .arg(&input)
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", combined(&output));
    let text = combined(&output);
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("Would compress") && line.contains("[new]")),
        "{text}"
    );
    assert!(!lines.iter().any(|line| line.trim() == "Skipped"), "{text}");
}

#[test]
fn quiet_dry_run_prints_no_plan() {
    let root = two_isos();

    let output = bin()
        .args(["-q", "--dry-run", "cso", "compress", "-R"])
        .arg(root.path())
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", combined(&output));
    let text = combined(&output);
    assert!(
        !text.lines().any(|line| line.starts_with("Dry run")),
        "{text}"
    );
    assert!(!text.lines().any(|line| line.trim() == "a/"), "{text}");
}
