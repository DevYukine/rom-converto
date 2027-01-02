use rom_converto_lib::util::aes::aes128_cbc_encrypt_nopad;
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SECTOR: usize = 2048;
const TOTAL_SECTORS: usize = 48;
const ROOT_LBA: u32 = 17;
const SFB_LBA: u32 = 18;
const GAME_LBA: u32 = 19;
const SFO_LBA: u32 = 20;
const LICDIR_LBA: u32 = 21;
const USRDIR_LBA: u32 = 22;
const LIC_LBA: u32 = 23;
const EBOOT_LBA: u32 = 24;
const DATA_LBA: u32 = 25;
const DATA_SECTORS: usize = 20;
const ENC_FIRST: u32 = LIC_LBA;
const ENC_LAST: u32 = DATA_LBA + DATA_SECTORS as u32 - 1;

const KEY: [u8; 16] = [
    0x3A, 0x91, 0x07, 0xC4, 0x5E, 0x28, 0xB6, 0xD1, 0x7F, 0x02, 0xE9, 0x4C, 0x60, 0xAD, 0x15, 0x8B,
];
const WRONG_KEY: [u8; 16] = [
    0xC2, 0x11, 0x5A, 0x73, 0x08, 0xFE, 0x44, 0x9D, 0x21, 0xB0, 0x6E, 0x37, 0xA8, 0x1C, 0xD5, 0x92,
];
const WATERMARK_START: usize = 0xF70;
const WATERMARK_END: usize = 0x1070;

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

fn both_endian_u32(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
    buf[off + 4..off + 8].copy_from_slice(&v.to_be_bytes());
}

fn dir_record(out: &mut Vec<u8>, name: &[u8], lba: u32, size: u32, is_dir: bool) {
    let rec_len = (33 + name.len() + 1) & !1;
    let mut rec = vec![0u8; rec_len];
    rec[0] = rec_len as u8;
    both_endian_u32(&mut rec, 2, lba);
    both_endian_u32(&mut rec, 10, size);
    rec[25] = if is_dir { 0x02 } else { 0 };
    rec[32] = name.len() as u8;
    rec[33..33 + name.len()].copy_from_slice(name);
    out.extend_from_slice(&rec);
}

/// Directory extent with dot entries (self, parent) followed by `children`.
fn directory(self_lba: u32, parent_lba: u32, children: &[(&[u8], u32, u32, bool)]) -> Vec<u8> {
    let mut out = Vec::new();
    dir_record(&mut out, &[0], self_lba, SECTOR as u32, true);
    dir_record(&mut out, &[1], parent_lba, SECTOR as u32, true);
    for (name, lba, size, is_dir) in children {
        dir_record(&mut out, name, *lba, *size, *is_dir);
    }
    out
}

fn put(iso: &mut [u8], lba: u32, data: &[u8]) {
    let at = lba as usize * SECTOR;
    iso[at..at + data.len()].copy_from_slice(data);
}

fn build_sfb() -> Vec<u8> {
    let value = b"TEST00001\0";
    let mut sfb = vec![0u8; 0x40 + value.len()];
    sfb[0..4].copy_from_slice(b".SFB");
    sfb[4..8].copy_from_slice(&1u32.to_be_bytes());
    sfb[0x20..0x20 + 8].copy_from_slice(b"TITLE_ID");
    sfb[0x30..0x34].copy_from_slice(&0x40u32.to_be_bytes());
    sfb[0x34..0x38].copy_from_slice(&(value.len() as u32).to_be_bytes());
    sfb[0x40..].copy_from_slice(value);
    sfb
}

/// Hand-built `\0PSF` blob with the given UTF-8 entries, keys in sorted order.
fn build_sfo(entries: &[(&str, &str)]) -> Vec<u8> {
    let header_len = 20;
    let index_len = 16;
    let key_table_start = header_len + entries.len() * index_len;
    let key_bytes: usize = entries.iter().map(|(k, _)| k.len() + 1).sum();
    let data_table_start = (key_table_start + key_bytes).next_multiple_of(4);

    let mut out = vec![0u8; data_table_start];
    out[0..4].copy_from_slice(b"\0PSF");
    out[4..8].copy_from_slice(&0x0101u32.to_le_bytes());
    out[8..12].copy_from_slice(&(key_table_start as u32).to_le_bytes());
    out[12..16].copy_from_slice(&(data_table_start as u32).to_le_bytes());
    out[16..20].copy_from_slice(&(entries.len() as u32).to_le_bytes());

    let (mut key_off, mut data_off) = (0usize, 0usize);
    for (i, (key, value)) in entries.iter().enumerate() {
        let len = value.len() + 1;
        let idx = header_len + i * index_len;
        out[idx..idx + 2].copy_from_slice(&(key_off as u16).to_le_bytes());
        out[idx + 2..idx + 4].copy_from_slice(&0x0204u16.to_le_bytes());
        out[idx + 4..idx + 8].copy_from_slice(&(len as u32).to_le_bytes());
        out[idx + 8..idx + 12].copy_from_slice(&(len as u32).to_le_bytes());
        out[idx + 12..idx + 16].copy_from_slice(&(data_off as u32).to_le_bytes());

        let at = key_table_start + key_off;
        out[at..at + key.len()].copy_from_slice(key.as_bytes());
        key_off += key.len() + 1;
        data_off += len;
        out.extend_from_slice(value.as_bytes());
        out.push(0);
    }
    out
}

fn lcg_bytes(len: usize) -> Vec<u8> {
    let mut state: u64 = 0x2545_F491_4F6C_DD1D;
    (0..len)
        .map(|_| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as u8
        })
        .collect()
}

