use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const KIB: usize = 1 << 10;
const MIB: usize = 1 << 20;

const NINTENDO_LOGO: [u8; 156] = [
    0x24, 0xFF, 0xAE, 0x51, 0x69, 0x9A, 0xA2, 0x21, 0x3D, 0x84, 0x82, 0x0A, 0x84, 0xE4, 0x09, 0xAD,
    0x11, 0x24, 0x8B, 0x98, 0xC0, 0x81, 0x7F, 0x21, 0xA3, 0x52, 0xBE, 0x19, 0x93, 0x09, 0xCE, 0x20,
    0x10, 0x46, 0x4A, 0x4A, 0xF8, 0x27, 0x31, 0xEC, 0x58, 0xC7, 0xE8, 0x33, 0x82, 0xE3, 0xCE, 0xBF,
    0x85, 0xF4, 0xDF, 0x94, 0xCE, 0x4B, 0x09, 0xC1, 0x94, 0x56, 0x8A, 0xC0, 0x13, 0x72, 0xA7, 0xFC,
    0x9F, 0x84, 0x4D, 0x73, 0xA3, 0xCA, 0x9A, 0x61, 0x58, 0x97, 0xA3, 0x27, 0xFC, 0x03, 0x98, 0x76,
    0x23, 0x1D, 0xC7, 0x61, 0x03, 0x04, 0xAE, 0x56, 0xBF, 0x38, 0x84, 0x00, 0x40, 0xA7, 0x0E, 0xFD,
    0xFF, 0x52, 0xFE, 0x03, 0x6F, 0x95, 0x30, 0xF1, 0x97, 0xFB, 0xC0, 0x85, 0x60, 0xD6, 0x80, 0x25,
    0xA9, 0x63, 0xBE, 0x03, 0x01, 0x4E, 0x38, 0xE2, 0xF9, 0xA2, 0x34, 0xFF, 0xBB, 0x3E, 0x03, 0x44,
    0x78, 0x00, 0x90, 0xCB, 0x88, 0x11, 0x3A, 0x94, 0x65, 0xC0, 0x7C, 0x63, 0x87, 0xF0, 0x3C, 0xAF,
    0xD6, 0x25, 0xE4, 0x8B, 0x38, 0x0A, 0xAC, 0x72, 0x21, 0xD4, 0xF8, 0x07,
];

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

/// A failed run must come from the command itself. Clap exits with 2 for an
/// unknown subcommand, which would otherwise look like a rejected ROM.
fn assert_failed_run(output: &Output) {
    assert!(!output.status.success(), "{}", combined(output));
    assert_ne!(output.status.code(), Some(2), "{}", combined(output));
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

fn listing(dir: &Path) -> Vec<PathBuf> {
    let mut files = files_under(dir);
    files.sort();
    files
}

/// The one output with this suffix, wherever its console folder put it.
fn only_output(dir: &Path, suffix: &str) -> PathBuf {
    let mut found: Vec<PathBuf> = files_under(dir)
        .into_iter()
        .filter(|path| path.to_string_lossy().ends_with(suffix))
        .collect();
    assert_eq!(found.len(), 1, "{found:?}");
    found.remove(0)
}

/// The first archived member whose name ends with `suffix`.
fn zip_member(zip_path: &Path, suffix: &str) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(File::open(zip_path).unwrap()).unwrap();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        let name = entry.name().unwrap().into_owned();
        if name.ends_with(suffix) {
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            return bytes;
        }
    }
    panic!("no {suffix} member in {}", zip_path.display());
}

fn assert_bytes_eq(actual: &[u8], expected: &[u8], what: &str) {
    let first_diff = actual.iter().zip(expected).position(|(a, b)| a != b);
    assert!(
        actual.len() == expected.len() && first_diff.is_none(),
        "{what}: {} bytes against {} expected, first difference at {first_diff:?}",
        actual.len(),
        expected.len(),
    );
}

/// `game.gba` becomes `game.trimmed.gba`, the name `trim` and `untrim` derive.
fn tagged(name: &str, tag: &str) -> String {
    let (stem, ext) = name.rsplit_once('.').unwrap();
    format!("{stem}.{tag}.{ext}")
}

/// Filler that never reads as padding: no byte is 0x00 or 0xFF.
fn filler(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| match (i * 7 + 1) as u8 {
            0x00 | 0xFF => 0x5A,
            byte => byte,
        })
        .collect()
}

