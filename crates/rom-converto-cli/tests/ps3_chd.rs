use rom_converto_lib::util::aes::aes128_cbc_encrypt_nopad;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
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
    // The disc key proves a decrypted disc only from samples that read as
    // plaintext, so the noise behind the file magics is zeroed.
    let mut plain = build_plain_iso();
    for lba in ENC_FIRST..=ENC_LAST {
        let magic_len = match lba {
            LIC_LBA => 8,
            EBOOT_LBA => 4,
            _ => 0,
        };
        let at = lba as usize * SECTOR;
        plain[at + magic_len..at + SECTOR].fill(0);
    }
    fs::write(&iso, plain).unwrap();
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
