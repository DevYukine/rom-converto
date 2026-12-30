use serde_json::Value;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const DUMP_NAME: &str = "Contoso.Racer_1.0.0.20_x64__zjr0dfhgjwvde";
const DLC_NAME: &str = "Contoso.Racer.Pack_1.0.0.0_neutral__zjr0dfhgjwvde";
const HEADER_SIZE: usize = 4096;
const LEVEL_BIN_LEN: usize = 350 * 1024;

const BASE_MANIFEST: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/2010/manifest" xmlns:mx="http://schemas.microsoft.com/appx/2013/xbox/manifest" IgnorableNamespaces="mx">
  <Identity Name="ContosoRacer" Publisher="CN=Publisher" Version="1.0.0.20" ProcessorArchitecture="x64" />
  <Properties>
    <DisplayName>Contoso Racer &amp; Friends</DisplayName>
    <PublisherDisplayName>Contoso</PublisherDisplayName>
  </Properties>
  <Applications>
    <Application Id="App" Executable="Racer.exe" EntryPoint="Racer.App">
      <Extensions>
        <mx:Extension Category="xbox.live">
          <mx:XboxLive TitleId="1A2B3C4D" PrimaryServiceConfigId="0c0a1b2c-3d4e-4f50-8a6b-7c8d9e0f1a2b" />
        </mx:Extension>
      </Extensions>
    </Application>
  </Applications>
</Package>
"#;

const DLC_MANIFEST: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/2010/manifest" xmlns:mx="http://schemas.microsoft.com/appx/2013/xbox/manifest" IgnorableNamespaces="mx">
  <Identity Name="ContosoRacerPack" Publisher="CN=Publisher" Version="1.0.0.0" ProcessorArchitecture="neutral" />
  <Properties>
    <DisplayName>Contoso Racer Track Pack</DisplayName>
    <PublisherDisplayName>Contoso</PublisherDisplayName>
    <mx:ContentPackage>true</mx:ContentPackage>
    <mx:AllowedProduct Id="6f9619ff-8b86-d011-b42d-00c04fc964ff" />
  </Properties>
</Package>
"#;

/// Relative `/`-joined path to file bytes, `None` for a folder.
type Tree = BTreeMap<String, Option<Vec<u8>>>;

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

fn run(args: &[&dyn AsRef<OsStr>]) -> Output {
    bin()
        .args(args.iter().map(|a| a.as_ref()))
        .output()
        .unwrap()
}

fn run_ok(args: &[&dyn AsRef<OsStr>]) -> Output {
    let output = run(args);
    assert!(output.status.success(), "{}", combined(&output));
    output
}

fn pseudo_random(len: usize) -> Vec<u8> {
    let mut state = 0x2545_F491u32;
    (0..len)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        })
        .collect()
}

fn base_dump(parent: &Path) -> PathBuf {
    let root = parent.join(DUMP_NAME);
    let mount = root.join("Mount");
    let data = mount.join("Data");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir(mount.join("emptydir")).unwrap();
    fs::write(mount.join("AppxManifest.xml"), BASE_MANIFEST).unwrap();
    let exe: Vec<u8> = (0..6000u32).map(|i| (i % 251) as u8).collect();
    fs::write(mount.join("Racer.exe"), exe).unwrap();
    let level = pseudo_random(LEVEL_BIN_LEN);
    fs::write(data.join("level.bin"), &level).unwrap();
    fs::write(data.join("copy.bin"), &level).unwrap();
    fs::write(data.join("zero.bin"), vec![0u8; 400 * 1024]).unwrap();
    fs::write(data.join("text.txt"), "lap time 1:23.456\n".repeat(2000)).unwrap();
    fs::write(mount.join("empty.txt"), b"").unwrap();
    fs::write(root.join("era.vbi"), vec![0x5Au8; 4096]).unwrap();
    root
}