/// A GBA image with the logo at 0x04, the fixed byte at 0xB2, and a data tail
/// that is not padding.
fn gba(data_len: usize) -> Vec<u8> {
    let mut rom = filler(data_len);
    rom[0x04..0xA0].copy_from_slice(&NINTENDO_LOGO);
    rom[0xB2] = 0x96;
    *rom.last_mut().unwrap() = 0x42;
    rom
}

/// A DS image whose header names `data_len` as its used size, on a chip of
/// `128 KiB << capacity_code`.
fn nds(data_len: usize, capacity_code: u8) -> Vec<u8> {
    let mut rom = filler(data_len);
    rom[..0x200].fill(0);
    rom[..8].copy_from_slice(b"TRIMTEST");
    rom[0x14] = capacity_code;
    rom[0x80..0x84].copy_from_slice(&(data_len as u32).to_le_bytes());
    rom[0xC0..0x15C].copy_from_slice(&NINTENDO_LOGO);
    rom[0x15C..0x15E].copy_from_slice(&[0x56, 0xCF]);
    *rom.last_mut().unwrap() = 0x42;
    rom
}

fn padded(mut data: Vec<u8>, full_len: usize, fill: u8) -> Vec<u8> {
    assert!(data.len() <= full_len);
    data.resize(full_len, fill);
    data
}

/// A 2 MiB DS image whose used size reaches into the padding: the last KiB of
/// the used area is `fill`, so the data itself ends before the header's size.
fn nds_used_size_in_padding(fill: u8) -> Vec<u8> {
    let used = 1280 * KIB;
    let mut rom = nds(used, 4);
    rom[used - KIB..used].fill(fill);
    padded(rom, 2 * MIB, fill)
}

/// CRC-32/IEEE, computed bit by bit so the test does not share code with the product.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// The 12-byte footer: `RW`, the fill byte, the pad length in 5 LE bytes, then
/// CRC-32 LE over the first 8 bytes.
fn footer(fill: u8, pad_len: usize) -> Vec<u8> {
    let mut bytes = b"RW".to_vec();
    bytes.push(fill);
    bytes.extend_from_slice(&(pad_len as u64).to_le_bytes()[..5]);
    let crc = crc32(&bytes);
    bytes.extend_from_slice(&crc.to_le_bytes());
    bytes
}

/// The 14-byte `RWT\x01` layout. Trim never writes it, but untrim still reads it.
fn legacy_footer(fill: u8, pad_len: usize) -> Vec<u8> {
    let mut bytes = b"RWT\x01".to_vec();
    bytes.push(fill);
    bytes.extend_from_slice(&(pad_len as u64).to_le_bytes()[..5]);
    let crc = crc32(&bytes);
    bytes.extend_from_slice(&crc.to_le_bytes());
    bytes
}

fn trim_bytes(dir: &Path, name: &str, rom: &[u8]) -> Output {
    let input = dir.join(name);
    fs::write(&input, rom).unwrap();
    bin().arg("trim").arg(&input).output().unwrap()
}

fn untrim_bytes(dir: &Path, name: &str, rom: &[u8]) -> Output {
    let input = dir.join(name);
    fs::write(&input, rom).unwrap();
    bin().arg("untrim").arg(&input).output().unwrap()
}

/// Organizes one ROM into a fresh folder and returns its archived member.
fn organized_member(name: &str, rom: &[u8], extra: &[&str]) -> Vec<u8> {
    let input = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    fs::write(input.path().join(name), rom).unwrap();
    let output = organize(input.path(), out.path(), extra);
    assert!(output.status.success(), "{}", combined(&output));
    let ext = Path::new(name).extension().unwrap().to_string_lossy();
    zip_member(&only_output(out.path(), ".zip"), &format!(".{ext}"))
}

/// Trims `name`, untrims the result, and checks the bytes match `original`.
fn assert_round_trip(name: &str, original: &[u8]) {
    let dir = tempfile::tempdir().unwrap();
    let trim = trim_bytes(dir.path(), name, original);
    assert!(trim.status.success(), "{}", combined(&trim));
    let trimmed = tagged(name, "trimmed");
    let untrim = bin()
        .arg("untrim")
        .arg(dir.path().join(&trimmed))
        .output()
        .unwrap();
    assert!(untrim.status.success(), "{}", combined(&untrim));
    let restored = fs::read(dir.path().join(tagged(&trimmed, "untrimmed"))).unwrap();
    assert_bytes_eq(&restored, original, name);
}