/// A decrypted PS3 disc image of `TOTAL_SECTORS` sectors with the region
/// table: plain 0..=USRDIR_LBA, encrypted LIC.DAT..=data file, plain tail.
fn build_plain_iso() -> Vec<u8> {
    let mut iso = vec![0u8; TOTAL_SECTORS * SECTOR];

    let mut region_table = vec![0u8; 0x0C + 3 * 4];
    region_table[0..4].copy_from_slice(&2u32.to_be_bytes());
    for (i, v) in [USRDIR_LBA, ENC_LAST + 1, TOTAL_SECTORS as u32 - 1]
        .iter()
        .enumerate()
    {
        region_table[0x0C + i * 4..0x0C + i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    iso[..region_table.len()].copy_from_slice(&region_table);

    let pvd = &mut iso[16 * SECTOR..17 * SECTOR];
    pvd[0] = 1;
    pvd[1..6].copy_from_slice(b"CD001");
    pvd[6] = 1;
    both_endian_u32(pvd, 80, TOTAL_SECTORS as u32);
    let root = &mut pvd[156..190];
    root[0] = 34;
    both_endian_u32(root, 2, ROOT_LBA);
    both_endian_u32(root, 10, SECTOR as u32);
    root[25] = 0x02;
    root[32] = 1;

    let sfb = build_sfb();
    let sfo = build_sfo(&[("TITLE", "Acceptance Test Game"), ("TITLE_ID", "TEST00001")]);
    let mut lic = vec![0u8; SECTOR];
    lic[..8].copy_from_slice(b"PS3LICDA");
    lic[8..].copy_from_slice(&lcg_bytes(SECTOR - 8)[..]);
    let mut eboot = vec![0u8; SECTOR];
    eboot[..4].copy_from_slice(b"SCE\0");
    eboot[4..].copy_from_slice(&lcg_bytes(SECTOR - 4)[..]);
    let data = lcg_bytes(DATA_SECTORS * SECTOR);

    let sector = SECTOR as u32;
    put(
        &mut iso,
        ROOT_LBA,
        &directory(
            ROOT_LBA,
            ROOT_LBA,
            &[
                (b"PS3_DISC.SFB;1", SFB_LBA, sfb.len() as u32, false),
                (b"PS3_GAME", GAME_LBA, sector, true),
            ],
        ),
    );
    put(
        &mut iso,
        GAME_LBA,
        &directory(
            GAME_LBA,
            ROOT_LBA,
            &[
                (b"PARAM.SFO;1", SFO_LBA, sfo.len() as u32, false),
                (b"LICDIR", LICDIR_LBA, sector, true),
                (b"USRDIR", USRDIR_LBA, sector, true),
            ],
        ),
    );
    put(
        &mut iso,
        LICDIR_LBA,
        &directory(
            LICDIR_LBA,
            GAME_LBA,
            &[(b"LIC.DAT;1", LIC_LBA, lic.len() as u32, false)],
        ),
    );
    put(
        &mut iso,
        USRDIR_LBA,
        &directory(
            USRDIR_LBA,
            GAME_LBA,
            &[
                (b"EBOOT.BIN;1", EBOOT_LBA, eboot.len() as u32, false),
                (b"DATA.BIN;1", DATA_LBA, data.len() as u32, false),
            ],
        ),
    );
    put(&mut iso, SFB_LBA, &sfb);
    put(&mut iso, SFO_LBA, &sfo);
    put(&mut iso, LIC_LBA, &lic);
    put(&mut iso, EBOOT_LBA, &eboot);
    put(&mut iso, DATA_LBA, &data);
    iso
}

/// `build_plain_iso` with the noise behind each encrypted file's magic zeroed.
/// The disc key probe accepts a key only when a decrypted sample reads as
/// plaintext, so the noise from `build_plain_iso` cannot verify one.
fn build_probe_iso() -> Vec<u8> {
    let mut iso = build_plain_iso();
    for lba in ENC_FIRST..=ENC_LAST {
        let magic_len = match lba {
            LIC_LBA => 8,
            EBOOT_LBA => 4,
            _ => 0,
        };
        let at = lba as usize * SECTOR;
        iso[at + magic_len..at + SECTOR].fill(0);
    }
    iso
}

fn encrypt_regions(plain: &[u8], key: &[u8; 16]) -> Vec<u8> {
    let mut iso = plain.to_vec();
    for lba in ENC_FIRST..=ENC_LAST {
        let mut iv = [0u8; 16];
        iv[12..].copy_from_slice(&lba.to_be_bytes());
        let at = lba as usize * SECTOR;
        aes128_cbc_encrypt_nopad(key, &iv, &mut iso[at..at + SECTOR]).unwrap();
    }
    iso
}

fn build_3k3y(encrypted: &[u8]) -> Vec<u8> {
    let mut iso = encrypted.to_vec();
    iso[WATERMARK_START..WATERMARK_START + 16].copy_from_slice(b"Encrypted 3K BLD");
    for (i, b) in iso[WATERMARK_START + 16..WATERMARK_END]
        .iter_mut()
        .enumerate()
    {
        *b = 0xA5 ^ (i as u8) | 1;
    }
    iso
}

fn hex(key: &[u8; 16]) -> String {
    key.iter().map(|b| format!("{b:02X}")).collect()
}

fn write_dkey(iso: &Path, key: &[u8; 16]) {
    fs::write(iso.with_extension("dkey"), hex(key)).unwrap();
}

fn compress(args: &[&str], iso: &Path, chd: &Path) -> Output {
    bin()
        .args(["chd", "compress"])
        .args(args)
        .arg(iso)
        .arg(chd)
        .output()
        .unwrap()
}

fn extract(chd: &Path, out: &Path) -> Vec<u8> {
    let output = bin()
        .args(["chd", "extract"])
        .arg(chd)
        .arg(out)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", combined(&output));
    fs::read(out).unwrap()
}

fn assert_refused_as_encrypted(output: &Output, chd: &Path) {
    assert!(!output.status.success(), "{}", combined(output));
    let text = combined(output);
    assert!(text.contains("--decrypt"), "{text}");
    assert!(text.contains("ps3 decrypt"), "{text}");
    assert!(!chd.exists());
}

#[test]
fn decrypted_iso_compresses_to_dvd_chd_that_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let plain = build_plain_iso();
    let iso = dir.path().join("game.iso");
    let chd = dir.path().join("game.chd");
    fs::write(&iso, &plain).unwrap();

    let output = compress(&[], &iso, &chd);
    assert!(output.status.success(), "{}", combined(&output));
    assert!(combined(&output).contains("PS3"), "{}", combined(&output));

    let h = fs::read(&chd).unwrap();
    assert_eq!(&h[0..8], b"MComprHD");
    assert_eq!(u32::from_be_bytes(h[8..12].try_into().unwrap()), 124);
    assert_eq!(u32::from_be_bytes(h[12..16].try_into().unwrap()), 5);
    for tag in h[16..32].chunks(4) {
        let allowed: [&[u8]; 6] = [&[0, 0, 0, 0], b"zlib", b"lzma", b"huff", b"flac", b"zstd"];
        assert!(allowed.contains(&tag), "unexpected codec tag {tag:?}");
    }
    let logical = u64::from_be_bytes(h[32..40].try_into().unwrap());
    assert_eq!(logical, plain.len() as u64);
    let hunk = u32::from_be_bytes(h[56..60].try_into().unwrap());
    assert!(
        hunk > 0 && hunk % 2048 == 0 && hunk <= 16 * 1024 * 1024,
        "{hunk}"
    );
    assert_eq!(u32::from_be_bytes(h[60..64].try_into().unwrap()), 2048);
    assert!(h[104..124].iter().all(|&b| b == 0), "parent sha1 not zero");

    let verify = bin().args(["chd", "verify"]).arg(&chd).output().unwrap();
    assert!(verify.status.success(), "{}", combined(&verify));

    assert_eq!(extract(&chd, &dir.path().join("out.iso")), plain);
}

#[test]
fn encrypted_iso_without_decrypt_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let iso = dir.path().join("game.iso");
    let chd = dir.path().join("game.chd");
    fs::write(&iso, encrypt_regions(&build_plain_iso(), &KEY)).unwrap();

    assert_refused_as_encrypted(&compress(&[], &iso, &chd), &chd);
}

