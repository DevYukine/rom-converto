use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use sha2::{Digest, Sha256};

const ROM_LEN: usize = 0x30000;
const MIB: usize = 0x100000;
// Config block, zero pad, then the ROM, config and .CAA sections.
const CODE_FOOTER_LEN: usize = 0x360;
const CLOCK_TAGS: &[u8] = b"FLASH1M_V103\0SIIRTC_V001";

const TMD_TITLE_ID: usize = 0x18C;
const TMD_SAVE_DATA_SIZE: usize = 0x19A;
const TMD_CONTENT_HASH: usize = 0xB14;

const NCCH_TITLE_ID: usize = 0x108;
const NCCH_EXHEADER_HASH: usize = 0x160;
const NCCH_EXEFS_HASH: usize = 0x1C0;
const EXHEADER_SAVE_SIZE: usize = 0x200 + 0x1C0;

const SMDH_OFFSET: usize = 0x400;
const SMDH_SHORT_TITLE: usize = 0x8;
const SMDH_ICON_TEXEL: usize = 0x24C0;

fn bin() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rom-converto"));
    cmd.env("ROM_CONVERTO_NO_UPDATE_CHECK", "1");
    cmd
}

fn convert(input: &Path, extra: &[&str]) -> Output {
    bin()
        .args(["ctr", "gba-to-cia"])
        .arg(input)
        .args(extra)
        .output()
        .unwrap()
}

fn ctr(args: &[&str]) -> Output {
    bin().arg("ctr").args(args).output().unwrap()
}

fn combined(output: &Output) -> String {
    let mut s = String::from_utf8_lossy(&output.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&output.stderr));
    s
}

fn assert_success(output: &Output) {
    assert!(output.status.success(), "{}", combined(output));
}

// An unknown subcommand also exits non-zero, so a refusal has to rule it out.
fn assert_refused(output: &Output) {
    let text = combined(output);
    assert!(!output.status.success(), "{text}");
    assert!(!text.contains("unrecognized subcommand"), "{text}");
}

fn files(dir: &Path) -> BTreeSet<PathBuf> {
    let mut found = BTreeSet::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                found.insert(path);
            }
        }
    }
    found
}

fn write_file(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, bytes).unwrap();
    path
}

fn utf8(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn assert_refused_writes_nothing(dir: &Path, input: &Path, extra: &[&str]) {
    let before = files(dir);
    assert_refused(&convert(input, extra));
    assert_eq!(files(dir), before);
}

fn pattern(i: usize) -> u8 {
    0x80 + ((i * 31 + (i >> 9)) % 127) as u8
}

// Pattern bytes stay in 0x80..=0xFE so no ASCII tag appears by accident, and
// the last byte is never 0x00 or 0xFF, so trailing-run trimming keeps the body.
fn rom(code: &[u8; 4], tag: &[u8], len: usize) -> Vec<u8> {
    let mut data: Vec<u8> = (0..len).map(pattern).collect();
    data[0xA0..0xAC].copy_from_slice(b"SYNTH GBA   ");
    data[0xAC..0xB0].copy_from_slice(code);
    data[0xB0..0xB2].copy_from_slice(b"01");
    data[0xB2] = 0x96;
    data[0xB3..0xBD].fill(0);
    let sum = data[0xA0..0xBD]
        .iter()
        .fold(0u8, |acc, &b| acc.wrapping_add(b));
    data[0xBD] = 0u8.wrapping_sub(sum).wrapping_sub(0x19);
    data[0x200..0x200 + tag.len()].copy_from_slice(tag);
    data
}

fn game_rom(tag: &[u8]) -> Vec<u8> {
    rom(b"TSTA", tag, ROM_LEN)
}

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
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

fn png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut raw = Vec::new();
    for _ in 0..height {
        raw.push(0);
        for _ in 0..width {
            raw.extend_from_slice(&rgba);
        }
    }
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&raw).unwrap();
    let idat = encoder.finish().unwrap();

    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);

    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    png_chunk(&mut out, b"IHDR", &ihdr);
    png_chunk(&mut out, b"IDAT", &idat);
    png_chunk(&mut out, b"IEND", &[]);
    out
}