fn write_batch_tree(input: &Path) {
    fs::create_dir_all(input.join("sub")).unwrap();
    fs::write(input.join("game.gba"), padded(gba(256 * KIB), MIB, 0xFF)).unwrap();
    fs::write(
        input.join("sub").join("card.nds"),
        padded(nds(256 * KIB, 3), MIB, 0xFF),
    )
    .unwrap();
    fs::write(
        input.join("sub").join("handheld.dsi"),
        padded(nds(256 * KIB, 3), MIB, 0xFF),
    )
    .unwrap();
    fs::write(input.join("notes.txt"), b"not a rom").unwrap();
}

fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
    let opts: zip::write::SimpleFileOptions =
        zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, data) in entries {
        zip.start_file(*name, opts).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
}

#[test]
fn trim_writes_a_smaller_copy_ending_in_a_footer() {
    let dir = tempfile::tempdir().unwrap();
    let original = padded(gba(256 * KIB), MIB, 0xFF);

    let output = trim_bytes(dir.path(), "game.gba", &original);

    assert!(output.status.success(), "{}", combined(&output));
    assert_bytes_eq(
        &fs::read(dir.path().join("game.gba")).unwrap(),
        &original,
        "input changed",
    );
    let trimmed = fs::read(dir.path().join("game.trimmed.gba")).unwrap();
    assert!(trimmed.len() < original.len());
    let (data, tail) = trimmed.split_at(trimmed.len() - 12);
    assert_eq!(&tail[..2], b"RW");
    assert_eq!(tail[2], 0xFF);
    assert_eq!(&tail[8..], &crc32(&tail[..8]).to_le_bytes()[..]);
    assert_eq!(data.len() % 512, 0);
    let mut pad_len = [0u8; 8];
    pad_len[..5].copy_from_slice(&tail[3..8]);
    assert_eq!(
        data.len() as u64 + u64::from_le_bytes(pad_len),
        original.len() as u64
    );
}

#[test]
fn trim_then_untrim_restores_gba_with_ff_fill() {
    assert_round_trip("game.gba", &padded(gba(256 * KIB), MIB, 0xFF));
}

#[test]
fn trim_then_untrim_restores_gba_with_00_fill() {
    assert_round_trip("game.gba", &padded(gba(256 * KIB), MIB, 0x00));
}

#[test]
fn trim_then_untrim_restores_nds_with_ff_fill() {
    assert_round_trip("game.nds", &padded(nds(1280 * KIB, 4), 2 * MIB, 0xFF));
}

#[test]
fn trim_then_untrim_restores_nds_used_size_inside_padding() {
    assert_round_trip("game.nds", &nds_used_size_in_padding(0xFF));
}

#[test]
fn trim_then_untrim_restores_nds_used_size_inside_padding_with_00_fill() {
    assert_round_trip("game.nds", &nds_used_size_in_padding(0x00));
}

#[test]
fn trim_then_untrim_restores_gba_data_that_ends_in_ff() {
    let mut data = gba(256 * KIB);
    let len = data.len();
    data[len - 5..].fill(0xFF);
    assert_round_trip("game.gba", &padded(data, MIB, 0xFF));
}

#[test]
fn trim_keeps_nds_used_size_when_the_tail_is_fill() {
    let dir = tempfile::tempdir().unwrap();

    let output = trim_bytes(dir.path(), "game.nds", &nds_used_size_in_padding(0xFF));

    assert!(output.status.success(), "{}", combined(&output));
    let trimmed = fs::read(dir.path().join("game.trimmed.nds")).unwrap();
    assert_eq!(trimmed.len() - 12, 1280 * KIB);
}

#[test]
fn untrim_restores_legacy_14_byte_footer() {
    let data = gba(256 * KIB);
    let expected = padded(data.clone(), MIB, 0xFF);
    let mut file = data;
    file.extend(legacy_footer(0xFF, MIB - 256 * KIB));
    let dir = tempfile::tempdir().unwrap();

    let output = untrim_bytes(dir.path(), "game.trimmed.gba", &file);

    assert!(output.status.success(), "{}", combined(&output));
    assert_bytes_eq(
        &fs::read(dir.path().join("game.trimmed.untrimmed.gba")).unwrap(),
        &expected,
        "restored bytes",
    );
}