#[test]
fn clear_iso_with_3k3y_marker_without_decrypt_zeroes_the_watermark_once_a_key_checks_it() {
    let dir = tempfile::tempdir().unwrap();
    let plain = build_plain_iso();
    let mut marked = plain.clone();
    marked[WATERMARK_START..WATERMARK_START + 16].copy_from_slice(b"Encrypted 3K BLD");
    let iso = dir.path().join("game.iso");
    fs::write(&iso, &marked).unwrap();

    // Without a key the region ends cannot be checked, so the image is kept as is.
    let chd = dir.path().join("kept.chd");
    let output = compress(&[], &iso, &chd);
    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(extract(&chd, &dir.path().join("kept.iso")), marked);

    write_dkey(&iso, &KEY);
    let chd = dir.path().join("zeroed.chd");
    let output = compress(&[], &iso, &chd);
    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(extract(&chd, &dir.path().join("zeroed.iso")), plain);
}

#[test]
fn encrypted_iso_with_decrypt_and_sibling_key_extracts_to_plain() {
    let dir = tempfile::tempdir().unwrap();
    let plain = build_plain_iso();
    let iso = dir.path().join("game.iso");
    let chd = dir.path().join("game.chd");
    fs::write(&iso, encrypt_regions(&plain, &KEY)).unwrap();
    write_dkey(&iso, &KEY);

    let output = compress(&["--decrypt"], &iso, &chd);
    assert!(output.status.success(), "{}", combined(&output));

    assert_eq!(extract(&chd, &dir.path().join("out.iso")), plain);
}

#[test]
fn encrypted_3k3y_iso_with_decrypt_extracts_with_watermark_zeroed() {
    let dir = tempfile::tempdir().unwrap();
    let plain = build_plain_iso();
    let iso = dir.path().join("game.iso");
    let chd = dir.path().join("game.chd");
    fs::write(&iso, build_3k3y(&encrypt_regions(&plain, &KEY))).unwrap();
    write_dkey(&iso, &KEY);

    let output = compress(&["--decrypt"], &iso, &chd);
    assert!(output.status.success(), "{}", combined(&output));

    assert_eq!(extract(&chd, &dir.path().join("out.iso")), plain);
}

#[test]
fn wrong_key_with_decrypt_fails_and_leaves_no_chd() {
    let dir = tempfile::tempdir().unwrap();
    let iso = dir.path().join("game.iso");
    let chd = dir.path().join("game.chd");
    fs::write(&iso, encrypt_regions(&build_plain_iso(), &KEY)).unwrap();
    write_dkey(&iso, &WRONG_KEY);

    let output = compress(&["--decrypt"], &iso, &chd);
    assert!(!output.status.success(), "{}", combined(&output));
    assert!(
        combined(&output).contains("does not match"),
        "{}",
        combined(&output)
    );
    assert!(!chd.exists());
}