fn write_zip(path: &Path, name: &str, data: &[u8]) {
    let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
    let opts: zip::write::SimpleFileOptions =
        zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file(name, opts).unwrap();
    zip.write_all(data).unwrap();
    zip.finish().unwrap();
}

fn sha256(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}

fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
}

fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn le64(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

fn be64(bytes: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(bytes[at..at + 8].try_into().unwrap())
}

fn words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .chunks_exact(4)
        .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
        .collect()
}

fn align64(n: usize) -> usize {
    n.next_multiple_of(0x40)
}

struct Cia {
    tmd: Vec<u8>,
    content: Vec<u8>,
    meta: Vec<u8>,
}

impl Cia {
    fn title_id(&self) -> u64 {
        be64(&self.tmd, TMD_TITLE_ID)
    }

    fn save_data_size(&self) -> u32 {
        le32(&self.tmd, TMD_SAVE_DATA_SIZE)
    }

    fn content_hash(&self) -> &[u8] {
        &self.tmd[TMD_CONTENT_HASH..TMD_CONTENT_HASH + 0x20]
    }

    fn smdh(&self) -> &[u8] {
        &self.meta[SMDH_OFFSET..]
    }
}

fn read_cia(path: &Path) -> Cia {
    let bytes = fs::read(path).unwrap();
    assert_eq!(le32(&bytes, 0), 0x2020);
    let cert_len = le32(&bytes, 0x8) as usize;
    let ticket_len = le32(&bytes, 0xC) as usize;
    let tmd_len = le32(&bytes, 0x10) as usize;
    let meta_len = le32(&bytes, 0x14) as usize;
    let content_len = le64(&bytes, 0x18) as usize;

    let ticket_at = align64(align64(0x2020) + cert_len);
    let tmd_at = align64(ticket_at + ticket_len);
    let content_at = align64(tmd_at + tmd_len);
    let meta_at = align64(content_at + content_len);
    Cia {
        tmd: bytes[tmd_at..tmd_at + tmd_len].to_vec(),
        content: bytes[content_at..content_at + content_len].to_vec(),
        meta: bytes[meta_at..meta_at + meta_len].to_vec(),
    }
}

fn convert_rom(dir: &Path, name: &str, bytes: &[u8], extra: &[&str]) -> Cia {
    let input = write_file(dir, name, bytes);
    assert_success(&convert(&input, extra));
    read_cia(&input.with_extension("cia"))
}

fn game(dir: &Path, tag: &[u8], extra: &[&str]) -> Cia {
    convert_rom(dir, "game.gba", &game_rom(tag), extra)
}

fn exefs_root(ncch: &[u8]) -> &[u8] {
    let at = 0x200 * le32(ncch, 0x1A0) as usize;
    &ncch[at..]
}

struct ExeFsEntry<'a> {
    name: String,
    index: usize,
    data: &'a [u8],
}

fn exefs_entries(ncch: &[u8]) -> Vec<ExeFsEntry<'_>> {
    let exefs = exefs_root(ncch);
    (0..10)
        .filter_map(|index| {
            let entry = &exefs[index * 16..index * 16 + 16];
            let name = String::from_utf8_lossy(&entry[..8])
                .trim_end_matches('\0')
                .to_string();
            if name.is_empty() {
                return None;
            }
            let start = 0x200 + le32(entry, 8) as usize;
            let len = le32(entry, 12) as usize;
            Some(ExeFsEntry {
                name,
                index,
                data: &exefs[start..start + len],
            })
        })
        .collect()
}

fn exefs_file<'a>(ncch: &'a [u8], name: &str) -> &'a [u8] {
    exefs_entries(ncch)
        .into_iter()
        .find(|entry| entry.name == name)
        .map(|entry| entry.data)
        .expect("ExeFS file present")
}

fn save_value(cia: &Cia) -> u32 {
    let code = exefs_file(&cia.content, ".code");
    le32(code, code.len() - CODE_FOOTER_LEN + 8)
}