fn dlc_dump(parent: &Path) -> PathBuf {
    let root = parent.join(DLC_NAME);
    let mount = root.join("Mount");
    fs::create_dir_all(mount.join("Tracks")).unwrap();
    fs::write(mount.join("AppxManifest.xml"), DLC_MANIFEST).unwrap();
    fs::write(
        mount.join("Tracks").join("harbor.bin"),
        pseudo_random(20_000),
    )
    .unwrap();
    root
}

fn tree(root: &Path) -> Tree {
    fn walk(root: &Path, dir: &Path, out: &mut Tree) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path
                .strip_prefix(root)
                .unwrap()
                .components()
                .map(|c| c.as_os_str().to_str().unwrap())
                .collect::<Vec<_>>()
                .join("/");
            if path.is_dir() {
                out.insert(name, None);
                walk(root, &path, out);
            } else {
                out.insert(name, Some(fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = Tree::new();
    walk(root, root, &mut out);
    out
}

fn assert_same_tree(actual: &Tree, expected: &Tree) {
    assert_eq!(
        actual.keys().collect::<Vec<_>>(),
        expected.keys().collect::<Vec<_>>()
    );
    for (name, content) in expected {
        assert!(actual[name] == *content, "{name} differs");
    }
}

fn pack(dump: &Path, output: &Path) -> Vec<u8> {
    run_ok(&[&"x1z", &"compress", &dump, &output]);
    fs::read(output).unwrap()
}

fn extract_tree(container: &Path, out_dir: &Path) -> Tree {
    run_ok(&[&"x1z", &"extract", &container, &out_dir]);
    tree(out_dir)
}

fn le_u16(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(data[at..at + 2].try_into().unwrap())
}

fn le_u32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
}

fn le_u64(data: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(data[at..at + 8].try_into().unwrap())
}

/// Flips one byte halfway through the data region, which ends where the first
/// metadata section of the header's section table starts.
fn damage_data(container: &mut [u8]) {
    let sections = le_u32(container, 580) as usize;
    let data_end = (0..sections)
        .map(|i| le_u64(container, 584 + i * 48 + 8) as usize)
        .min()
        .unwrap();
    assert!(data_end > HEADER_SIZE + LEVEL_BIN_LEN / 2);
    container[(HEADER_SIZE + data_end) / 2] ^= 0xFF;
}

fn crc32c(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0x82F6_3B78 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

fn with_kind(container: &[u8], kind: u8) -> Vec<u8> {
    let mut out = container.to_vec();
    let footer = out.len() - HEADER_SIZE;
    for start in [0, footer] {
        let header = &mut out[start..start + HEADER_SIZE];
        assert_eq!(le_u32(header, 4092), crc32c(&header[..4092]));
        header[16] = kind;
        if kind == 2 {
            // REF_EXTENTS, which every update layer sets.
            header[28] |= 1;
        }
        let crc = crc32c(&header[..4092]);
        header[4092..].copy_from_slice(&crc.to_le_bytes());
    }
    out
}

#[test]
fn x1z_compress_names_output_after_folder_and_extract_restores_tree() {
    let dir = tempfile::tempdir().unwrap();
    let dump = base_dump(dir.path());

    run_ok(&[&"x1z", &"compress", &dump]);

    let container = dir.path().join(format!("{DUMP_NAME}.x1z"));
    assert!(container.is_file());
    let out = dir.path().join("out");
    assert_same_tree(&extract_tree(&container, &out), &tree(&dump));
}

#[test]
fn x1z_compress_writes_a_v1_1_base_header_and_stores_repeated_data_once() {
    let dir = tempfile::tempdir().unwrap();
    let dump = base_dump(dir.path());

    let data = pack(&dump, &dir.path().join("game.x1z"));

    assert_eq!(&data[..8], b"X1Z\0\r\n\x1a\n");
    assert_eq!(le_u16(&data, 8), 1);
    assert_eq!(le_u16(&data, 10), 1);
    assert_eq!(data[16], 1);
    let input_bytes: usize = tree(&dump).values().flatten().map(Vec::len).sum();
    assert!(data.len() < input_bytes);
    // level.bin does not compress, so a second stored copy would not fit.
    assert!(data.len() < LEVEL_BIN_LEN + 64 * 1024, "{}", data.len());
}

#[test]
fn x1z_compress_level_accepts_1_to_22_only() {
    let dir = tempfile::tempdir().unwrap();
    let dump = base_dump(dir.path());
    let source = tree(&dump);

    for level in ["1", "19"] {
        let container = dir.path().join(format!("level{level}.x1z"));
        run_ok(&[&"x1z", &"compress", &dump, &container, &"--level", &level]);
        let out = dir.path().join(format!("out{level}"));
        assert_same_tree(&extract_tree(&container, &out), &source);
    }

    for level in ["0", "23"] {
        let container = dir.path().join(format!("level{level}.x1z"));
        let output = run(&[&"x1z", &"compress", &dump, &container, &"--level", &level]);
        assert!(!output.status.success(), "{level}: {}", combined(&output));
        assert!(!container.exists(), "{level}");
    }
}

#[test]
fn x1z_dlc_dump_packs_as_dlc_and_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let dump = dlc_dump(dir.path());
    let container = dir.path().join("dlc.x1z");

    let data = pack(&dump, &container);

    assert_eq!(data[16], 3);
    run_ok(&[&"x1z", &"verify", &container]);
    let out = dir.path().join("out");
    assert_same_tree(&extract_tree(&container, &out), &tree(&dump));
}

#[test]
fn x1z_verify_passes_a_good_file_and_fails_damaged_or_truncated_ones() {
    let dir = tempfile::tempdir().unwrap();
    let container = dir.path().join("game.x1z");
    let data = pack(&base_dump(dir.path()), &container);

    run_ok(&[&"x1z", &"verify", &container]);

    let mut damaged = data.clone();
    damage_data(&mut damaged);
    let damaged_path = dir.path().join("damaged.x1z");
    fs::write(&damaged_path, damaged).unwrap();
    let output = run(&[&"x1z", &"verify", &damaged_path]);
    assert!(!output.status.success(), "{}", combined(&output));

    let short_path = dir.path().join("short.x1z");
    fs::write(&short_path, &data[..data.len() - 100]).unwrap();
    let output = run(&[&"x1z", &"verify", &short_path]);
    assert!(!output.status.success(), "{}", combined(&output));
}

#[test]
fn x1z_extract_of_a_damaged_file_leaves_no_wrong_file() {
    let dir = tempfile::tempdir().unwrap();
    let dump = base_dump(dir.path());
    let container = dir.path().join("game.x1z");
    let mut data = pack(&dump, &container);
    damage_data(&mut data);
    fs::write(&container, data).unwrap();

    let out = dir.path().join("out");
    let output = run(&[&"x1z", &"extract", &container, &out]);

    assert!(!output.status.success(), "{}", combined(&output));
    if out.exists() {
        let source = tree(&dump);
        for (name, content) in tree(&out) {
            assert!(
                source.get(&name) == Some(&content),
                "{name} does not match its source"
            );
        }
    }
}

#[test]
fn x1z_update_and_bundle_files_are_refused_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let data = pack(&base_dump(dir.path()), &dir.path().join("game.x1z"));

    for (kind, what) in [(2u8, "update"), (4u8, "bundle")] {
        let path = dir.path().join(format!("kind{kind}.x1z"));
        fs::write(&path, with_kind(&data, kind)).unwrap();
        let out = dir.path().join(format!("out{kind}"));
        let verify = run(&[&"x1z", &"verify", &path]);
        let extract = run(&[&"x1z", &"extract", &path, &out]);
        for output in [verify, extract] {
            assert!(!output.status.success(), "{}", combined(&output));
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains(what), "{stderr}");
            assert!(
                stderr.contains("not supported")
                    || stderr.contains("only base game and DLC files are supported"),
                "{stderr}"
            );
        }
    }
}

