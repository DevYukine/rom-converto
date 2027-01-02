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

fn organize(input: &Path, output_dir: &Path, extra: &[&str]) -> Output {
    bin()
        .arg("organize")
        .arg(input)
        .arg("--output-dir")
        .arg(output_dir)
        .args(extra)
        .output()
        .unwrap()
}

fn organize_with_config(config: &Path, input: &Path, output_dir: &Path, extra: &[&str]) -> Output {
    bin()
        .arg("--config")
        .arg(config)
        .arg("organize")
        .arg(input)
        .arg("--output-dir")
        .arg(output_dir)
        .args(extra)
        .output()
        .unwrap()
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(files_under(&path));
        } else {
            files.push(path);
        }
    }
    files
}

fn files_ending_with(dir: &Path, suffix: &str) -> Vec<PathBuf> {
    files_under(dir)
        .into_iter()
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .ends_with(suffix)
        })
        .collect()
}

/// The one output with this suffix, wherever its console folder put it.
fn only_output(dir: &Path, suffix: &str) -> PathBuf {
    let mut found = files_ending_with(dir, suffix);
    assert_eq!(found.len(), 1, "{found:?}");
    found.remove(0)
}

/// A GBA cartridge named TESTGAME, game code ATSE, version 1, with the
/// complement header check the parser verifies at 0xBD.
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

/// A DS cartridge named TESTDS, game code ATDE, ROM version 2, with no
/// banner and no secure area.
fn nds_cart() -> Vec<u8> {
    let mut rom = vec![0u8; 0x1000];
    for (i, byte) in rom.iter_mut().enumerate().skip(0x200) {
        *byte = (i.wrapping_mul(31) ^ (i >> 3)) as u8;
    }
    rom[..6].copy_from_slice(b"TESTDS");
    rom[0x00C..0x010].copy_from_slice(b"ATDE");
    rom[0x010..0x012].copy_from_slice(b"01");
    rom[0x01E] = 2;
    rom
}

/// A raw MODE1/2352 Saturn track. The first sector carries the IP header at
/// the MODE1 data offset, which is where the sector probe looks.
fn saturn_track() -> Vec<u8> {
    let mut track: Vec<u8> = (0..2352 * 4)
        .map(|i: usize| (i.wrapping_mul(31) ^ (i >> 3)) as u8)
        .collect();
    track[1..12].fill(0xFF);
    track[0x10..0x20].copy_from_slice(b"SEGA SEGASATURN ");
    track[0x20..0x30].copy_from_slice(b"SEGA TP T-000   ");
    track[0x50..0x5A].copy_from_slice(b"JTUE      ");
    track[0x70..0x79].copy_from_slice(b"TEST GAME");
    track
}

fn audio_track() -> Vec<u8> {
    (0..2352 * 2)
        .map(|i: usize| (i.wrapping_mul(7) ^ 0x5A) as u8)
        .collect()
}

/// Writes a two-track Saturn cue set named `sheet`, with track 1 as MODE1
/// data and track 2 as audio. Returns the sheet text and both track images.
fn write_saturn_set(
    dir: &Path,
    sheet: &str,
    track1: &str,
    track2: &str,
) -> (String, Vec<u8>, Vec<u8>) {
    let text = format!(
        "FILE \"{track1}\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\nFILE \"{track2}\" BINARY\n  TRACK 02 AUDIO\n    INDEX 01 00:00:00\n"
    );
    let (bin1, bin2) = (saturn_track(), audio_track());
    fs::write(dir.join(sheet), &text).unwrap();
    fs::write(dir.join(track1), &bin1).unwrap();
    fs::write(dir.join(track2), &bin2).unwrap();
    (text, bin1, bin2)
}