fn smdh_short_title(smdh: &[u8]) -> String {
    let units: Vec<u16> = smdh[SMDH_SHORT_TITLE..SMDH_SHORT_TITLE + 0x80]
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|&unit| unit != 0)
        .collect();
    String::from_utf16(&units).unwrap()
}

#[test]
fn converts_a_rom_into_a_cia_next_to_the_input() {
    let dir = tempfile::tempdir().unwrap();
    let rom_bytes = game_rom(b"SRAM_V113");
    let cia = convert_rom(dir.path(), "game.gba", &rom_bytes, &[]);

    assert_eq!(cia.meta.len(), 0x3AC0);
    assert_eq!(cia.smdh().len(), 0x36C0);
    assert_eq!(&cia.smdh()[..4], b"SMDH");

    let ncch = &cia.content;
    assert_eq!(&ncch[0x100..0x104], b"NCCH");
    assert_eq!(le64(ncch, NCCH_TITLE_ID), cia.title_id());
    assert_eq!(
        sha256(&ncch[0x200..0x600]),
        &ncch[NCCH_EXHEADER_HASH..NCCH_EXHEADER_HASH + 0x20]
    );

    let exefs = exefs_root(ncch);
    assert_eq!(
        sha256(&exefs[..0x200]),
        &ncch[NCCH_EXEFS_HASH..NCCH_EXEFS_HASH + 0x20]
    );

    let entries = exefs_entries(ncch);
    let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, [".code", "banner", "icon", "logo"]);
    for entry in &entries {
        let stored = &exefs[0x1E0 - 0x20 * entry.index..][..0x20];
        assert_eq!(sha256(entry.data), stored, "{}", entry.name);
    }
    assert_eq!(sha256(ncch), cia.content_hash());

    let code = exefs_file(ncch, ".code");
    let n = code.len() - CODE_FOOTER_LEN;
    // The smallest cartridge, 1 MiB, repeats in the console's address space.
    assert_eq!(n, 4 * MIB);
    for copy in code[..n].chunks(MIB) {
        assert_eq!(&copy[..ROM_LEN], &rom_bytes[..]);
        assert!(copy[ROM_LEN..].iter().all(|&b| b == 0xFF));
    }

    let config = &code[n..n + 0x324];
    assert_eq!(le32(config, 0), 0);
    assert_eq!(le32(config, 4), n as u32);
    assert_eq!(le32(config, 8), 0xE);
    assert_eq!(le16(config, 0xC), 0xFFFF);
    assert_eq!(le16(config, 0xE), 0);
    let timings = words(&config[0x10..0x20]);
    assert_eq!(timings, [0x27C886, 0x8CE35, 0x184, 0x31170]);
    assert_eq!(le32(config, 0x20), 0xFF);
    for i in 0..256 {
        assert_eq!(&config[0x24 + 3 * i..0x27 + 3 * i], &[i as u8; 3]);
    }
    assert!(code[n + 0x324..n + 0x330].iter().all(|&b| b == 0));

    let rom_section = words(&code[n + 0x330..n + 0x340]);
    assert_eq!(rom_section, [0, 0, n as u32, 0]);
    let config_section = words(&code[n + 0x340..n + 0x350]);
    assert_eq!(config_section, [1, n as u32, 0x324, 0]);
    assert_eq!(&code[n + 0x350..n + 0x354], b".CAA");
    let caa_section = words(&code[n + 0x354..n + 0x360]);
    assert_eq!(caa_section, [1, (n + 0x330) as u32, 0x20]);
}