#[test]
fn forced_cd_mode_on_ps3_iso_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let iso = dir.path().join("game.iso");
    let chd = dir.path().join("game.chd");
    fs::write(&iso, build_plain_iso()).unwrap();

    let output = compress(&["--cd"], &iso, &chd);
    assert!(!output.status.success(), "{}", combined(&output));
    assert!(combined(&output).contains("DVD"), "{}", combined(&output));
    assert!(!chd.exists());
}

#[test]
fn info_on_ps3_chd_shows_title_and_title_id() {
    let dir = tempfile::tempdir().unwrap();
    let iso = dir.path().join("game.iso");
    let chd = dir.path().join("game.chd");
    fs::write(&iso, build_plain_iso()).unwrap();
    let output = compress(&[], &iso, &chd);
    assert!(output.status.success(), "{}", combined(&output));

    let info = bin().arg("info").arg(&chd).output().unwrap();
    assert!(info.status.success(), "{}", combined(&info));
    let text = combined(&info);
    assert!(text.contains("TEST00001"), "{text}");
    assert!(text.contains("Acceptance Test Game"), "{text}");
}

#[test]
fn info_on_ps3_chd_shows_root_files_and_that_it_is_decrypted() {
    let dir = tempfile::tempdir().unwrap();
    let iso = dir.path().join("game.iso");
    let chd = dir.path().join("game.chd");
    fs::write(&iso, build_probe_iso()).unwrap();
    let output = compress(&[], &iso, &chd);
    assert!(output.status.success(), "{}", combined(&output));
    write_dkey(&chd, &KEY);

    let info = bin().arg("info").arg(&chd).output().unwrap();
    assert!(info.status.success(), "{}", combined(&info));
    let text = combined(&info);
    assert!(text.contains("PS3_DISC.SFB"), "{text}");
    assert!(text.contains("PS3_GAME/"), "{text}");
    assert!(
        text.lines()
            .any(|l| l.trim_start().starts_with("Encryption:") && l.contains("decrypted")),
        "{text}"
    );
}

#[test]
fn ps3_info_json_matches_info_json_plus_data_key() {
    let dir = tempfile::tempdir().unwrap();
    let iso = dir.path().join("game.iso");
    // The info key probe accepts a key only when a decrypted sample stops
    // reading as ciphertext, so the encrypted regions hold zeros rather than
    // the LCG noise `build_plain_iso` writes.
    let mut plain = build_plain_iso();
    plain[LIC_LBA as usize * SECTOR..(ENC_LAST as usize + 1) * SECTOR].fill(0);
    fs::write(&iso, encrypt_regions(&plain, &KEY)).unwrap();
    write_dkey(&iso, &KEY);

    let output = bin().args(["info", "--json"]).arg(&iso).output().unwrap();
    assert!(output.status.success(), "{}", combined(&output));
    let info: Value = serde_json::from_slice(&output.stdout).unwrap();

    let output = bin()
        .args(["ps3", "info", "--json"])
        .arg(&iso)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", combined(&output));
    let mut ps3: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(
        ps3["data_key"],
        json!({"resolved": true, "error": null}),
        "{ps3}"
    );
    ps3.as_object_mut().unwrap().remove("data_key");
    assert_eq!(ps3, info, "{ps3}");

    assert_eq!(ps3["kind"], "ps3", "{ps3}");
    assert_eq!(ps3["display"]["title"], "Acceptance Test Game", "{ps3}");
    for field in [
        "region_count",
        "total_sectors",
        "encrypted_sectors",
        "size_bytes",
    ] {
        assert!(!ps3[field].is_null(), "{field} missing: {ps3}");
    }
    for old in [
        "path",
        "sizeBytes",
        "dataKey",
        "regions",
        "titleId",
        "appVer",
        "soundFormat",
        "parentalLevel",
    ] {
        assert!(ps3.get(old).is_none(), "{old} still present: {ps3}");
    }
}

#[test]
fn ps3_info_json_without_key_reports_unresolved_data_key() {
    let dir = tempfile::tempdir().unwrap();
    let iso = dir.path().join("game.iso");
    fs::write(&iso, build_plain_iso()).unwrap();

    let output = bin()
        .args(["ps3", "info", "--json"])
        .arg(&iso)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", combined(&output));
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(json["kind"], "ps3", "{json}");
    assert_eq!(json["data_key"]["resolved"], false, "{json}");
    assert!(
        json["data_key"]["error"]
            .as_str()
            .is_some_and(|e| !e.is_empty()),
        "{json}"
    );
}

#[test]
fn ps3_info_json_fails_without_json_when_metadata_read_fails() {
    let dir = tempfile::tempdir().unwrap();
    let iso = dir.path().join("game.iso");
    // A zero region count makes the sector 0 region table unparseable.
    let mut plain = build_plain_iso();
    plain[0..4].fill(0);
    fs::write(&iso, plain).unwrap();

    let output = bin()
        .args(["ps3", "info", "--json"])
        .arg(&iso)
        .output()
        .unwrap();
    assert!(!output.status.success(), "{}", combined(&output));
    assert!(output.stdout.is_empty(), "{}", combined(&output));
    assert!(
        combined(&output).contains("region count is zero"),
        "{}",
        combined(&output)
    );
}

/// Runs `organize` over `dir/lib` into `dir/out`, with a run report at
/// `dir/report.json`. Returns the process output and the report rows.
fn organize(dir: &Path, extra: &[&str]) -> (Output, Vec<Value>) {
    let report = dir.join("report.json");
    let output = bin()
        .arg("organize")
        .arg(dir.join("lib"))
        .arg("--output-dir")
        .arg(dir.join("out"))
        .arg("--report")
        .arg(&report)
        .args(extra)
        .output()
        .unwrap();
    let bytes = fs::read(&report).unwrap_or_else(|_| panic!("{}", combined(&output)));
    let json: Value = serde_json::from_slice(&bytes).unwrap();
    (output, json["files"].as_array().unwrap().clone())
}