#[test]
fn tokens_name_a_gba_cart() {
    let input = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    fs::write(input.path().join("Game.gba"), gba_cart()).unwrap();

    let output = organize(
        input.path(),
        out.path(),
        &["--output-template", "{title} [{serial}] (v{version}).{ext}"],
    );

    assert!(output.status.success(), "{}", combined(&output));
    let outputs = files_under(out.path());
    assert_eq!(outputs.len(), 1, "{outputs:?}");
    assert_eq!(outputs[0].file_name().unwrap(), "TESTGAME [ATSE] (v1).zip");
}

#[test]
fn tokens_name_an_nds_cart() {
    let input = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    fs::write(input.path().join("Game.nds"), nds_cart()).unwrap();

    let output = organize(
        input.path(),
        out.path(),
        &["--output-template", "{serial} (v{version}).{ext}"],
    );

    assert!(output.status.success(), "{}", combined(&output));
    let outputs = files_under(out.path());
    assert_eq!(outputs.len(), 1, "{outputs:?}");
    assert_eq!(outputs[0].file_name().unwrap(), "ATDE (v2).zip");
}

#[test]
fn output_template_lowercases_a_token_from_the_flag() {
    let input = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    fs::write(input.path().join("Some Game (USA).gba"), gba_cart()).unwrap();

    let output = organize(
        input.path(),
        out.path(),
        &["--output-template", "{romm}/{basename:lower}.{ext}"],
    );

    assert!(output.status.success(), "{}", combined(&output));
    let outputs = files_under(out.path());
    assert_eq!(outputs.len(), 1, "{outputs:?}");
    assert_eq!(
        outputs[0].strip_prefix(out.path()).unwrap(),
        Path::new("gba/some game (usa).zip")
    );
}

#[test]
fn no_compress_copies_a_cart_unzipped() {
    let input = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let rom = gba_cart();
    fs::write(input.path().join("Game.gba"), &rom).unwrap();

    let output = organize(input.path(), out.path(), &["--no-compress"]);

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(
        fs::read(out.path().join("Game Boy Advance").join("Game.gba")).unwrap(),
        rom
    );
    assert!(files_ending_with(out.path(), ".zip").is_empty());
}

#[test]
fn no_compress_copies_a_cue_set_with_a_rewritten_sheet() {
    let input = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let (sheet, track1, track2) = write_saturn_set(
        input.path(),
        "Orig Game.cue",
        "Orig Game (Track 1).bin",
        "Orig Game (Track 2).bin",
    );

    let output = organize(
        input.path(),
        out.path(),
        &[
            "--no-compress",
            "--output-template",
            "{console}/Renamed Game.{ext}",
        ],
    );

    assert!(output.status.success(), "{}", combined(&output));
    let saturn = out.path().join("Saturn");
    let expected = sheet
        .replace(
            "\"Orig Game (Track 1).bin\"",
            "\"Renamed Game (Track 1).bin\"",
        )
        .replace(
            "\"Orig Game (Track 2).bin\"",
            "\"Renamed Game (Track 2).bin\"",
        );
    assert_eq!(
        fs::read_to_string(saturn.join("Renamed Game.cue")).unwrap(),
        expected
    );
    assert_eq!(
        fs::read(saturn.join("Renamed Game (Track 1).bin")).unwrap(),
        track1
    );
    assert_eq!(
        fs::read(saturn.join("Renamed Game (Track 2).bin")).unwrap(),
        track2
    );
    assert!(files_ending_with(out.path(), ".chd").is_empty());
}

#[test]
fn no_compress_names_foreign_tracks_by_number() {
    let input = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let (sheet, track1, track2) = write_saturn_set(input.path(), "disc.cue", "t1.bin", "t2.bin");

    let output = organize(
        input.path(),
        out.path(),
        &[
            "--no-compress",
            "--output-template",
            "{console}/Renamed Game.{ext}",
        ],
    );

    assert!(output.status.success(), "{}", combined(&output));
    let saturn = out.path().join("Saturn");
    let expected = sheet
        .replace("\"t1.bin\"", "\"Renamed Game (Track 1).bin\"")
        .replace("\"t2.bin\"", "\"Renamed Game (Track 2).bin\"");
    assert_eq!(
        fs::read_to_string(saturn.join("Renamed Game.cue")).unwrap(),
        expected
    );
    assert_eq!(
        fs::read(saturn.join("Renamed Game (Track 1).bin")).unwrap(),
        track1
    );
    assert_eq!(
        fs::read(saturn.join("Renamed Game (Track 2).bin")).unwrap(),
        track2
    );
    assert!(files_ending_with(out.path(), ".chd").is_empty());
}

