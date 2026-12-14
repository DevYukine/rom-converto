//! `rom-converto nx info` and `nx2 info` against synthetic Switch inputs.
//! Every NCA is plaintext, so no real keys or ROMs are involved.

mod common;

use std::fs;
use std::path::Path;

use common::nx::*;
use serde_json::Value;

const SYSTEM_UPDATE: u64 = 0x0100_0000_0000_0816;
const SYSTEM_VERSION: u64 = 0x0100_0000_0000_0809;

/// A firmware dump in `dir`: the SystemUpdate meta and the SystemVersion
/// data title whose RomFS `file` says 23.0.1.
fn write_firmware(dir: &Path) {
    let mut sysver = vec![0u8; 0x100];
    sysver[..3].copy_from_slice(&[23, 0, 1]);
    sysver[0x68..0x6E].copy_from_slice(b"23.0.1");
    let image = romfs(&[("file".into(), sysver)]).0;
    let data = nca(NCA_DATA, SYSTEM_VERSION, &[romfs_section(&image)]);
    let meta = nca(NCA_META, SYSTEM_UPDATE, &[pfs0_section(&[])]);
    fs::create_dir_all(dir).expect("create firmware folder");
    fs::write(dir.join(format!("{}.cnmt.nca", "22".repeat(16))), meta).expect("write meta");
    fs::write(dir.join(format!("{}.nca", "99".repeat(16))), data).expect("write data");
}

fn info_json(family: &str, input: &Path, env: &Env) -> Value {
    let output = run(&[&family, &"info", &input, &"--json", &"--keys", &env.keys]);
    assert_ok(&output);
    serde_json::from_slice(&output.stdout).expect("info json")
}

#[test]
fn nx_and_nx2_info_read_a_firmware_folder() {
    let env = Env::new();
    let firmware = env.dir.path().join("Firmware 23.0.1");
    write_firmware(&firmware);

    for family in ["nx", "nx2"] {
        let json = info_json(family, &firmware, &env);
        assert_eq!(json["kind"], "nx_firmware", "{family}: {json}");
        assert_eq!(json["version"], "23.0.1", "{family}: {json}");
    }
}

#[test]
fn nx_info_refuses_another_console() {
    let env = Env::new();
    let rom = env.dir.path().join("game.nes");
    let mut bytes = b"NES\x1a\x01\x00".to_vec();
    bytes.resize(16 + 0x4000, 0);
    fs::write(&rom, bytes).expect("write rom");
    assert_ok(&run(&[&"info", &rom]));

    for family in ["nx", "nx2"] {
        let output = run(&[&family, &"info", &rom]);
        assert_failed(&output);
        assert!(
            combined(&output).contains("not a Switch"),
            "{family}: {}",
            combined(&output)
        );
    }
}

#[test]
fn nx_and_nx2_info_read_a_raw_dump() {
    let env = Env::new();
    for (family, platform, label) in [
        ("nx", Platform::Switch1, "Switch 1"),
        ("nx2", Platform::Switch2, "Switch 2"),
    ] {
        let dump = env.dir.path().join(family);
        write_dump(&dump, platform, false);

        let json = info_json(family, &dump, &env);
        assert_eq!(json["kind"], "nx_raw", "{family}: {json}");
        assert_eq!(json["platform"], label, "{family}: {json}");
        let base = &json["packages"][0];
        assert_eq!(base["name"], "Test Game", "{family}: {json}");
        assert_eq!(
            base["program_id"],
            format!("{:016X}", platform.program_id()),
            "{family}: {json}"
        );

        let output = run(&[&"info", &dump]);
        assert_ok(&output);
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains("RAW dump folder"), "{text}");
        assert!(!text.contains("Codecs"), "{text}");
    }
}