/// The report row whose input path ends with `name`.
fn report_row<'a>(rows: &'a [Value], name: &str) -> &'a Value {
    rows.iter()
        .find(|row| {
            row["input_path"]
                .as_str()
                .is_some_and(|p| p.ends_with(name))
        })
        .unwrap_or_else(|| panic!("no report row for {name}: {rows:?}"))
}

/// Writes `bytes` as `dir/lib/Game.iso` and returns its path.
fn library_iso(dir: &Path, bytes: &[u8]) -> PathBuf {
    let lib = dir.join("lib");
    fs::create_dir_all(&lib).unwrap();
    let iso = lib.join("Game.iso");
    fs::write(&iso, bytes).unwrap();
    iso
}

/// Every file under `dir`, or none when `dir` does not exist.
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

#[test]
fn organize_encrypted_iso_with_sibling_key_becomes_a_decrypted_chd() {
    let dir = tempfile::tempdir().unwrap();
    let plain = build_probe_iso();
    let iso = library_iso(dir.path(), &encrypt_regions(&plain, &KEY));
    write_dkey(&iso, &KEY);

    let (output, rows) = organize(dir.path(), &[]);

    assert!(output.status.success(), "{}", combined(&output));
    let chd = dir.path().join("out/PS3/Game.chd");
    assert_eq!(files_under(&dir.path().join("out")), vec![chd.clone()]);
    let row = report_row(&rows, "Game.iso");
    assert_eq!(row["operation"], "decrypt", "{row}");
    assert_eq!(row["status"], "ok", "{row}");
    assert_eq!(extract(&chd, &dir.path().join("extracted.iso")), plain);
}

#[test]
fn organize_decrypted_iso_without_key_becomes_a_chd() {
    let dir = tempfile::tempdir().unwrap();
    let plain = build_probe_iso();
    library_iso(dir.path(), &plain);

    let (output, rows) = organize(dir.path(), &[]);

    assert!(output.status.success(), "{}", combined(&output));
    let chd = dir.path().join("out/PS3/Game.chd");
    assert_eq!(files_under(&dir.path().join("out")), vec![chd.clone()]);
    let row = report_row(&rows, "Game.iso");
    assert_eq!(row["operation"], "compress", "{row}");
    assert_eq!(row["status"], "ok", "{row}");
    assert_eq!(extract(&chd, &dir.path().join("extracted.iso")), plain);
}

#[test]
fn organize_flags_pick_the_output_file_and_its_content() {
    let plain = build_probe_iso();
    let encrypted = encrypt_regions(&plain, &KEY);
    // (encrypted source, flags, output file, content the output decodes to)
    let cases: [(bool, &[&str], &str, &[u8]); 5] = [
        (true, &["--no-decrypt"], "Game.iso", &encrypted),
        (false, &["--no-decrypt"], "Game.chd", &plain),
        (true, &["--no-compress"], "Game.iso", &plain),
        (false, &["--no-compress"], "Game.iso", &plain),
        (
            true,
            &["--no-decrypt", "--no-compress"],
            "Game.iso",
            &encrypted,
        ),
    ];
    for (is_encrypted, flags, name, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        let source = if is_encrypted { &encrypted } else { &plain };
        let iso = library_iso(dir.path(), source);
        if is_encrypted {
            write_dkey(&iso, &KEY);
        }

        let (output, _) = organize(dir.path(), flags);

        assert!(output.status.success(), "{flags:?}: {}", combined(&output));
        let written = files_under(&dir.path().join("out/PS3"));
        assert_eq!(written.len(), 1, "{flags:?}: {written:?}");
        assert_eq!(written[0].file_name().unwrap(), name, "{flags:?}");
        let content = if name.ends_with(".chd") {
            extract(&written[0], &dir.path().join("extracted.iso"))
        } else {
            fs::read(&written[0]).unwrap()
        };
        assert!(content == expected, "{flags:?}: content differs");
    }
}

#[test]
fn organize_key_list_outside_the_library_decrypts_an_iso() {
    let dir = tempfile::tempdir().unwrap();
    let plain = build_probe_iso();
    library_iso(dir.path(), &encrypt_regions(&plain, &KEY));
    let keys = dir.path().join("ps3_disc.keys");
    fs::write(
        &keys,
        format!(
            "Other disc = {}\nThis disc = {}\n",
            hex(&WRONG_KEY),
            hex(&KEY)
        ),
    )
    .unwrap();

    let (output, _) = organize(dir.path(), &["--key", keys.to_str().unwrap()]);

    assert!(output.status.success(), "{}", combined(&output));
    let chd = dir.path().join("out/PS3/Game.chd");
    assert_eq!(files_under(&dir.path().join("out")), vec![chd.clone()]);
    assert_eq!(extract(&chd, &dir.path().join("extracted.iso")), plain);
}

#[test]
fn organize_encrypted_iso_without_key_fails_its_row_and_keeps_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let encrypted = encrypt_regions(&build_probe_iso(), &KEY);
    let iso = library_iso(dir.path(), &encrypted);

    let (_, rows) = organize(dir.path(), &["--move"]);

    let row = report_row(&rows, "Game.iso");
    assert_eq!(row["status"], "failed", "{row}");
    assert!(
        row["error"]
            .as_str()
            .is_some_and(|e| e.contains("no PS3 disc key found")),
        "{row}"
    );
    let written = files_under(&dir.path().join("out"));
    assert!(written.is_empty(), "{written:?}");
    assert_eq!(fs::read(&iso).unwrap(), encrypted);
}