#[test]
fn bundle_is_rejected_with_no_compress_or_no_decrypt() {
    let input = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    fs::write(input.path().join("Game.gba"), gba_cart()).unwrap();

    for flag in ["--no-compress", "--no-decrypt"] {
        let output = organize(input.path(), out.path(), &["--bundle", flag]);
        let text = combined(&output);

        assert!(!output.status.success(), "{flag}: {text}");
        // Clap's unknown-argument error also exits non-zero and echoes
        // `--bundle` in its usage line, so the flag itself must parse.
        assert!(
            !text.contains(&format!("unexpected argument '{flag}'")),
            "{flag}: {text}"
        );
        assert!(
            text.contains(&format!("--bundle cannot be combined with {flag}")),
            "{flag}: {text}"
        );
    }
    assert!(files_under(out.path()).is_empty());
}

#[test]
fn skip_flags_are_accepted() {
    let input = tempfile::tempdir().unwrap();
    fs::write(input.path().join("Game.gba"), gba_cart()).unwrap();

    let out = tempfile::tempdir().unwrap();
    let output = organize(
        input.path(),
        out.path(),
        &["--no-decrypt", "--no-trim", "--no-migrate"],
    );
    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(
        only_output(out.path(), ".zip").file_name().unwrap(),
        "Game.zip"
    );

    let out = tempfile::tempdir().unwrap();
    let output = organize(input.path(), out.path(), &["--no-compress=false"]);
    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(
        only_output(out.path(), ".zip").file_name().unwrap(),
        "Game.zip"
    );
}

#[test]
fn no_compress_from_the_config_file() {
    let input = tempfile::tempdir().unwrap();
    let config_dir = tempfile::tempdir().unwrap();
    let config = config_dir.path().join("rom-converto.toml");
    let rom = gba_cart();
    fs::write(input.path().join("Game.gba"), &rom).unwrap();
    fs::write(&config, "[organize]\nno_compress = true\n").unwrap();

    let out = tempfile::tempdir().unwrap();
    let output = organize_with_config(&config, input.path(), out.path(), &[]);
    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(fs::read(only_output(out.path(), ".gba")).unwrap(), rom);
    assert!(files_ending_with(out.path(), ".zip").is_empty());

    let out = tempfile::tempdir().unwrap();
    let output = organize_with_config(&config, input.path(), out.path(), &["--no-compress=false"]);
    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(
        only_output(out.path(), ".zip").file_name().unwrap(),
        "Game.zip"
    );
}

#[test]
fn output_template_lowercases_a_token_from_the_config_file() {
    let input = tempfile::tempdir().unwrap();
    let config_dir = tempfile::tempdir().unwrap();
    let config = config_dir.path().join("rom-converto.toml");
    fs::write(input.path().join("Some Game (USA).gba"), gba_cart()).unwrap();
    fs::write(
        &config,
        "[organize]\noutput_template = \"{romm}/{basename:lower}.{ext}\"\n",
    )
    .unwrap();

    let out = tempfile::tempdir().unwrap();
    let output = organize_with_config(&config, input.path(), out.path(), &[]);
    assert!(output.status.success(), "{}", combined(&output));
    let outputs = files_under(out.path());
    assert_eq!(outputs.len(), 1, "{outputs:?}");
    assert_eq!(
        outputs[0].strip_prefix(out.path()).unwrap(),
        Path::new("gba/some game (usa).zip")
    );
}