#[test]
fn verify_and_info_accept_the_output() {
    let dir = tempfile::tempdir().unwrap();
    let input = write_file(dir.path(), "game.gba", &game_rom(b""));
    assert_success(&convert(&input, &[]));

    let cia = dir.path().join("game.cia");
    let title_id = format!("{:016X}", read_cia(&cia).title_id());

    let verify = ctr(&["verify", "--full", utf8(&cia)]);
    assert_success(&verify);
    let text = combined(&verify);
    assert!(text.contains(&title_id), "{text}");
    assert!(text.contains("Content 0: hash OK"), "{text}");

    let info = ctr(&["info", utf8(&cia)]);
    assert_success(&info);
    let text = combined(&info);
    assert!(text.contains(&title_id), "{text}");
    assert!(text.contains("CTR-N-TSTA"), "{text}");
    assert!(text.contains("game"), "{text}");
}

#[test]
fn save_type_follows_the_sdk_tag() {
    const CASES: [(&[u8], u32, u32); 8] = [
        (b"FLASH1M_V103", 0xB, 0x40400),
        (b"FLASH512_V131", 9, 0x30000),
        (b"FLASH_V126", 9, 0x30000),
        (b"SRAM_V113", 0xE, 0x30000),
        (b"SRAM_F_V102", 0xE, 0x30000),
        (b"EEPROM_V124", 2, 0x30000),
        (b"EEPROM_V122", 0, 0x30000),
        (b"", 0xF, 0x30000),
    ];
    for (tag, save, size) in CASES {
        let dir = tempfile::tempdir().unwrap();
        let cia = game(dir.path(), tag, &[]);
        assert_eq!(save_value(&cia), save, "tag {tag:?}");
        assert_eq!(le64(&cia.content, EXHEADER_SAVE_SIZE), u64::from(size));
        assert_eq!(cia.save_data_size(), size);
    }
}

#[test]
fn rtc_is_on_for_a_flash_rom_with_the_clock_tag() {
    let dir = tempfile::tempdir().unwrap();
    let cia = game(dir.path(), CLOCK_TAGS, &[]);
    assert_eq!(save_value(&cia), 0xA);
}

#[test]
fn rtc_false_turns_the_clock_off() {
    let dir = tempfile::tempdir().unwrap();
    let cia = game(dir.path(), CLOCK_TAGS, &["--rtc=false"]);
    assert_eq!(save_value(&cia), 0xB);
}

#[test]
fn rtc_flag_turns_the_clock_on_without_the_tag() {
    let dir = tempfile::tempdir().unwrap();
    let cia = game(dir.path(), b"FLASH512_V131", &["--rtc"]);
    assert_eq!(save_value(&cia), 8);
}

#[test]
fn rtc_flag_on_an_sram_rom_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let input = write_file(dir.path(), "game.gba", &game_rom(b"SRAM_V113"));
    let before = files(dir.path());

    let output = convert(&input, &["--rtc"]);

    assert_refused(&output);
    assert_eq!(files(dir.path()), before);
    let text = combined(&output).to_ascii_lowercase();
    assert!(text.contains("rtc") || text.contains("clock"), "{text}");
}

#[test]
fn save_type_flag_overrides_the_flash_tag() {
    let dir = tempfile::tempdir().unwrap();
    let cia = game(dir.path(), b"FLASH1M_V103", &["--save-type", "sram"]);
    assert_eq!(save_value(&cia), 0xE);
    assert_eq!(le64(&cia.content, EXHEADER_SAVE_SIZE), 0x30000);
    assert_eq!(cia.save_data_size(), 0x30000);
}

#[test]
fn title_id_ignores_file_name_title_and_save_type() {
    let dir = tempfile::tempdir().unwrap();
    let first = game(dir.path(), b"SRAM_V113", &[]);
    let second = convert_rom(
        dir.path(),
        "other.gba",
        &game_rom(b"SRAM_V113"),
        &["--title", "Other", "--save-type", "flash-1m"],
    );
    assert_eq!(first.title_id(), second.title_id());
}

#[test]
fn title_id_ignores_trailing_ff_padding() {
    let dir = tempfile::tempdir().unwrap();
    let mut padded = game_rom(b"SRAM_V113");
    padded.resize(MIB, 0xFF);
    let first = game(dir.path(), b"SRAM_V113", &[]);
    let second = convert_rom(dir.path(), "padded.gba", &padded, &[]);
    assert_eq!(first.title_id(), second.title_id());
}

