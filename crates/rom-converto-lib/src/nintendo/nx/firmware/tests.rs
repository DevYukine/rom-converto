use super::*;
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use crate::nintendo::nx::decrypt::decrypt_container;
use crate::nintendo::nx::derive_paths::derive_firmware_path;
use crate::nintendo::nx::error::{NxError, NxResult};
use crate::nintendo::nx::keys::KeySet;
use crate::nintendo::nx::models::nca::{CONTENT_TYPE_DATA, CONTENT_TYPE_PROGRAM};
use crate::nintendo::nx::models::pfs0::Pfs0;
use crate::nintendo::nx::test_fixtures::{
    TEST_HEADER_KEY, build_meta_nca, build_nca, build_test_nsp, noise, pfs0_section, romfs_image,
    romfs_section, synthetic_keyset,
};
use crate::util::{CancelToken, NoProgress};

const SYSTEM_UPDATE_TITLE: u64 = 0x0100_0000_0000_0816;
const SYSTEM_VERSION_TITLE: u64 = 0x0100_0000_0000_0809;
const PROGRAM_TITLE: u64 = 0x0100_0000_0000_0801;

type Files = Vec<(String, Vec<u8>)>;

fn hex_name(byte: u8, suffix: &str) -> String {
    format!("{}{suffix}", format!("{byte:02x}").repeat(16))
}

/// A SystemVersion file: version bytes, platform, display strings.
fn system_version() -> Vec<u8> {
    let mut sysver = vec![0u8; 0x100];
    sysver[..3].copy_from_slice(&[23, 0, 1]);
    sysver[0x08..0x0A].copy_from_slice(b"NX");
    sysver[0x68..0x6E].copy_from_slice(b"23.0.1");
    let title = b"NintendoSDK Firmware for NX 23.0.1-1.0";
    sysver[0x80..0x80 + title.len()].copy_from_slice(title);
    sysver
}

/// Four encrypted NCAs in a deliberately unsorted order.
fn firmware_files() -> Files {
    firmware_files_with(system_version())
}

fn firmware_files_with(sysver: Vec<u8>) -> Files {
    let update_meta = build_meta_nca(SYSTEM_UPDATE_TITLE, 0x1700_0100, 0x03, &[[0x44; 16]]);
    let data_meta = build_meta_nca(SYSTEM_VERSION_TITLE, 0x1700_0100, 0x02, &[[0x99; 16]]);
    let data = build_nca(
        CONTENT_TYPE_DATA,
        SYSTEM_VERSION_TITLE,
        [0; 16],
        &[romfs_section(&romfs_image(&[("file", sysver)]).0)],
    );
    let program = build_nca(
        CONTENT_TYPE_PROGRAM,
        PROGRAM_TITLE,
        [0; 16],
        &[pfs0_section(&[("main".into(), noise(0x3000, 7))])],
    );
    vec![
        (hex_name(0xee, ".nca"), program),
        (hex_name(0x22, ".cnmt.nca"), update_meta),
        (hex_name(0x99, ".nca"), data),
        (hex_name(0x44, ".cnmt.nca"), data_meta),
    ]
}