#[test]
fn untrim_restores_footer_with_non_power_of_two_size() {
    let data = gba(256 * KIB);
    let expected = padded(data.clone(), 3 * MIB, 0xFF);
    let mut file = data;
    file.extend(footer(0xFF, 3 * MIB - 256 * KIB));
    let dir = tempfile::tempdir().unwrap();

    let output = untrim_bytes(dir.path(), "game.trimmed.gba", &file);

    assert!(output.status.success(), "{}", combined(&output));
    assert_bytes_eq(
        &fs::read(dir.path().join("game.trimmed.untrimmed.gba")).unwrap(),
        &expected,
        "restored bytes",
    );
}

#[test]
fn untrim_without_footer_pads_nds_to_chip_size() {
    let data = nds(1536 * KIB, 5);
    let expected = padded(data.clone(), 4 * MIB, 0xFF);
    let dir = tempfile::tempdir().unwrap();

    let output = untrim_bytes(dir.path(), "game.nds", &data);

    assert!(output.status.success(), "{}", combined(&output));
    assert!(combined(&output).contains("guess"), "{}", combined(&output));
    assert_bytes_eq(
        &fs::read(dir.path().join("game.untrimmed.nds")).unwrap(),
        &expected,
        "restored bytes",
    );
}

#[test]
fn untrim_without_footer_pads_gba_to_next_power_of_two() {
    let data = gba(192 * KIB);
    let expected = padded(data.clone(), 256 * KIB, 0xFF);
    let dir = tempfile::tempdir().unwrap();

    let output = untrim_bytes(dir.path(), "game.gba", &data);

    assert!(output.status.success(), "{}", combined(&output));
    assert!(combined(&output).contains("guess"), "{}", combined(&output));
    assert_bytes_eq(
        &fs::read(dir.path().join("game.untrimmed.gba")).unwrap(),
        &expected,
        "restored bytes",
    );
}

#[test]
fn untrim_ignores_footer_with_bad_crc() {
    let data = gba(192 * KIB);
    let mut bad = footer(0xFF, 64 * KIB);
    let last = bad.len() - 1;
    bad[last] ^= 0x01;
    let mut file = data;
    file.extend(bad);
    // The damaged footer is plain data now, so the file pads to the next power of two.
    let expected = padded(file.clone(), 256 * KIB, 0xFF);
    let dir = tempfile::tempdir().unwrap();

    let output = untrim_bytes(dir.path(), "game.trimmed.gba", &file);

    assert!(output.status.success(), "{}", combined(&output));
    assert!(combined(&output).contains("guess"), "{}", combined(&output));
    assert_bytes_eq(
        &fs::read(dir.path().join("game.trimmed.untrimmed.gba")).unwrap(),
        &expected,
        "restored bytes",
    );
}

#[test]
fn trim_without_padding_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();

    let output = trim_bytes(dir.path(), "game.gba", &gba(192 * KIB));

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(listing(dir.path()), vec![dir.path().join("game.gba")]);
}

#[test]
fn trim_of_an_already_trimmed_file_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let trim = trim_bytes(dir.path(), "game.gba", &padded(gba(256 * KIB), MIB, 0xFF));
    assert!(trim.status.success(), "{}", combined(&trim));
    let trimmed = dir.path().join("game.trimmed.gba");
    let before_bytes = fs::read(&trimmed).unwrap();
    let before_files = listing(dir.path());

    let output = bin().arg("trim").arg(&trimmed).output().unwrap();

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(listing(dir.path()), before_files);
    assert_bytes_eq(&fs::read(&trimmed).unwrap(), &before_bytes, "trimmed file");
}

#[test]
fn untrim_of_a_full_size_rom_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();

    let output = untrim_bytes(dir.path(), "game.gba", &gba(MIB));

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(listing(dir.path()), vec![dir.path().join("game.gba")]);
}

#[test]
fn trim_skips_a_file_without_a_cartridge_logo() {
    let dir = tempfile::tempdir().unwrap();
    let mut rom = vec![0xAB; 32 * KIB];
    rom.extend(vec![0xFF; 32 * KIB]);

    let output = trim_bytes(dir.path(), "game.gba", &rom);

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(listing(dir.path()), vec![dir.path().join("game.gba")]);
    assert_bytes_eq(
        &fs::read(dir.path().join("game.gba")).unwrap(),
        &rom,
        "input",
    );
}

#[test]
fn untrim_skips_a_file_without_a_logo_or_a_footer() {
    let dir = tempfile::tempdir().unwrap();
    let rom = vec![0xAB; 64 * KIB];

    let output = untrim_bytes(dir.path(), "game.gba", &rom);

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(listing(dir.path()), vec![dir.path().join("game.gba")]);
}