#[test]
fn title_id_changes_with_a_body_byte() {
    let dir = tempfile::tempdir().unwrap();
    let mut changed = game_rom(b"SRAM_V113");
    changed[0x1000] ^= 0x01;
    let first = game(dir.path(), b"SRAM_V113", &[]);
    let second = convert_rom(dir.path(), "changed.gba", &changed, &[]);
    assert_ne!(first.title_id(), second.title_id());
}

#[test]
fn title_id_follows_the_content_hash_formula() {
    let dir = tempfile::tempdir().unwrap();
    let rom_bytes = game_rom(b"SRAM_V113");
    let cia = convert_rom(dir.path(), "game.gba", &rom_bytes, &[]);

    let id = cia.title_id();
    assert_eq!(id >> 32, 0x0004_0000);
    assert_eq!(id & 0xFF, 0);
    let unique = (id >> 8) & 0xFF_FFFF;
    assert!((0x10000..=0xEFFFF).contains(&unique), "{id:016X}");

    let content_end = rom_bytes
        .iter()
        .rposition(|&b| b != 0x00 && b != 0xFF)
        .map_or(0, |i| i + 1);
    let digest = sha256(&rom_bytes[..content_end]);
    let word = u32::from_be_bytes(digest[..4].try_into().unwrap());
    let expected_unique = 0x10000 + u64::from(word % 0xE0000);
    assert_eq!(id, 0x0004_0000_0000_0000 | (expected_unique << 8));
}

#[test]
fn title_id_flag_sets_the_title_id() {
    let dir = tempfile::tempdir().unwrap();
    let cia = game(dir.path(), b"", &["--title-id", "0004000000123400"]);
    assert_eq!(cia.title_id(), 0x0004_0000_0012_3400);
    assert_eq!(le64(&cia.content, NCCH_TITLE_ID), 0x0004_0000_0012_3400);
}

#[test]
fn title_id_flag_refuses_malformed_ids() {
    const BAD_IDS: [&str; 4] = [
        "0004000000123",
        "000400000012340g",
        "0004000E00123400",
        "0004000000123401",
    ];
    let dir = tempfile::tempdir().unwrap();
    let input = write_file(dir.path(), "game.gba", &game_rom(b""));
    for bad in BAD_IDS {
        assert_refused_writes_nothing(dir.path(), &input, &["--title-id", bad]);
    }
}

#[test]
fn title_flag_sets_the_smdh_short_title() {
    let dir = tempfile::tempdir().unwrap();
    let cia = game(dir.path(), b"", &["--title", "Test Title"]);
    assert_eq!(smdh_short_title(cia.smdh()), "Test Title");
}

#[test]
fn short_title_defaults_to_the_file_stem() {
    let dir = tempfile::tempdir().unwrap();
    let cia = convert_rom(dir.path(), "stem-title.gba", &game_rom(b""), &[]);
    assert_eq!(smdh_short_title(cia.smdh()), "stem-title");
}

#[test]
fn icon_flag_sets_the_smdh_icon() {
    let dir = tempfile::tempdir().unwrap();
    let red = png(48, 48, [255, 0, 0, 255]);
    let icon = write_file(dir.path(), "icon.png", &red);
    let cia = game(dir.path(), b"", &["--icon", utf8(&icon)]);
    assert_eq!(le16(cia.smdh(), SMDH_ICON_TEXEL), 0xF800);
}

#[test]
fn banner_flag_changes_the_banner_file() {
    let dir = tempfile::tempdir().unwrap();
    let default = game(dir.path(), b"", &[]);

    let blue = png(256, 128, [0, 0, 255, 255]);
    let banner = write_file(dir.path(), "banner.png", &blue);
    let custom_dir = dir.path().join("custom");
    let input = dir.path().join("game.gba");
    let output = convert(
        &input,
        &["--banner", utf8(&banner), "--output-dir", utf8(&custom_dir)],
    );
    assert_success(&output);
    let custom = read_cia(&custom_dir.join("game.cia"));

    let default_banner = exefs_file(&default.content, "banner");
    let custom_banner = exefs_file(&custom.content, "banner");
    assert!(default_banner.starts_with(b"CBMD"));
    assert!(custom_banner.starts_with(b"CBMD"));
    assert_ne!(default_banner, custom_banner);
}