#[test]
fn x1z_info_json_reports_the_same_identity_for_file_and_dump_folder() {
    let dir = tempfile::tempdir().unwrap();
    let dump = base_dump(dir.path());
    let container = dir.path().join("game.x1z");
    let data = pack(&dump, &container);
    let source = tree(&dump);
    let files: Vec<&Vec<u8>> = source.values().flatten().collect();

    let info = |input: &Path| -> Value {
        let output = run_ok(&[&"info", &"--json", &input]);
        serde_json::from_slice(&output.stdout).expect("info json")
    };

    let file = info(&container);
    let folder = info(&dump);
    for json in [&file, &folder] {
        assert_eq!(json["kind"], "x1z", "{json}");
        assert_eq!(json["content"], "base", "{json}");
        assert_eq!(json["platform"], "Xbox One", "{json}");
        assert_eq!(json["display_name"], "Contoso Racer & Friends", "{json}");
        assert_eq!(json["identity_name"], "ContosoRacer", "{json}");
        assert_eq!(json["publisher"], "CN=Publisher", "{json}");
        assert_eq!(json["version"], "1.0.0.20", "{json}");
        assert_eq!(json["title_id"], "1A2B3C4D", "{json}");
        assert_eq!(
            json["package_full_name"], "ContosoRacer_1.0.0.20_x64__zjr0dfhgjwvde",
            "{json}"
        );
    }
    assert!(folder["container"].is_null(), "{folder}");
    assert_eq!(file["container"]["format_version"], "1.1", "{file}");
    assert_eq!(file["container"]["block_size"], 131_072, "{file}");
    assert_eq!(file["container"]["compressed_size"], data.len(), "{file}");
    assert_eq!(file["file_count"], files.len(), "{file}");
    let total: usize = files.iter().map(|f| f.len()).sum();
    assert_eq!(file["total_file_bytes"], total, "{file}");

    let output = run_ok(&[&"x1z", &"info", &container, &"--json"]);
    let family: Value = serde_json::from_slice(&output.stdout).expect("x1z info json");
    assert_eq!(family["kind"], "x1z", "{family}");
    assert_eq!(family["title_id"], "1A2B3C4D", "{family}");
}