#[test]
fn organize_verify_after_passes_and_move_releases_only_the_iso() {
    let dir = tempfile::tempdir().unwrap();
    let iso = library_iso(dir.path(), &encrypt_regions(&build_probe_iso(), &KEY));
    write_dkey(&iso, &KEY);

    let (output, rows) = organize(dir.path(), &["--move", "--verify-after"]);

    assert!(output.status.success(), "{}", combined(&output));
    assert!(dir.path().join("out/PS3/Game.chd").exists());
    assert!(!iso.exists());
    assert!(iso.with_extension("dkey").exists());
    // The report has no verify field. Under --verify-after a row stays ok only
    // with a verified verdict, and --move releases the source only for an ok row.
    let row = report_row(&rows, "Game.iso");
    assert_eq!(row["status"], "ok", "{row}");
}

#[test]
fn organize_dry_run_plans_the_real_output_and_writes_nothing() {
    let plain = build_probe_iso();
    let encrypted = encrypt_regions(&plain, &KEY);
    for is_encrypted in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let source = if is_encrypted { &encrypted } else { &plain };
        let iso = library_iso(dir.path(), source);
        if is_encrypted {
            write_dkey(&iso, &KEY);
        }

        let (dry, planned) = organize(dir.path(), &["--dry-run"]);

        assert!(dry.status.success(), "{}", combined(&dry));
        let written = files_under(&dir.path().join("out"));
        assert!(written.is_empty(), "{written:?}");
        if is_encrypted {
            assert!(
                combined(&dry).contains("Decrypt and compress to .chd"),
                "{}",
                combined(&dry)
            );
        }

        let (real, actual) = organize(dir.path(), &[]);

        assert!(real.status.success(), "{}", combined(&real));
        assert!(dir.path().join("out/PS3/Game.chd").exists());
        let plan = report_row(&planned, "Game.iso");
        let run = report_row(&actual, "Game.iso");
        assert_eq!(plan["output_path"], run["output_path"], "{plan}");
        assert_eq!(
            plan["operation"]
                .as_str()
                .unwrap()
                .trim_end_matches(" (dry run)"),
            run["operation"],
            "{plan}"
        );
    }
}

#[test]
fn organize_same_named_images_keep_the_decrypted_one() {
    let dir = tempfile::tempdir().unwrap();
    let plain = build_probe_iso();
    let lib = dir.path().join("lib");
    for (folder, bytes) in [("a", encrypt_regions(&plain, &KEY)), ("b", plain.clone())] {
        fs::create_dir_all(lib.join(folder)).unwrap();
        fs::write(lib.join(folder).join("Game.iso"), bytes).unwrap();
    }

    organize(dir.path(), &[]);

    let chd = dir.path().join("out/PS3/Game.chd");
    assert_eq!(files_under(&dir.path().join("out")), vec![chd.clone()]);
    assert_eq!(extract(&chd, &dir.path().join("extracted.iso")), plain);
}

#[test]
fn organize_hardlink_with_no_compress_places_a_decrypted_iso_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let plain = build_probe_iso();
    let source = library_iso(dir.path(), &plain);

    let (output, _) = organize(dir.path(), &["--link-mode", "hardlink", "--no-compress"]);

    assert!(output.status.success(), "{}", combined(&output));
    let iso = dir.path().join("out/PS3/Game.iso");
    assert_eq!(files_under(&dir.path().join("out")), vec![iso.clone()]);
    assert_eq!(fs::read(&iso).unwrap(), plain);
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(&iso).unwrap().ino(),
        fs::metadata(&source).unwrap().ino()
    );
}

#[test]
fn organize_hardlink_alone_still_compresses_a_decrypted_iso() {
    let dir = tempfile::tempdir().unwrap();
    let plain = build_probe_iso();
    library_iso(dir.path(), &plain);

    let (output, _) = organize(dir.path(), &["--link-mode", "hardlink"]);

    assert!(output.status.success(), "{}", combined(&output));
    let chd = dir.path().join("out/PS3/Game.chd");
    assert_eq!(files_under(&dir.path().join("out")), vec![chd.clone()]);
    assert_eq!(extract(&chd, &dir.path().join("extracted.iso")), plain);
}

/// An encrypted Game.iso with its key, beside an existing `out/PS3/Game.chd`.
fn keyed_iso_over_a_chd(dir: &Path) -> PathBuf {
    let iso = library_iso(dir, &encrypt_regions(&build_probe_iso(), &KEY));
    write_dkey(&iso, &KEY);
    let chd = dir.join("out/PS3/Game.chd");
    fs::create_dir_all(chd.parent().unwrap()).unwrap();
    fs::write(&chd, b"existing").unwrap();
    chd
}

#[test]
fn organize_on_conflict_skip_keeps_an_existing_chd() {
    let dir = tempfile::tempdir().unwrap();
    let chd = keyed_iso_over_a_chd(dir.path());

    let (output, rows) = organize(dir.path(), &["--on-conflict", "skip"]);

    assert!(output.status.success(), "{}", combined(&output));
    let row = report_row(&rows, "Game.iso");
    assert_eq!(row["status"], "skipped", "{row}");
    assert_eq!(fs::read(&chd).unwrap(), b"existing");
}

