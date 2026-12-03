//! Synthetic RAW dumps for the pack tests.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::nintendo::nx::models::npdm::tests::npdm;
use crate::nintendo::nx::test_fixtures::noise;

/// Writes `data` to `root/rel`, creating parent folders.
pub fn put(root: &Path, rel: &str, data: &[u8]) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

/// An NSO with three raw 0x20-byte segments whose build ID is 32 `seed`
/// bytes.
pub fn nso(seed: u8) -> Vec<u8> {
    let mut nso = vec![0u8; 0x100];
    nso[..4].copy_from_slice(b"NSO0");
    for i in 0..3u32 {
        let at = 0x10 + i as usize * 0x10;
        nso[at..at + 4].copy_from_slice(&(0x100 + i * 0x20).to_le_bytes());
        nso[at + 4..at + 8].copy_from_slice(&(i * 0x1000).to_le_bytes());
        nso[at + 8..at + 12].copy_from_slice(&0x20u32.to_le_bytes());
        let at = 0x60 + i as usize * 4;
        nso[at..at + 4].copy_from_slice(&0x20u32.to_le_bytes());
    }
    nso[0x40..0x60].fill(seed);
    nso.extend(noise(0x60, u32::from(seed)));
    nso
}

/// A NACP whose first language (American English) names `name`.
pub fn nacp(name: &str) -> Vec<u8> {
    let mut nacp = vec![0u8; 0x4000];
    nacp[..name.len()].copy_from_slice(name.as_bytes());
    nacp[0x200..0x204].copy_from_slice(b"Test");
    nacp[0x3060..0x3065].copy_from_slice(b"1.0.0");
    nacp
}

/// Bytes with a JPEG magic.
pub fn icon() -> Vec<u8> {
    let mut icon = vec![0xFF, 0xD8, 0xFF, 0xE0];
    icon.extend(noise(0x100, 9));
    icon
}

fn program(root: &Path, dir: &str, magic: usize, id: u64, seed: u32) {
    put(root, &format!("{dir}/exefs/main"), &nso(seed as u8));
    put(root, &format!("{dir}/exefs/main.npdm"), &npdm(magic, id));
    put(root, &format!("{dir}/exefs/sdk"), &nso(seed as u8 + 1));
    put(root, &format!("{dir}/romfs/shared.bin"), &noise(0x2000, 1));
    put(
        root,
        &format!("{dir}/romfs/unique.bin"),
        &noise(0x1800, seed),
    );
    put(
        root,
        &format!("{dir}/romfs/deep/er/zeros.bin"),
        &[0; 0x8000],
    );
    put(root, &format!("{dir}/romfs/empty.txt"), &[]);
}

/// A RAW dump: base (with NACP, icon and a data file), update 65536 and
/// one add-on, with ACID magic `magic` and main program `id`. `edition`
/// adds `program1` to the base and the update.
pub fn dump(root: &Path, magic: usize, id: u64, edition: bool) {
    program(root, "base", magic, id, 0x42);
    put(root, "base/data/extra.bin", &noise(0x500, 7));
    put(root, "base/control.nacp", &nacp("Test Game"));
    put(root, "base/icon_AmericanEnglish.dat", &icon());
    program(root, "updates/65536", magic, id, 0x43);
    put(root, "updates/65536/control.nacp", &nacp("Test Game v2"));
    if edition {
        program(root, "base/program1", magic, id | 1, 0x50);
        program(root, "updates/65536/program1", magic, id | 1, 0x51);
    }
    let dlc = format!("dlc/{:016x}/0", id + 0x1001);
    put(root, &format!("{dlc}/romfs/item.bin"), &noise(0x900, 60));
    put(
        root,
        &format!("{dlc}/romfs/data/level.dat"),
        &noise(0x40, 61),
    );
}

/// Every file under `root` by `/`-joined relative path.
pub fn files(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let rel = path.strip_prefix(root).unwrap().to_string_lossy();
                out.insert(rel.replace('\\', "/"), fs::read(&path).unwrap());
            }
        }
    }
    out
}