#[test]
fn untrim_footer_above_512_mib_fails_without_output() {
    let dir = tempfile::tempdir().unwrap();
    let mut file = gba(64 * KIB);
    file.extend(footer(0xFF, 512 * MIB));

    let output = untrim_bytes(dir.path(), "game.trimmed.gba", &file);

    assert_failed_run(&output);
    assert_eq!(
        listing(dir.path()),
        vec![dir.path().join("game.trimmed.gba")]
    );
}

#[test]
fn untrim_honours_footer_without_nintendo_logo() {
    let dir = tempfile::tempdir().unwrap();
    let data = vec![0xAB; 256 * KIB];
    let expected = padded(data.clone(), MIB, 0xFF);
    let mut file = data;
    file.extend(footer(0xFF, MIB - 256 * KIB));

    let output = untrim_bytes(dir.path(), "game.trimmed.gba", &file);

    assert!(output.status.success(), "{}", combined(&output));
    assert_bytes_eq(
        &fs::read(dir.path().join("game.trimmed.untrimmed.gba")).unwrap(),
        &expected,
        "restored bytes",
    );
}

#[test]
fn untrim_honours_footer_when_used_size_exceeds_kept_data() {
    let dir = tempfile::tempdir().unwrap();
    // The header claims 1.25 MiB, but only the first 1 MiB is kept.
    let kept = nds(1280 * KIB, 4)[..MIB].to_vec();
    let expected = padded(kept.clone(), 2 * MIB, 0xFF);
    let mut file = kept;
    file.extend(footer(0xFF, MIB));

    let output = untrim_bytes(dir.path(), "game.trimmed.nds", &file);

    assert!(output.status.success(), "{}", combined(&output));
    assert_bytes_eq(
        &fs::read(dir.path().join("game.trimmed.untrimmed.nds")).unwrap(),
        &expected,
        "restored bytes",
    );
}

#[test]
fn untrim_without_footer_rejects_nds_shorter_than_its_used_size() {
    let dir = tempfile::tempdir().unwrap();
    let short = nds(1280 * KIB, 4)[..MIB].to_vec();

    let output = untrim_bytes(dir.path(), "game.nds", &short);

    assert_failed_run(&output);
    assert_eq!(listing(dir.path()), vec![dir.path().join("game.nds")]);
}

#[test]
fn trim_recursive_trims_gba_nds_and_dsi_in_subfolders() {
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("in");
    let out = root.path().join("out");
    write_batch_tree(&input);

    let output = bin()
        .args(["trim", "-R"])
        .arg(&input)
        .arg("--output-dir")
        .arg(&out)
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", combined(&output));
    let mut names: Vec<String> = files_under(&out)
        .iter()
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "card.trimmed.nds",
            "game.trimmed.gba",
            "handheld.trimmed.dsi"
        ]
    );
}

#[test]
fn trim_recursive_dry_run_writes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("in");
    let out = root.path().join("out");
    write_batch_tree(&input);
    let before = listing(&input);

    let output = bin()
        .args(["--dry-run", "trim", "-R"])
        .arg(&input)
        .arg("--output-dir")
        .arg(&out)
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", combined(&output));
    assert!(!out.exists());
    assert_eq!(listing(&input), before);
    assert!(
        combined(&output).contains("Dry run:"),
        "{}",
        combined(&output)
    );
}

#[test]
fn trim_zip_input_writes_trimmed_rom_named_after_its_member() {
    let dir = tempfile::tempdir().unwrap();
    let zip = dir.path().join("pack.zip");
    write_zip(&zip, &[("game.gba", &padded(gba(256 * KIB), MIB, 0xFF))]);
    let out = dir.path().join("out");

    let output = bin()
        .arg("trim")
        .arg(&zip)
        .arg("--output-dir")
        .arg(&out)
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", combined(&output));
    let mut expected = gba(256 * KIB);
    expected.extend(footer(0xFF, MIB - 256 * KIB));
    assert_bytes_eq(
        &fs::read(out.join("game.trimmed.gba")).unwrap(),
        &expected,
        "trimmed member",
    );
}

#[test]
fn untrim_zip_input_restores_the_original_rom() {
    let dir = tempfile::tempdir().unwrap();
    let original = padded(gba(256 * KIB), MIB, 0xFF);
    let mut trimmed = gba(256 * KIB);
    trimmed.extend(footer(0xFF, MIB - 256 * KIB));
    let zip = dir.path().join("pack.zip");
    write_zip(&zip, &[("game.trimmed.gba", &trimmed)]);
    let out = dir.path().join("out");

    let output = bin()
        .arg("untrim")
        .arg(&zip)
        .arg("--output-dir")
        .arg(&out)
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", combined(&output));
    assert_bytes_eq(
        &fs::read(only_output(&out, ".gba")).unwrap(),
        &original,
        "restored rom",
    );
}