#[test]
fn organize_on_conflict_overwrite_replaces_an_existing_chd() {
    let dir = tempfile::tempdir().unwrap();
    let plain = build_probe_iso();
    let chd = keyed_iso_over_a_chd(dir.path());

    let (output, _) = organize(dir.path(), &["--on-conflict", "overwrite"]);

    assert!(output.status.success(), "{}", combined(&output));
    assert_eq!(extract(&chd, &dir.path().join("extracted.iso")), plain);
}

#[test]
fn organize_wrong_sibling_key_fails_the_row_and_keeps_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let iso = library_iso(dir.path(), &encrypt_regions(&build_probe_iso(), &KEY));
    write_dkey(&iso, &WRONG_KEY);

    let (output, rows) = organize(dir.path(), &["--move"]);

    assert!(!output.status.success(), "{}", combined(&output));
    let row = report_row(&rows, "Game.iso");
    assert_eq!(row["status"], "failed", "{row}");
    let written = files_under(&dir.path().join("out"));
    assert!(written.is_empty(), "{written:?}");
    assert!(iso.exists());
}

/// Writes `lib/Game.zip` holding `iso` as Game.iso and returns the zip path.
fn game_zip(dir: &Path, iso: &[u8]) -> PathBuf {
    let lib = dir.join("lib");
    fs::create_dir_all(&lib).unwrap();
    let zip_path = lib.join("Game.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&zip_path).unwrap());
    zip.start_file("Game.iso", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(iso).unwrap();
    zip.finish().unwrap();
    zip_path
}

/// `game_zip` with the key as Game.dkey beside the zip.
fn keyed_zip(dir: &Path, iso: &[u8]) {
    write_dkey(&game_zip(dir, iso), &KEY);
}

#[test]
fn organize_zip_with_encrypted_iso_follows_no_decrypt_and_no_compress() {
    let plain = build_probe_iso();
    let encrypted = encrypt_regions(&plain, &KEY);
    for (flag, expected) in [("--no-decrypt", &encrypted), ("--no-compress", &plain)] {
        let dir = tempfile::tempdir().unwrap();
        keyed_zip(dir.path(), &encrypted);

        let (output, _) = organize(dir.path(), &[flag]);

        assert!(output.status.success(), "{flag}: {}", combined(&output));
        let iso = dir.path().join("out/PS3/Game.iso");
        assert_eq!(files_under(&dir.path().join("out")), vec![iso.clone()]);
        assert_eq!(fs::read(&iso).unwrap(), *expected);
    }
}

#[test]
fn organize_zip_dry_run_plans_a_chd_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    keyed_zip(dir.path(), &encrypt_regions(&build_probe_iso(), &KEY));

    let (output, rows) = organize(dir.path(), &["--dry-run"]);

    assert!(output.status.success(), "{}", combined(&output));
    let written = files_under(&dir.path().join("out"));
    assert!(written.is_empty(), "{written:?}");
    let row = report_row(&rows, "Game.zip");
    let planned = Path::new(row["output_path"].as_str().unwrap());
    assert!(planned.ends_with("PS3/Game.chd"), "{row}");
}

/// Encrypted A.iso and B.iso with B's key beside it, and an `out/PS3` from an
/// earlier run that holds a plain A.iso and a Stale.iso.
fn clean_library(dir: &Path) {
    let encrypted = encrypt_regions(&build_probe_iso(), &KEY);
    let lib = dir.join("lib");
    let out = dir.join("out/PS3");
    fs::create_dir_all(&lib).unwrap();
    fs::create_dir_all(&out).unwrap();
    fs::write(lib.join("A.iso"), &encrypted).unwrap();
    fs::write(lib.join("B.iso"), &encrypted).unwrap();
    write_dkey(&lib.join("B.iso"), &KEY);
    fs::write(out.join("A.iso"), build_probe_iso()).unwrap();
    fs::write(out.join("Stale.iso"), b"stale").unwrap();
}

#[test]
fn organize_clean_keeps_a_failed_rows_output_and_drops_stale_files() {
    let dir = tempfile::tempdir().unwrap();
    clean_library(dir.path());

    let (_, rows) = organize(dir.path(), &["--clean"]);

    let out = dir.path().join("out/PS3");
    let row = report_row(&rows, "A.iso");
    assert_eq!(row["status"], "failed", "{row}");
    assert_eq!(fs::read(out.join("A.iso")).unwrap(), build_probe_iso());
    assert!(out.join("B.chd").exists());
    assert!(!out.join("Stale.iso").exists());
}

#[test]
fn organize_clean_drops_an_iso_once_its_chd_is_written() {
    let dir = tempfile::tempdir().unwrap();
    clean_library(dir.path());
    write_dkey(&dir.path().join("lib/A.iso"), &KEY);

    let (output, _) = organize(dir.path(), &["--clean"]);

    assert!(output.status.success(), "{}", combined(&output));
    let out = dir.path().join("out/PS3");
    assert!(out.join("A.chd").exists());
    assert!(!out.join("A.iso").exists());
}

/// The probe image with only its last encrypted sector encrypted, so the disc
/// is partly decrypted. `build_probe_iso` zeroes that sector in plaintext.
fn partly_decrypted_image() -> Vec<u8> {
    let mut partly = build_probe_iso();
    let encrypted = encrypt_regions(&partly, &KEY);
    let at = ENC_LAST as usize * SECTOR;
    partly[at..at + SECTOR].copy_from_slice(&encrypted[at..at + SECTOR]);
    partly
}

/// `partly_decrypted_image` as `lib/Game.iso`, with its key beside it.
fn partly_decrypted_iso(dir: &Path) -> PathBuf {
    let iso = library_iso(dir, &partly_decrypted_image());
    write_dkey(&iso, &KEY);
    iso
}

#[test]
fn organize_move_fails_a_partly_decrypted_iso_and_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let iso = partly_decrypted_iso(dir.path());

    let (output, rows) = organize(dir.path(), &["--move"]);

    assert!(
        combined(&output).contains("partly decrypted"),
        "{}",
        combined(&output)
    );
    let row = report_row(&rows, "Game.iso");
    assert_eq!(row["status"], "failed", "{row}");
    let written = files_under(&dir.path().join("out"));
    assert!(written.is_empty(), "{written:?}");
    assert!(iso.exists());
}

