use serde_json::{Value, json};
use std::fs;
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

/// Standard base64 of `png(144, 80)`, the ICON0 fixture.
const ICON0_BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAAJAAAABQCAYAAAA=";

/// A PNG with a real signature and IHDR, which is all `Image::from_png` reads.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    out.extend_from_slice(&13u32.to_be_bytes());
    out.extend_from_slice(b"IHDR");
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&[8, 6, 0, 0, 0]);
    out
}

/// A `\0PSF` blob holding UTF-8 string entries.
fn build_sfo(entries: &[(&str, &str)]) -> Vec<u8> {
    let key_table = 20 + 16 * entries.len();
    let keys_len: usize = entries.iter().map(|(key, _)| key.len() + 1).sum();
    let data_table = (key_table + keys_len).next_multiple_of(4);

    let mut index = Vec::new();
    let mut keys = Vec::new();
    let mut values = Vec::new();
    for (key, value) in entries {
        let slot = (value.len() + 1) as u32;
        index.extend_from_slice(&(keys.len() as u16).to_le_bytes());
        index.extend_from_slice(&0x0204u16.to_le_bytes());
        index.extend_from_slice(&slot.to_le_bytes());
        index.extend_from_slice(&slot.to_le_bytes());
        index.extend_from_slice(&(values.len() as u32).to_le_bytes());
        keys.extend_from_slice(key.as_bytes());
        keys.push(0);
        values.extend_from_slice(value.as_bytes());
        values.push(0);
    }

    let mut out = Vec::new();
    out.extend_from_slice(b"\0PSF");
    out.extend_from_slice(&0x0101u32.to_le_bytes());
    out.extend_from_slice(&(key_table as u32).to_le_bytes());
    out.extend_from_slice(&(data_table as u32).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    out.extend_from_slice(&index);
    out.extend_from_slice(&keys);
    out.resize(data_table, 0);
    out.extend_from_slice(&values);
    out
}

/// A `\0PBP` container with `segments` laid out back to back after the header.
fn build_pbp(segments: [&[u8]; 8]) -> Vec<u8> {
    let mut offsets = [0u32; 8];
    let mut next = 40u32;
    for (offset, segment) in offsets.iter_mut().zip(segments) {
        *offset = next;
        next += segment.len() as u32;
    }

    let mut out = b"\0PBP".to_vec();
    out.extend_from_slice(&0x0001_0000u32.to_le_bytes());
    for offset in offsets {
        out.extend_from_slice(&offset.to_le_bytes());
    }
    for segment in segments {
        out.extend_from_slice(segment);
    }
    out
}

/// An EBOOT.PBP with TITLE "Display Test", a 144x80 ICON0 and a 480x272 PIC1.
fn eboot() -> Vec<u8> {
    let sfo = build_sfo(&[("DISC_ID", "ULUS99999"), ("TITLE", "Display Test")]);
    build_pbp([&sfo, &png(144, 80), &[], &[], &png(480, 272), &[], &[], &[]])
}

#[test]
fn info_json_for_a_pbp_carries_the_display_block() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("EBOOT.PBP");
    fs::write(&file, eboot()).unwrap();

    let output = bin().args(["info", "--json"]).arg(&file).output().unwrap();

    assert!(output.status.success(), "{}", combined(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("png_bytes"), "{stdout}");
    let json: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(json["kind"], "pbp", "{json}");
    assert_eq!(json["display"]["title"], "Display Test", "{json}");
    assert!(json["display"]["publisher"].is_null(), "{json}");
    assert!(json["display"]["description"].is_null(), "{json}");
    assert_eq!(
        json["display"]["icon"],
        json!({"png_base64": ICON0_BASE64, "width": 144, "height": 80}),
        "{json}"
    );
    assert_eq!(json["display"]["background"]["width"], 480, "{json}");
    assert_eq!(json["display"]["background"]["height"], 272, "{json}");
    assert_eq!(
        json["icon"],
        json!({"png_base64": ICON0_BASE64, "width": 144, "height": 80}),
        "{json}"
    );
    assert_eq!(json["background"]["width"], 480, "{json}");
}

#[test]
fn info_batch_json_rows_carry_the_display_block() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("EBOOT.PBP"), eboot()).unwrap();

    let output = bin()
        .args(["info", "--batch", "--json"])
        .arg(dir.path())
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", combined(&output));
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    let rows = json.as_array().unwrap();
    assert_eq!(rows.len(), 1, "{json}");
    assert_eq!(rows[0]["ok"], true, "{json}");
    assert_eq!(rows[0]["info"]["kind"], "pbp", "{json}");
    assert_eq!(
        rows[0]["info"]["display"]["title"], "Display Test",
        "{json}"
    );
}

#[test]
fn info_paths_file_rows_carry_the_display_block() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("EBOOT.PBP");
    fs::write(&file, eboot()).unwrap();
    let paths_file = dir.path().join("paths.txt");
    fs::write(&paths_file, format!("{}\n", file.display())).unwrap();

    let output = bin()
        .args(["info", "--paths-file"])
        .arg(&paths_file)
        .arg("--json")
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", combined(&output));
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    let rows = json.as_array().unwrap();
    assert_eq!(rows.len(), 1, "{json}");
    assert_eq!(rows[0]["ok"], true, "{json}");
    assert_eq!(rows[0]["info"]["kind"], "pbp", "{json}");
    assert_eq!(
        rows[0]["info"]["display"]["title"], "Display Test",
        "{json}"
    );
}

#[test]
fn info_save_icon_writes_the_icon0_png() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("EBOOT.PBP");
    fs::write(&file, eboot()).unwrap();
    let icons = dir.path().join("icons");

    let output = bin()
        .arg("info")
        .arg(&file)
        .arg("--save-icon")
        .arg(&icons)
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", combined(&output));
    let saved: Vec<_> = fs::read_dir(&icons)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("png"))
        .collect();
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert_eq!(fs::read(&saved[0]).unwrap(), png(144, 80));
}