#[test]
fn x1z_compress_of_a_folder_without_a_manifest_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("loose_files");
    fs::create_dir_all(folder.join("Mount")).unwrap();
    fs::write(folder.join("Mount").join("Racer.exe"), b"MZ").unwrap();
    let before = tree(dir.path());

    let output = run(&[&"x1z", &"compress", &folder]);

    assert!(!output.status.success(), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("loose_files"), "{text}");
    assert_same_tree(&tree(dir.path()), &before);
}

#[test]
fn x1z_compress_refuses_an_existing_output_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let dump = base_dump(dir.path());
    run_ok(&[&"x1z", &"compress", &dump]);
    let container = dir.path().join(format!("{DUMP_NAME}.x1z"));
    fs::write(&container, b"original contents").unwrap();

    let output = run(&[&"x1z", &"compress", &dump]);

    assert!(!output.status.success(), "{}", combined(&output));
    assert_eq!(fs::read(&container).unwrap(), b"original contents");
}

#[test]
fn x1z_compress_dry_run_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let dump = base_dump(dir.path());
    let before = tree(dir.path());

    run_ok(&[&"--dry-run", &"x1z", &"compress", &dump]);

    assert_same_tree(&tree(dir.path()), &before);
}

#[test]
fn x1z_compress_delete_source_removes_the_dump_only_after_success() {
    let dir = tempfile::tempdir().unwrap();
    let dump = base_dump(dir.path());
    let source = tree(&dump);
    let blocked = dir.path().join("blocked.x1z");
    fs::write(&blocked, b"original contents").unwrap();
    let output = run(&[
        &"x1z",
        &"compress",
        &dump,
        &blocked,
        &"--delete-source",
        &"--verify-after",
    ]);
    assert!(!output.status.success(), "{}", combined(&output));
    assert_same_tree(&tree(&dump), &source);

    let container = dir.path().join("game.x1z");
    run_ok(&[
        &"x1z",
        &"compress",
        &dump,
        &container,
        &"--delete-source",
        &"--verify-after",
    ]);

    assert!(!dump.exists());
    run_ok(&[&"x1z", &"verify", &container]);
    let out = dir.path().join("out");
    assert_same_tree(&extract_tree(&container, &out), &source);
}