#[test]
fn organize_no_decrypt_still_succeeds_on_a_partly_decrypted_iso() {
    let dir = tempfile::tempdir().unwrap();
    let iso = partly_decrypted_iso(dir.path());
    let source = fs::read(&iso).unwrap();

    let (output, rows) = organize(dir.path(), &["--no-decrypt"]);

    assert!(output.status.success(), "{}", combined(&output));
    let row = report_row(&rows, "Game.iso");
    assert_eq!(row["status"], "ok", "{row}");
    let chd = dir.path().join("out/PS3/Game.chd");
    assert_eq!(files_under(&dir.path().join("out")), vec![chd.clone()]);
    assert_eq!(extract(&chd, &dir.path().join("extracted.iso")), source);
}

/// Runs `organize` with `extra` and checks that `out/PS3` holds only Game.iso,
/// byte for byte `source`.
fn assert_copied_iso(dir: &Path, extra: &[&str], source: &[u8]) {
    let (output, _) = organize(dir, extra);

    assert!(output.status.success(), "{}", combined(&output));
    let iso = dir.join("out/PS3/Game.iso");
    assert_eq!(files_under(&dir.join("out")), vec![iso.clone()]);
    assert_eq!(fs::read(&iso).unwrap(), source);
}

#[test]
fn organize_no_decrypt_copies_a_3k3y_partly_decrypted_iso() {
    let dir = tempfile::tempdir().unwrap();
    let marked = build_3k3y(&partly_decrypted_image());
    let iso = library_iso(dir.path(), &marked);
    write_dkey(&iso, &KEY);

    assert_copied_iso(dir.path(), &["--no-decrypt"], &marked);
}

#[test]
fn organize_no_decrypt_copies_a_3k3y_partly_decrypted_iso_from_a_zip() {
    let dir = tempfile::tempdir().unwrap();
    let marked = build_3k3y(&partly_decrypted_image());
    keyed_zip(dir.path(), &marked);

    assert_copied_iso(dir.path(), &["--no-decrypt"], &marked);
}

#[test]
fn organize_no_decrypt_copies_a_3k3y_zip_with_a_key_from_outside_the_library() {
    let dir = tempfile::tempdir().unwrap();
    let marked = build_3k3y(&partly_decrypted_image());
    game_zip(dir.path(), &marked);
    let key = dir.path().join("game.dkey");
    fs::write(&key, hex(&KEY)).unwrap();

    let key_arg = key.to_str().unwrap();
    assert_copied_iso(dir.path(), &["--no-decrypt", "--key", key_arg], &marked);
}

/// A decrypted disc whose EBOOT.BIN is a plain ELF and whose LIC.DAT entry is
/// renamed away.
fn elf_iso_without_lic_dat() -> Vec<u8> {
    let mut iso = build_probe_iso();
    let at = EBOOT_LBA as usize * SECTOR;
    iso[at..at + SECTOR].fill(0);
    iso[at..at + 4].copy_from_slice(b"\x7FELF");
    let name = iso.windows(9).position(|w| w == b"LIC.DAT;1").unwrap();
    iso[name..name + 9].copy_from_slice(b"LIC.BAK;1");
    iso
}

#[test]
fn organize_elf_iso_without_lic_dat_or_key_becomes_a_chd() {
    let dir = tempfile::tempdir().unwrap();
    let source = elf_iso_without_lic_dat();
    library_iso(dir.path(), &source);

    let (output, _) = organize(dir.path(), &[]);

    assert!(output.status.success(), "{}", combined(&output));
    let chd = dir.path().join("out/PS3/Game.chd");
    assert_eq!(files_under(&dir.path().join("out")), vec![chd.clone()]);
    assert_eq!(extract(&chd, &dir.path().join("extracted.iso")), source);
}

#[test]
fn organize_no_compress_copies_an_elf_iso_without_lic_dat() {
    let dir = tempfile::tempdir().unwrap();
    let source = elf_iso_without_lic_dat();
    library_iso(dir.path(), &source);

    assert_copied_iso(dir.path(), &["--no-compress"], &source);
}

#[test]
fn organize_clean_keeps_a_partly_decrypted_rows_earlier_output() {
    let dir = tempfile::tempdir().unwrap();
    let lib = dir.path().join("lib");
    let out = dir.path().join("out/PS3");
    fs::create_dir_all(&lib).unwrap();
    fs::create_dir_all(&out).unwrap();
    let a = lib.join("A.iso");
    fs::write(&a, partly_decrypted_image()).unwrap();
    write_dkey(&a, &KEY);
    let b = lib.join("B.iso");
    fs::write(&b, encrypt_regions(&build_probe_iso(), &KEY)).unwrap();
    write_dkey(&b, &KEY);
    fs::write(out.join("A.iso"), b"earlier run").unwrap();

    let (_, rows) = organize(dir.path(), &["--clean"]);

    let row = report_row(&rows, "A.iso");
    assert_eq!(row["status"], "failed", "{row}");
    assert_eq!(fs::read(out.join("A.iso")).unwrap(), b"earlier run");
    assert!(out.join("B.chd").exists());
}