fn sorted(mut files: Files) -> Files {
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

fn write_folder(root: &Path, files: &[(String, Vec<u8>)]) {
    fs::create_dir_all(root).unwrap();
    for (name, data) in files {
        fs::write(root.join(name), data).unwrap();
    }
}

fn write_zip(path: &Path, entries: &[(String, Vec<u8>)], method: zip::CompressionMethod) {
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    let opts: zip::write::SimpleFileOptions =
        zip::write::FileOptions::default().compression_method(method);
    for (name, data) in entries {
        zip.start_file(name.as_str(), opts).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
}

fn read_dnsp(bytes: &[u8]) -> Files {
    let mut cursor = Cursor::new(bytes);
    let pfs0 = Pfs0::read(&mut cursor).unwrap();
    pfs0.files
        .iter()
        .map(|f| {
            let start = (pfs0.data_section_offset + f.data_offset) as usize;
            (
                f.name.clone(),
                bytes[start..start + f.size as usize].to_vec(),
            )
        })
        .collect()
}

async fn decrypt(input: &Path, output: &Path, keys: KeySet) -> NxResult<NxFirmwareInfo> {
    decrypt_firmware_async(
        input.to_path_buf(),
        output.to_path_buf(),
        keys,
        true,
        &NoProgress,
        CancelToken::new(),
    )
    .await
}

fn assert_info(info: &NxFirmwareInfo, decrypted: bool) {
    assert_eq!(info.version, "23.0.1");
    assert_eq!((info.major, info.minor, info.micro), (23, 0, 1));
    assert_eq!(info.nca_count, 4);
    assert_eq!(info.title_count, 2);
    assert_eq!(info.decrypted, decrypted);
}

/// Decrypts `files` from a flat folder and returns the output bytes.
async fn baseline_output(tmp: &TempDir, files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let input = tmp.path().join("base_in");
    write_folder(&input, files);
    let output = tmp.path().join("base.dnsp");
    decrypt(&input, &output, synthetic_keyset()).await.unwrap();
    fs::read(output).unwrap()
}

/// A fresh output directory plus the output path inside it.
fn out_target(tmp: &TempDir) -> (PathBuf, PathBuf) {
    let dir = tmp.path().join("out");
    fs::create_dir_all(&dir).unwrap();
    let output = dir.join("out.dnsp");
    (dir, output)
}

fn assert_nothing_written(dir: &Path, output: &Path) {
    assert!(!output.exists());
    assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
}

#[tokio::test]
async fn folder_decrypts_to_dnsp_with_original_names() {
    let tmp = TempDir::new().unwrap();
    let files = firmware_files();
    let input = tmp.path().join("Firmware 23.0.1");
    write_folder(&input, &files);
    let (_, output) = out_target(&tmp);

    let info = decrypt(&input, &output, synthetic_keyset()).await.unwrap();
    assert_info(&info, true);

    let entries = read_dnsp(&fs::read(&output).unwrap());
    let expected = sorted(files);
    assert_eq!(
        entries.iter().map(|e| &e.0).collect::<Vec<_>>(),
        expected.iter().map(|e| &e.0).collect::<Vec<_>>()
    );
    for ((name, data), (_, original)) in entries.iter().zip(&expected) {
        assert_eq!(data.len(), original.len(), "{name}");
        assert_eq!(&data[0x200..0x204], b"DNCA", "{name}");
    }

    let reread = read_firmware_info(&output, &KeySet::default(), &CancelToken::new()).unwrap();
    assert_info(&reread, true);
}

#[tokio::test]
async fn entries_match_decrypt_container_output() {
    let tmp = TempDir::new().unwrap();
    let files = firmware_files();
    let input = tmp.path().join("in");
    write_folder(&input, &files);
    let (_, output) = out_target(&tmp);
    decrypt(&input, &output, synthetic_keyset()).await.unwrap();

    let nsp = tmp.path().join("ref.nsp");
    let reference = tmp.path().join("ref.dnsp");
    fs::write(&nsp, build_test_nsp(&sorted(files))).unwrap();
    decrypt_container(&nsp, &reference, &synthetic_keyset(), &NoProgress, None).unwrap();

    assert_eq!(
        read_dnsp(&fs::read(&output).unwrap()),
        read_dnsp(&fs::read(&reference).unwrap())
    );
}

#[tokio::test]
async fn nested_folder_with_stray_files_gives_same_output() {
    let tmp = TempDir::new().unwrap();
    let files = firmware_files();
    let baseline = baseline_output(&tmp, &files).await;

    let input = tmp.path().join("nested");
    write_folder(&input, &files[..2]);
    write_folder(&input.join("sub").join("deeper"), &files[2..]);
    fs::write(input.join("README.txt"), b"not an nca").unwrap();
    fs::write(input.join(".DS_Store"), noise(64, 3)).unwrap();
    fs::write(input.join("sub").join("notes.txt"), b"stray").unwrap();
    fs::write(
        input.join(format!("._{}", hex_name(0xee, ".nca"))),
        [0x00, 0x05, 0x16, 0x07],
    )
    .unwrap();
    let (_, output) = out_target(&tmp);

    let info = decrypt(&input, &output, synthetic_keyset()).await.unwrap();
    assert_info(&info, true);
    assert_eq!(fs::read(&output).unwrap(), baseline);
}

#[tokio::test]
async fn stored_and_deflated_zips_give_same_output() {
    let tmp = TempDir::new().unwrap();
    let files = firmware_files();
    let baseline = baseline_output(&tmp, &files).await;

    let stored = tmp.path().join("stored.zip");
    write_zip(&stored, &files, zip::CompressionMethod::Stored);

    let prefixed: Files = files
        .iter()
        .map(|(name, data)| (format!("Firmware 23.0.1/{name}"), data.clone()))
        .chain([
            ("Firmware 23.0.1/README.txt".to_string(), b"stray".to_vec()),
            (
                format!("__MACOSX/Firmware 23.0.1/._{}", hex_name(0xee, ".nca")),
                vec![0x00, 0x05, 0x16, 0x07],
            ),
        ])
        .collect();
    let deflated = tmp.path().join("deflated.zip");
    write_zip(&deflated, &prefixed, zip::CompressionMethod::Deflated);

    for (zip_path, out_name) in [(&stored, "stored.dnsp"), (&deflated, "deflated.dnsp")] {
        let output = tmp.path().join(out_name);
        let info = decrypt(zip_path, &output, synthetic_keyset())
            .await
            .unwrap();
        assert_info(&info, true);
        assert_eq!(fs::read(&output).unwrap(), baseline, "{out_name}");
    }
}

/// Overwrites the u32 at `field` of the first record starting with `sig`.
fn patch_first_record(zip: &mut [u8], sig: &[u8; 4], field: usize, value: u32) {
    let at = zip.windows(4).position(|w| w == sig).unwrap();
    zip[at + field..at + field + 4].copy_from_slice(&value.to_le_bytes());
}

#[tokio::test]
async fn wrong_declared_member_size_is_rejected() {
    let tmp = TempDir::new().unwrap();
    let archive = tmp.path().join("fw.zip");
    write_zip(
        &archive,
        &firmware_files(),
        zip::CompressionMethod::Deflated,
    );
    let honest = fs::read(&archive).unwrap();
    let real = u32::from_le_bytes(honest[22..26].try_into().unwrap());
    let (dir, output) = out_target(&tmp);

    for wrong in [real + 0x1000, real / 2] {
        let mut bytes = honest.clone();
        patch_first_record(&mut bytes, b"PK\x03\x04", 22, wrong);
        patch_first_record(&mut bytes, b"PK\x01\x02", 24, wrong);
        let patched = tmp.path().join("patched.zip");
        fs::write(&patched, &bytes).unwrap();

        decrypt(&patched, &output, synthetic_keyset())
            .await
            .unwrap_err();
        assert_nothing_written(&dir, &output);
    }
}

/// Overwrites a u32 in the local header and the central-directory record
/// of `member`, found by its name bytes (at 30 and 46 into the records).
fn patch_member(
    zip: &mut [u8],
    member: &str,
    local_field: usize,
    central_field: usize,
    value: u32,
) {
    let name = member.as_bytes();
    let mut hits = zip
        .windows(name.len())
        .enumerate()
        .filter(|(_, w)| *w == name)
        .map(|(at, _)| at);
    let local = hits.next().unwrap() - 30 + local_field;
    let central = hits.next().unwrap() - 46 + central_field;
    zip[local..local + 4].copy_from_slice(&value.to_le_bytes());
    zip[central..central + 4].copy_from_slice(&value.to_le_bytes());
}

#[tokio::test]
async fn zip_members_sharing_data_are_rejected() {
    let tmp = TempDir::new().unwrap();
    let files = firmware_files();
    let archive = tmp.path().join("fw.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    let opts: zip::write::SimpleFileOptions =
        zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in &files {
        zip.start_file(name.as_str(), opts).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.shallow_copy_file(&files[0].0, &hex_name(0x77, ".nca"))
        .unwrap();
    zip.finish().unwrap();
    let (dir, output) = out_target(&tmp);

    decrypt(&archive, &output, synthetic_keyset())
        .await
        .unwrap_err();
    assert_nothing_written(&dir, &output);
    read_firmware_info(&archive, &synthetic_keyset(), &CancelToken::new()).unwrap_err();
}

#[tokio::test]
async fn info_inflates_only_the_version_nca() {
    let tmp = TempDir::new().unwrap();
    let files = firmware_files();
    let archive = tmp.path().join("fw.zip");
    write_zip(&archive, &files, zip::CompressionMethod::Deflated);
    let mut bytes = fs::read(&archive).unwrap();
    // The program NCA is neither a meta nor the version title.
    let crc_at = bytes
        .windows(files[0].0.len())
        .position(|w| w == files[0].0.as_bytes())
        .unwrap()
        - 30
        + 14;
    let real = u32::from_le_bytes(bytes[crc_at..crc_at + 4].try_into().unwrap());
    patch_member(&mut bytes, &files[0].0, 14, 16, !real);
    fs::write(&archive, &bytes).unwrap();

    let info = read_firmware_info(&archive, &synthetic_keyset(), &CancelToken::new()).unwrap();
    assert_info(&info, false);

    let (dir, output) = out_target(&tmp);
    decrypt(&archive, &output, synthetic_keyset())
        .await
        .unwrap_err();
    assert_nothing_written(&dir, &output);
}

#[test]
fn oversized_version_nca_is_rejected() {
    let tmp = TempDir::new().unwrap();
    let files = firmware_files();
    let archive = tmp.path().join("fw.zip");
    write_zip(&archive, &files, zip::CompressionMethod::Deflated);
    let mut bytes = fs::read(&archive).unwrap();
    patch_member(&mut bytes, &hex_name(0x99, ".nca"), 22, 24, 17 << 20);
    fs::write(&archive, &bytes).unwrap();

    let err = read_firmware_info(&archive, &synthetic_keyset(), &CancelToken::new()).unwrap_err();
    assert!(err.to_string().contains("16 MiB"), "{err}");
}

#[test]
fn info_reads_encrypted_folder_and_zip() {
    let tmp = TempDir::new().unwrap();
    let files = firmware_files();
    let folder = tmp.path().join("fw");
    write_folder(&folder, &files);
    let archive = tmp.path().join("fw.zip");
    write_zip(&archive, &files, zip::CompressionMethod::Deflated);

    for input in [&folder, &archive] {
        let info = read_firmware_info(input, &synthetic_keyset(), &CancelToken::new()).unwrap();
        assert_info(&info, false);
    }
}

#[tokio::test]
async fn missing_system_update_meta_is_not_firmware() {
    let tmp = TempDir::new().unwrap();
    let files: Files = firmware_files()
        .into_iter()
        .filter(|(name, _)| *name != hex_name(0x22, ".cnmt.nca"))
        .collect();
    let input = tmp.path().join("in");
    write_folder(&input, &files);
    let (dir, output) = out_target(&tmp);

    let err = decrypt(&input, &output, synthetic_keyset())
        .await
        .unwrap_err();
    assert!(matches!(err, NxError::NotFirmware(_)), "{err:?}");
    assert_nothing_written(&dir, &output);
}

#[tokio::test]
async fn missing_version_data_title_is_not_firmware() {
    let tmp = TempDir::new().unwrap();
    let files: Files = firmware_files()
        .into_iter()
        .filter(|(name, _)| *name != hex_name(0x99, ".nca"))
        .collect();
    let input = tmp.path().join("in");
    write_folder(&input, &files);
    let (dir, output) = out_target(&tmp);

    let err = decrypt(&input, &output, synthetic_keyset())
        .await
        .unwrap_err();
    assert!(matches!(err, NxError::NotFirmware(_)), "{err:?}");
    assert_nothing_written(&dir, &output);
}

#[tokio::test]
async fn missing_key_area_key_fails_without_output() {
    let tmp = TempDir::new().unwrap();
    let input = tmp.path().join("in");
    write_folder(&input, &firmware_files());
    let (dir, output) = out_target(&tmp);
    let keys = KeySet {
        header_key: Some(TEST_HEADER_KEY),
        ..KeySet::default()
    };

    let err = decrypt(&input, &output, keys).await.unwrap_err();
    assert!(matches!(err, NxError::MissingKey { .. }), "{err:?}");
    assert_nothing_written(&dir, &output);
}

#[tokio::test]
async fn duplicate_file_name_in_two_folders_is_rejected() {
    let tmp = TempDir::new().unwrap();
    let files = firmware_files();
    let input = tmp.path().join("in");
    write_folder(&input.join("a"), &files);
    write_folder(&input.join("b"), &files[..1]);
    let (dir, output) = out_target(&tmp);

    let err = decrypt(&input, &output, synthetic_keyset())
        .await
        .unwrap_err();
    assert!(matches!(err, NxError::DuplicateEntryName(_)), "{err:?}");
    assert_nothing_written(&dir, &output);
}

#[tokio::test]
async fn unsafe_nca_name_is_rejected() {
    let tmp = TempDir::new().unwrap();
    let mut files = firmware_files();
    files[0].0 = "bad name.nca".into();
    let input = tmp.path().join("in");
    write_folder(&input, &files);
    let (dir, output) = out_target(&tmp);

    let err = decrypt(&input, &output, synthetic_keyset())
        .await
        .unwrap_err();
    assert!(matches!(err, NxError::InvalidFirmwareNcaName(_)), "{err:?}");
    assert_nothing_written(&dir, &output);
}

#[tokio::test]
async fn non_dump_hex_names_are_rejected() {
    for bad in [format!("{}.nca", "g".repeat(32)), "abcd.nca".to_string()] {
        let tmp = TempDir::new().unwrap();
        let mut files = firmware_files();
        files[0].0 = bad;
        let input = tmp.path().join("in");
        write_folder(&input, &files);
        let (dir, output) = out_target(&tmp);

        let err = decrypt(&input, &output, synthetic_keyset())
            .await
            .unwrap_err();
        assert!(matches!(err, NxError::InvalidFirmwareNcaName(_)), "{err:?}");
        assert_nothing_written(&dir, &output);
    }
}

#[tokio::test]
async fn uppercase_hex_name_is_accepted_and_kept() {
    let tmp = TempDir::new().unwrap();
    let mut files = firmware_files();
    let upper = hex_name(0xee, ".nca").to_uppercase();
    files[0].0 = upper.clone();
    let input = tmp.path().join("in");
    write_folder(&input, &files);
    let (_, output) = out_target(&tmp);

    let info = decrypt(&input, &output, synthetic_keyset()).await.unwrap();
    assert_info(&info, true);
    let names: Vec<String> = read_dnsp(&fs::read(&output).unwrap())
        .into_iter()
        .map(|e| e.0)
        .collect();
    assert!(names.contains(&upper), "{names:?}");
}

#[tokio::test]
async fn zip_of_game_ncas_is_not_firmware() {
    let tmp = TempDir::new().unwrap();
    let game_title = 0x0100_0000_0001_0000;
    let game: Files = vec![
        (
            hex_name(0x11, ".nca"),
            build_nca(
                CONTENT_TYPE_PROGRAM,
                game_title,
                [0; 16],
                &[pfs0_section(&[("main".into(), noise(0x3000, 5))])],
            ),
        ),
        (
            hex_name(0x12, ".cnmt.nca"),
            build_meta_nca(game_title, 0, 0x80, &[[0x11; 16]]),
        ),
    ];
    let archive = tmp.path().join("game.zip");
    write_zip(&archive, &game, zip::CompressionMethod::Deflated);
    let (dir, output) = out_target(&tmp);

    let err = decrypt(&archive, &output, synthetic_keyset())
        .await
        .unwrap_err();
    assert!(matches!(err, NxError::NotFirmware(_)), "{err:?}");
    assert_nothing_written(&dir, &output);

    let err = read_firmware_info(&archive, &synthetic_keyset(), &CancelToken::new()).unwrap_err();
    assert!(matches!(err, NxError::NotFirmware(_)), "{err:?}");
}

#[tokio::test]
async fn short_system_version_is_rejected() {
    let tmp = TempDir::new().unwrap();
    let input = tmp.path().join("in");
    write_folder(
        &input,
        &firmware_files_with(system_version()[..0x80].to_vec()),
    );
    let (dir, output) = out_target(&tmp);

    read_firmware_info(&input, &synthetic_keyset(), &CancelToken::new()).unwrap_err();
    decrypt(&input, &output, synthetic_keyset())
        .await
        .unwrap_err();
    assert_nothing_written(&dir, &output);
}

#[tokio::test]
async fn empty_display_version_falls_back_to_version_bytes() {
    let tmp = TempDir::new().unwrap();
    let mut sysver = system_version();
    sysver[0x68..0x80].fill(0);
    let input = tmp.path().join("in");
    write_folder(&input, &firmware_files_with(sysver));
    let (_, output) = out_target(&tmp);

    let info = read_firmware_info(&input, &synthetic_keyset(), &CancelToken::new()).unwrap();
    assert_info(&info, false);
    let info = decrypt(&input, &output, synthetic_keyset()).await.unwrap();
    assert_info(&info, true);
}

#[tokio::test]
async fn already_decrypted_ncas_are_rejected() {
    let tmp = TempDir::new().unwrap();
    let baseline = baseline_output(&tmp, &firmware_files()).await;
    let input = tmp.path().join("decrypted_in");
    write_folder(&input, &read_dnsp(&baseline));
    let (dir, output) = out_target(&tmp);

    let err = decrypt(&input, &output, synthetic_keyset())
        .await
        .unwrap_err();
    assert!(matches!(err, NxError::AlreadyDecrypted(_)), "{err:?}");
    assert_nothing_written(&dir, &output);
}

#[tokio::test]
async fn cancelled_run_leaves_nothing_behind() {
    let tmp = TempDir::new().unwrap();
    let input = tmp.path().join("in");
    write_folder(&input, &firmware_files());
    let (dir, output) = out_target(&tmp);
    let cancel = CancelToken::new();
    cancel.cancel();

    let err = decrypt_firmware_async(
        input,
        output.clone(),
        synthetic_keyset(),
        true,
        &NoProgress,
        cancel,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, NxError::Cancelled(_)), "{err:?}");
    assert_nothing_written(&dir, &output);
}

#[test]
fn firmware_dir_detection_needs_a_top_level_nca() {
    let tmp = TempDir::new().unwrap();
    let firmware = tmp.path().join("fw");
    write_folder(&firmware, &firmware_files());
    assert!(is_firmware_dir(&firmware));

    let empty = tmp.path().join("empty");
    fs::create_dir_all(&empty).unwrap();
    assert!(!is_firmware_dir(&empty));

    let game = tmp.path().join("game");
    for sub in ["code", "content", "meta"] {
        write_folder(&game.join(sub), &firmware_files()[..1]);
    }
    assert!(!is_firmware_dir(&game));
}

#[test]
fn nested_firmware_dir_detection_looks_one_level_down() {
    let tmp = TempDir::new().unwrap();
    let dump = tmp.path().join("dump");
    write_folder(&dump.join("Firmware 23.0.1"), &firmware_files());
    assert!(!is_firmware_dir(&dump));
    assert_eq!(
        nested_firmware_dir(&dump),
        Some(dump.join("Firmware 23.0.1"))
    );

    let deeper = tmp.path().join("deeper");
    write_folder(&deeper.join("a").join("b"), &firmware_files());
    assert_eq!(nested_firmware_dir(&deeper), None);

    let junk = tmp.path().join("junk");
    write_folder(&junk.join("@eaDir"), &firmware_files());
    assert_eq!(nested_firmware_dir(&junk), None);
}

#[test]
fn firmware_zip_detection_needs_an_nca_member() {
    let tmp = TempDir::new().unwrap();
    let firmware = tmp.path().join("fw.zip");
    write_zip(&firmware, &firmware_files(), zip::CompressionMethod::Stored);
    assert!(is_firmware_zip(&firmware));

    let game = tmp.path().join("game.zip");
    write_zip(
        &game,
        &[("game.nsp".to_string(), noise(0x400, 1))],
        zip::CompressionMethod::Stored,
    );
    assert!(!is_firmware_zip(&game));
}

#[test]
fn derived_firmware_path_replaces_only_the_container_suffix() {
    assert_eq!(
        derive_firmware_path(Path::new("x/Firmware 23.0.1.zip")),
        Path::new("x/Firmware 23.0.1.dnsp")
    );

    let tmp = TempDir::new().unwrap();
    let folder = tmp.path().join("x").join("Firmware 23.0.1");
    fs::create_dir_all(&folder).unwrap();
    assert_eq!(
        derive_firmware_path(&folder),
        tmp.path().join("x").join("Firmware 23.0.1.dnsp")
    );
}

#[test]
fn derived_firmware_path_absolutizes_the_current_dir() {
    let derived = derive_firmware_path(Path::new("."));
    let name = derived.file_name().unwrap().to_str().unwrap();
    assert!(name.ends_with(".dnsp"), "{name}");
    assert!(name != "..dnsp" && name != ".dnsp", "{name}");
}