#[test]
fn untrim_recursive_restores_every_trimmed_rom_byte_for_byte() {
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("in");
    let trimmed = root.path().join("trimmed");
    let restored = root.path().join("restored");
    write_batch_tree(&input);
    let originals = [
        ("game.gba", fs::read(input.join("game.gba")).unwrap()),
        (
            "card.nds",
            fs::read(input.join("sub").join("card.nds")).unwrap(),
        ),
        (
            "handheld.dsi",
            fs::read(input.join("sub").join("handheld.dsi")).unwrap(),
        ),
    ];

    let trim = bin()
        .args(["trim", "-R"])
        .arg(&input)
        .arg("--output-dir")
        .arg(&trimmed)
        .output()
        .unwrap();
    assert!(trim.status.success(), "{}", combined(&trim));

    let untrim = bin()
        .args(["untrim", "-R"])
        .arg(&trimmed)
        .arg("--output-dir")
        .arg(&restored)
        .output()
        .unwrap();
    assert!(untrim.status.success(), "{}", combined(&untrim));

    for (name, original) in &originals {
        let restored_name = tagged(&tagged(name, "trimmed"), "untrimmed");
        assert_bytes_eq(
            &fs::read(only_output(&restored, &restored_name)).unwrap(),
            original,
            name,
        );
    }
}

#[test]
fn trim_recursive_report_marks_padded_rom_ok_and_bare_rom_skipped() {
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("in");
    let out = root.path().join("out");
    let report = root.path().join("run.json");
    fs::create_dir(&input).unwrap();
    fs::write(input.join("padded.gba"), padded(gba(256 * KIB), MIB, 0xFF)).unwrap();
    fs::write(input.join("bare.gba"), gba(MIB)).unwrap();

    let output = bin()
        .args(["trim", "-R"])
        .arg(&input)
        .arg("--output-dir")
        .arg(&out)
        .arg("--report")
        .arg(&report)
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", combined(&output));
    let json: serde_json::Value = serde_json::from_slice(&fs::read(&report).unwrap()).unwrap();
    assert_eq!(json["totals"]["ok"], 1, "{json}");
    assert_eq!(json["totals"]["skipped"], 1, "{json}");
    let files = json["files"].as_array().unwrap();
    let row = |name: &str| {
        files
            .iter()
            .find(|f| f["input_path"].as_str().unwrap().ends_with(name))
            .unwrap_or_else(|| panic!("no report row for {name}: {json}"))
    };
    assert_eq!(row("padded.gba")["status"], "ok");
    assert_eq!(row("bare.gba")["status"], "skipped");
    assert_eq!(row("bare.gba")["error"], "ROM has no padding to trim");
}

#[test]
fn organize_trim_add_padding_restores_nds_to_its_chip_size() {
    let data = nds(1536 * KIB, 5);
    let expected = padded(data.clone(), 4 * MIB, 0xFF);

    let member = organized_member("game.nds", &data, &["--trim-add-padding"]);

    assert_bytes_eq(&member, &expected, "archived member");
}

#[test]
fn organize_trim_add_padding_restores_gba_footer_original() {
    let data = gba(3 * MIB);
    let expected = padded(data.clone(), 8 * MIB, 0xFF);
    let mut file = data;
    file.extend(footer(0xFF, 5 * MIB));

    let member = organized_member("game.gba", &file, &["--trim-add-padding"]);

    assert_bytes_eq(&member, &expected, "archived member");
}

#[test]
fn organize_trim_add_padding_restores_gba_footer_with_00_fill() {
    let data = gba(3 * MIB);
    let expected = padded(data.clone(), 8 * MIB, 0x00);
    let mut file = data;
    file.extend(footer(0x00, 5 * MIB));

    let member = organized_member("game.gba", &file, &["--trim-add-padding"]);

    assert_bytes_eq(&member, &expected, "archived member");
}

#[test]
fn organize_without_trim_add_padding_copies_footer_file_as_is() {
    let mut file = gba(3 * MIB);
    file.extend(footer(0xFF, 5 * MIB));

    let member = organized_member("game.gba", &file, &[]);

    assert_bytes_eq(&member, &file, "archived member");
}

#[test]
fn fixture_crc32_matches_the_standard_check_value() {
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
}