#[test]
fn text_file_as_icon_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let input = write_file(dir.path(), "game.gba", &game_rom(b""));
    let icon = write_file(dir.path(), "icon.txt", b"not an image");
    assert_refused_writes_nothing(dir.path(), &input, &["--icon", utf8(&icon)]);
}

#[test]
fn file_shorter_than_the_header_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut short = game_rom(b"");
    short.truncate(0xBF);
    let input = write_file(dir.path(), "game.gba", &short);
    assert_refused_writes_nothing(dir.path(), &input, &[]);
}

#[test]
fn file_without_the_fixed_byte_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut bytes = game_rom(b"");
    bytes[0xB2] = 0;
    let input = write_file(dir.path(), "game.gba", &bytes);
    assert_refused_writes_nothing(dir.path(), &input, &[]);
}

#[test]
fn file_over_32_mib_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let input = write_file(dir.path(), "game.gba", &game_rom(b""));
    fs::OpenOptions::new()
        .write(true)
        .open(&input)
        .unwrap()
        .set_len((32 * MIB + 0x100) as u64)
        .unwrap();
    assert_refused_writes_nothing(dir.path(), &input, &[]);
}

#[test]
fn recursive_converts_each_rom_beside_itself() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("a")).unwrap();
    fs::create_dir_all(root.join("b")).unwrap();
    write_file(&root.join("a"), "alpha.gba", &rom(b"TSTA", b"", ROM_LEN));
    write_file(&root.join("b"), "beta.gba", &rom(b"TSTB", b"", ROM_LEN));

    assert_success(&convert(root, &["-R"]));

    let first = read_cia(&root.join("a").join("alpha.cia"));
    let second = read_cia(&root.join("b").join("beta.cia"));
    assert_ne!(first.title_id(), second.title_id());
    let cia_count = files(root)
        .iter()
        .filter(|path| path.extension() == Some(OsStr::new("cia")))
        .count();
    assert_eq!(cia_count, 2);
}

#[test]
fn recursive_refuses_title() {
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "game.gba", &game_rom(b""));
    assert_refused_writes_nothing(dir.path(), dir.path(), &["-R", "--title", "Name"]);
}

#[test]
fn recursive_refuses_title_id() {
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "game.gba", &game_rom(b""));
    let extra = ["-R", "--title-id", "0004000000123400"];
    assert_refused_writes_nothing(dir.path(), dir.path(), &extra);
}

#[test]
fn dry_run_writes_nothing_and_names_the_output() {
    let dir = tempfile::tempdir().unwrap();
    let input = write_file(dir.path(), "game.gba", &game_rom(b""));
    let before = files(dir.path());

    let output = bin()
        .args(["--dry-run", "ctr", "gba-to-cia"])
        .arg(&input)
        .output()
        .unwrap();

    assert_success(&output);
    assert_eq!(files(dir.path()), before);
    let text = combined(&output);
    assert!(text.contains("game.cia"), "{text}");
}

#[test]
fn on_conflict_skip_keeps_an_existing_cia() {
    let dir = tempfile::tempdir().unwrap();
    let input = write_file(dir.path(), "game.gba", &game_rom(b""));
    let existing = write_file(dir.path(), "game.cia", b"original");

    assert_success(&convert(&input, &["--on-conflict", "skip"]));
    assert_eq!(fs::read(&existing).unwrap(), b"original");
}

#[test]
fn gba_inside_a_zip_converts_next_to_the_archive() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("pack.zip");
    write_zip(&archive, "member-game.gba", &game_rom(b""));

    assert_success(&convert(&archive, &[]));

    let cia = read_cia(&dir.path().join("member-game.cia"));
    assert_eq!(smdh_short_title(cia.smdh()), "member-game");
}
