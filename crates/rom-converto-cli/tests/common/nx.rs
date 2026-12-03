//! Synthetic Switch fixtures shared by the `nx` and `nx2` integration tests.
//! Every NCA is stored plaintext (zeroed header padding at 0x340), so no
//! real keys are needed.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub const APP_ID: u64 = 0x0100_AAAA_0001_0000;
pub const PATCH_ID: u64 = APP_ID | 0x800;
pub const DLC_ID: u64 = 0x0100_AAAA_0001_1001;
pub const APP: &str = "0100AAAA00010000";
pub const DLC: &str = "0100AAAA00011001";
pub const V1: u32 = 65536;
pub const V2: u32 = 131072;

pub const NCA_PROGRAM: u8 = 0;
pub const NCA_META: u8 = 1;
pub const NCA_DATA: u8 = 4;
pub const CNMT_APPLICATION: u8 = 0x80;
pub const CNMT_PATCH: u8 = 0x81;
pub const CNMT_ADD_ON_CONTENT: u8 = 0x82;
pub const CNMT_PROGRAM: u8 = 1;
pub const CNMT_DATA: u8 = 2;
pub const FS_ROMFS: u8 = 0;
pub const FS_PARTITION: u8 = 1;
pub const HASH_SHA256: u8 = 2;
pub const HASH_IVFC: u8 = 3;
pub const ENC_AES_CTR: u8 = 3;
pub const ENC_AES_CTR_EX: u8 = 4;
/// Section offset of the IVFC data level (the RomFS image).
pub const DATA_LEVEL: u64 = 0x4000;
pub const EMPTY: u32 = u32::MAX;

pub type Entry = (String, Vec<u8>);
pub type FsHeader = [u8; 0x200];

pub fn bin() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rom-converto"));
    cmd.env("ROM_CONVERTO_NO_UPDATE_CHECK", "1");
    cmd
}

pub fn combined(output: &Output) -> String {
    let mut s = String::from_utf8_lossy(&output.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&output.stderr));
    s
}

pub fn put_u32(buf: &mut [u8], at: usize, v: u32) {
    buf[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

pub fn put_u64(buf: &mut [u8], at: usize, v: u64) {
    buf[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

pub fn pad_to(buf: &mut Vec<u8>, align: usize) {
    buf.resize(buf.len().next_multiple_of(align), 0);
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Deterministic xorshift bytes, so a read from a wrong offset never
/// matches by accident.
pub fn noise(len: usize, seed: u32) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

pub fn pfs0(files: &[Entry]) -> Vec<u8> {
    let mut entries = Vec::new();
    let mut strings = Vec::new();
    let mut data_offset = 0u64;
    for (name, data) in files {
        entries.extend_from_slice(&data_offset.to_le_bytes());
        entries.extend_from_slice(&(data.len() as u64).to_le_bytes());
        entries.extend_from_slice(&(strings.len() as u32).to_le_bytes());
        entries.extend_from_slice(&0u32.to_le_bytes());
        strings.extend_from_slice(name.as_bytes());
        strings.push(0);
        data_offset += data.len() as u64;
    }
    pad_to(&mut strings, 0x10);
    let mut out = b"PFS0".to_vec();
    out.extend_from_slice(&(files.len() as u32).to_le_bytes());
    out.extend_from_slice(&(strings.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&entries);
    out.extend_from_slice(&strings);
    for (_, data) in files {
        out.extend_from_slice(data);
    }
    out
}

/// RomFS image of `files` (`/`-separated paths, file data laid out in
/// list order). Returns the image and each file's data offset in it.
pub fn romfs(files: &[Entry]) -> (Vec<u8>, Vec<u64>) {
    struct Dir {
        name: String,
        parent: usize,
        dirs: Vec<usize>,
        files: Vec<usize>,
    }
    let mut dirs = vec![Dir {
        name: String::new(),
        parent: 0,
        dirs: Vec::new(),
        files: Vec::new(),
    }];
    let mut file_dirs = Vec::new();
    let mut file_names = Vec::new();
    for (path, _) in files {
        let mut parts: Vec<&str> = path.split('/').collect();
        let name = parts.pop().expect("split yields a file name");
        let mut cur = 0;
        for part in parts {
            let found = dirs[cur]
                .dirs
                .iter()
                .copied()
                .find(|&d| dirs[d].name == part);
            cur = found.unwrap_or_else(|| {
                dirs.push(Dir {
                    name: part.into(),
                    parent: cur,
                    dirs: Vec::new(),
                    files: Vec::new(),
                });
                let id = dirs.len() - 1;
                dirs[cur].dirs.push(id);
                id
            });
        }
        dirs[cur].files.push(file_names.len());
        file_dirs.push(cur);
        file_names.push(name);
    }

    let mut dir_offs = Vec::new();
    let mut at = 0;
    for d in &dirs {
        dir_offs.push(at as u32);
        at += 0x18 + d.name.len().next_multiple_of(4);
    }
    let mut file_offs = Vec::new();
    at = 0;
    for name in &file_names {
        file_offs.push(at as u32);
        at += 0x20 + name.len().next_multiple_of(4);
    }
    let next = |list: &[usize], item: usize, offs: &[u32]| {
        list.iter()
            .position(|&x| x == item)
            .and_then(|p| list.get(p + 1))
            .map_or(EMPTY, |&x| offs[x])
    };

    // One hash bucket per table: every entry chains from offset 0
    // through hash_next in table order.
    let mut dir_table = Vec::new();
    for (i, d) in dirs.iter().enumerate() {
        for v in [
            dir_offs[d.parent],
            next(&dirs[d.parent].dirs, i, &dir_offs),
            d.dirs.first().map_or(EMPTY, |&c| dir_offs[c]),
            d.files.first().map_or(EMPTY, |&f| file_offs[f]),
            dir_offs.get(i + 1).copied().unwrap_or(EMPTY),
            d.name.len() as u32,
        ] {
            dir_table.extend_from_slice(&v.to_le_bytes());
        }
        dir_table.extend_from_slice(d.name.as_bytes());
        pad_to(&mut dir_table, 4);
    }

    let mut data = Vec::new();
    let mut data_offs = Vec::new();
    for (_, bytes) in files {
        pad_to(&mut data, 0x10);
        data_offs.push(data.len() as u64);
        data.extend_from_slice(bytes);
    }
    let mut file_table = Vec::new();
    for (i, name) in file_names.iter().enumerate() {
        let parent = file_dirs[i];
        file_table.extend_from_slice(&dir_offs[parent].to_le_bytes());
        file_table.extend_from_slice(&next(&dirs[parent].files, i, &file_offs).to_le_bytes());
        file_table.extend_from_slice(&data_offs[i].to_le_bytes());
        file_table.extend_from_slice(&(files[i].1.len() as u64).to_le_bytes());
        let hash_next = file_offs.get(i + 1).copied().unwrap_or(EMPTY);
        file_table.extend_from_slice(&hash_next.to_le_bytes());
        file_table.extend_from_slice(&(name.len() as u32).to_le_bytes());
        file_table.extend_from_slice(name.as_bytes());
        pad_to(&mut file_table, 4);
    }

    const FILE_DATA: u64 = 0x200;
    let mut image = vec![0u8; FILE_DATA as usize];
    image.extend_from_slice(&data);
    pad_to(&mut image, 4);
    let mut append = |bytes: &[u8]| {
        let off = image.len() as u64;
        image.extend_from_slice(bytes);
        [off, bytes.len() as u64]
    };
    let dir_hash = append(&0u32.to_le_bytes());
    let dir_meta = append(&dir_table);
    let file_hash = append(&0u32.to_le_bytes());
    let file_meta = append(&file_table);
    let header = [
        0x50,
        dir_hash[0],
        dir_hash[1],
        dir_meta[0],
        dir_meta[1],
        file_hash[0],
        file_hash[1],
        file_meta[0],
        file_meta[1],
        FILE_DATA,
    ];
    for (i, v) in header.into_iter().enumerate() {
        put_u64(&mut image, i * 8, v);
    }
    (image, data_offs.iter().map(|o| FILE_DATA + o).collect())
}

pub fn fs_header(fs_type: u8, hash_type: u8) -> FsHeader {
    let mut fs = [0u8; 0x200];
    fs[0] = 2;
    fs[2] = fs_type;
    fs[3] = hash_type;
    fs[4] = ENC_AES_CTR;
    fs
}

/// PFS0 section behind a HierarchicalSha256 hash table (ExeFS and meta NCAs).
pub fn pfs0_section(files: &[Entry]) -> (Vec<u8>, FsHeader) {
    let pfs0 = pfs0(files);
    let mut data = vec![0u8; 0x200];
    data.extend_from_slice(&pfs0);
    pad_to(&mut data, 0x200);
    let mut fs = fs_header(FS_PARTITION, HASH_SHA256);
    put_u32(&mut fs, 0x28, 0x1000);
    put_u32(&mut fs, 0x2C, 2);
    put_u64(&mut fs, 0x38, 0x20);
    put_u64(&mut fs, 0x40, 0x200);
    put_u64(&mut fs, 0x48, pfs0.len() as u64);
    (data, fs)
}

/// RomFS section with IVFC levels 0..4 as (unchecked) hash levels and
/// level 5 holding `image` at [`DATA_LEVEL`].
pub fn romfs_section(image: &[u8]) -> (Vec<u8>, FsHeader) {
    let mut data = vec![0u8; DATA_LEVEL as usize];
    data.extend_from_slice(image);
    pad_to(&mut data, 0x200);
    let mut fs = fs_header(FS_ROMFS, HASH_IVFC);
    fs[8..12].copy_from_slice(b"IVFC");
    put_u32(&mut fs, 0x0C, 0x2_0000);
    put_u32(&mut fs, 0x10, 0x20);
    put_u32(&mut fs, 0x14, 7);
    for level in 0..6 {
        let at = 0x18 + level * 0x18;
        let (offset, size) = if level == 5 {
            (DATA_LEVEL, image.len() as u64)
        } else {
            (level as u64 * 0x200, 0x20)
        };
        put_u64(&mut fs, at, offset);
        put_u64(&mut fs, at + 8, size);
        put_u32(&mut fs, at + 0x10, 0xE);
    }
    (data, fs)
}

/// Bucket tree table with one entry set: the L1 node, then the entry-set node.
pub fn bucket_tree(entries: &[u8], count: u32, end: u64) -> Vec<u8> {
    let mut table = vec![0u8; 0x8000];
    put_u32(&mut table, 4, 1);
    put_u64(&mut table, 8, end);
    put_u32(&mut table, 0x4004, count);
    put_u64(&mut table, 0x4008, end);
    table[0x4010..0x4010 + entries.len()].copy_from_slice(entries);
    table
}

/// Writes a PatchInfo table slot: offset, size, then its `BKTR` header.
pub fn put_table(fs: &mut FsHeader, at: usize, offset: u64, size: u64, entry_count: u32) {
    put_u64(fs, at, offset);
    put_u64(fs, at + 8, size);
    fs[at + 0x10..at + 0x14].copy_from_slice(b"BKTR");
    put_u32(fs, at + 0x14, 1);
    put_u32(fs, at + 0x18, entry_count);
}

/// Plaintext NCA3: the key area and the padding at 0x340 stay zero.
pub fn nca(content_type: u8, title_id: u64, sections: &[(Vec<u8>, FsHeader)]) -> Vec<u8> {
    let mut nca = vec![0u8; 0x4000];
    for (i, (data, fs)) in sections.iter().enumerate() {
        let start = nca.len() as u32 / 0x200;
        nca.extend_from_slice(data);
        pad_to(&mut nca, 0x200);
        let end = nca.len() as u32 / 0x200;
        put_u32(&mut nca, 0x240 + i * 0x10, start);
        put_u32(&mut nca, 0x244 + i * 0x10, end);
        nca[0x400 + i * 0x200..][..0x200].copy_from_slice(fs);
    }
    nca[0x200..0x204].copy_from_slice(b"NCA3");
    nca[0x205] = content_type;
    let size = nca.len() as u64;
    put_u64(&mut nca, 0x208, size);
    put_u64(&mut nca, 0x210, title_id);
    nca
}

/// NSP members of one title: its meta NCA, whose CNMT lists `content`,
/// and `content` itself. `seed` keeps content ids unique per title.
pub fn title(meta_type: u8, title_id: u64, version: u32, content: Vec<u8>, seed: u8) -> Vec<Entry> {
    let content_id = [seed; 16];
    let meta_id = [seed + 0x80; 16];
    // Patch and AddOnContent extended headers start with the base
    // application id, an Application's with its patch id.
    let (link, ext_len, record_type) = match meta_type {
        CNMT_APPLICATION => (PATCH_ID, 0x10, CNMT_PROGRAM),
        CNMT_PATCH => (APP_ID, 0x18, CNMT_PROGRAM),
        _ => (APP_ID, 0x10, CNMT_DATA),
    };
    let mut cnmt = Vec::new();
    cnmt.extend_from_slice(&title_id.to_le_bytes());
    cnmt.extend_from_slice(&version.to_le_bytes());
    cnmt.extend_from_slice(&[meta_type, 0]);
    cnmt.extend_from_slice(&(ext_len as u16).to_le_bytes());
    cnmt.extend_from_slice(&1u16.to_le_bytes());
    cnmt.resize(0x20, 0);
    cnmt.extend_from_slice(&link.to_le_bytes());
    cnmt.resize(0x20 + ext_len, 0);
    cnmt.extend_from_slice(&[0u8; 0x20]);
    cnmt.extend_from_slice(&content_id);
    cnmt.extend_from_slice(&(content.len() as u64).to_le_bytes()[..6]);
    cnmt.extend_from_slice(&[record_type, 0]);
    let meta = nca(
        NCA_META,
        title_id,
        &[pfs0_section(&[(format!("{title_id:016x}.cnmt"), cnmt)])],
    );
    vec![
        (format!("{}.cnmt.nca", hex(&meta_id)), meta),
        (format!("{}.nca", hex(&content_id)), content),
    ]
}

pub fn base_exefs() -> Vec<Entry> {
    vec![
        ("main".into(), noise(0x400, 10)),
        ("main.npdm".into(), noise(0x80, 11)),
    ]
}

pub fn base_romfs() -> Vec<Entry> {
    vec![
        ("a.bin".into(), noise(0x3000, 1)),
        ("dir/sub/b.txt".into(), b"base text\n".to_vec()),
        ("dir/c.dat".into(), noise(0x1234, 2)),
    ]
}

pub fn base_title(romfs_files: &[Entry]) -> Vec<Entry> {
    let (image, _) = romfs(romfs_files);
    let program = nca(
        NCA_PROGRAM,
        APP_ID,
        &[pfs0_section(&base_exefs()), romfs_section(&image)],
    );
    title(CNMT_APPLICATION, APP_ID, 0, program, 1)
}

pub fn update_exefs(version: u32) -> Vec<Entry> {
    let n = version >> 16;
    vec![
        ("main".into(), noise(0x500, 20 + n)),
        ("main.npdm".into(), noise(0x90, 30 + n)),
    ]
}

/// The RomFS a patch of `version` produces: `dir/c.dat` changed, `a.bin`
/// and `dir/sub/b.txt` unchanged, `new/d.bin` added. The changed file
/// comes first so `a.bin` sits at a different offset than in the base.
pub fn patched_romfs(version: u32) -> Vec<Entry> {
    let n = version >> 16;
    let base = base_romfs();
    vec![
        ("dir/c.dat".into(), noise(0x1500, 40 + n)),
        base[0].clone(),
        base[1].clone(),
        ("new/d.bin".into(), noise(0x800, 50 + n)),
    ]
}

/// Patch RomFS section: [patch data][indirect table][AesCtrEx table], its
/// IVFC levels describing the patched virtual space. The virtual range
/// of `a.bin` maps to the base RomFS section (storage 0) and is left out
/// of the patch data; everything else comes from the patch data
/// (storage 1).
pub fn patch_romfs_section(version: u32) -> (Vec<u8>, FsHeader) {
    let base_a = DATA_LEVEL + romfs(&base_romfs()).1[0];
    let (image, offsets) = romfs(&patched_romfs(version));
    let (virtual_section, mut fs) = romfs_section(&image);
    let start = DATA_LEVEL + offsets[1];
    let end = start + base_romfs()[0].1.len() as u64;

    let mut indirect = Vec::new();
    for (virt, phys, storage) in [(0, 0, 1u32), (start, base_a, 0), (end, start, 1)] {
        indirect.extend_from_slice(&virt.to_le_bytes());
        indirect.extend_from_slice(&phys.to_le_bytes());
        indirect.extend_from_slice(&storage.to_le_bytes());
    }
    let mut section = virtual_section[..start as usize].to_vec();
    section.extend_from_slice(&virtual_section[end as usize..]);
    pad_to(&mut section, 0x200);
    let indirect_offset = section.len() as u64;
    section.extend(bucket_tree(&indirect, 3, virtual_section.len() as u64));
    let aes_ctr_ex_offset = section.len() as u64;
    let mut aes_ctr_ex = [0u8; 0x10];
    put_u32(&mut aes_ctr_ex, 0x0C, 1);
    section.extend(bucket_tree(&aes_ctr_ex, 1, aes_ctr_ex_offset));

    fs[4] = ENC_AES_CTR_EX;
    put_table(&mut fs, 0x100, indirect_offset, 0x8000, 3);
    put_table(&mut fs, 0x120, aes_ctr_ex_offset, 0x8000, 1);
    (section, fs)
}

pub fn update_title(version: u32) -> Vec<Entry> {
    let program = nca(
        NCA_PROGRAM,
        PATCH_ID,
        &[
            pfs0_section(&update_exefs(version)),
            patch_romfs_section(version),
        ],
    );
    title(
        CNMT_PATCH,
        PATCH_ID,
        version,
        program,
        0x10 + (version >> 16) as u8,
    )
}

pub fn dlc_romfs() -> Vec<Entry> {
    vec![
        ("item.bin".into(), noise(0x900, 60)),
        ("data/level.dat".into(), noise(0x40, 61)),
    ]
}

pub fn dlc_title() -> Vec<Entry> {
    let (image, _) = romfs(&dlc_romfs());
    let data = nca(NCA_DATA, DLC_ID, &[romfs_section(&image)]);
    title(CNMT_ADD_ON_CONTENT, DLC_ID, 0, data, 4)
}

/// Every file under `root`, keyed by its `/`-separated relative path.
pub fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let rel = path.strip_prefix(root).expect("path under root");
                let rel = rel.to_string_lossy().replace('\\', "/");
                files.insert(rel, fs::read(&path).expect("read output file"));
            }
        }
    }
    files
}

pub fn names(dir: &Path) -> BTreeSet<String> {
    fs::read_dir(dir)
        .expect("read dir")
        .map(|e| {
            e.expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

pub fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}

/// The tree `<title>/<part>/<path>` expected under the output dir.
pub fn expected(parts: &[(&str, &str, Vec<Entry>)]) -> BTreeMap<String, Vec<u8>> {
    parts
        .iter()
        .flat_map(|(title, part, files)| {
            files
                .iter()
                .map(move |(path, data)| (format!("{title}/{part}/{path}"), data.clone()))
        })
        .collect()
}

pub struct Env {
    pub dir: tempfile::TempDir,
    pub keys: PathBuf,
    pub out: PathBuf,
}

impl Env {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let keys = dir.path().join("prod.keys");
        fs::write(&keys, format!("header_key = {}\n", "00".repeat(32))).expect("write keys");
        let out = dir.path().join("out");
        Self { dir, keys, out }
    }

    pub fn input(&self, name: &str, members: Vec<Entry>) -> PathBuf {
        let path = self.dir.path().join(name);
        fs::write(&path, pfs0(&members)).expect("write input");
        path
    }

    /// A gamecard image whose secure partition holds `members`.
    pub fn xci(&self, name: &str, members: Vec<Entry>) -> PathBuf {
        let path = self.dir.path().join(name);
        fs::write(&path, xci(&members)).expect("write input");
        path
    }

    pub fn extract(&self, inputs: &[&Path], flags: &[&str]) -> Output {
        self.extract_to(&self.out, inputs, flags)
    }

    pub fn extract_to(&self, out: &Path, inputs: &[&Path], flags: &[&str]) -> Output {
        bin()
            .current_dir(self.dir.path())
            .args(["nx", "extract"])
            .args(inputs)
            .arg("--output-dir")
            .arg(out)
            .arg("--keys")
            .arg(&self.keys)
            .args(flags)
            .output()
            .expect("run rom-converto")
    }
}

pub fn run(args: &[&dyn AsRef<OsStr>]) -> Output {
    bin()
        .args(args.iter().map(|a| AsRef::<OsStr>::as_ref(*a)))
        .output()
        .expect("run rom-converto")
}

/// Byte offset of the first stored data in a `.nup` or `.nx` file.
pub fn data_start(file: &Path, format: &str) -> usize {
    match format {
        "nup" => {
            let bytes = fs::read(file).expect("read archive");
            u64::from_le_bytes(bytes[0x38..0x40].try_into().unwrap()) as usize
        }
        _ => 8192,
    }
}

pub fn flip_byte(path: &Path, offset: usize) {
    let mut bytes = fs::read(path).expect("read file");
    bytes[offset] ^= 0xFF;
    fs::write(path, bytes).expect("write file");
}

/// True when nothing was written under `dir` (a missing dir counts).
pub fn untouched(dir: &Path) -> bool {
    fs::read_dir(dir).map_or(true, |mut entries| entries.next().is_none())
}

/// HFS0 partition: header padded to a media unit, files in list order,
/// the whole padded to a media unit. Hashes stay zero.
pub fn hfs0(files: &[Entry]) -> Vec<u8> {
    let mut entries = Vec::new();
    let mut strings = Vec::new();
    let mut data_offset = 0u64;
    for (name, data) in files {
        entries.extend_from_slice(&data_offset.to_le_bytes());
        entries.extend_from_slice(&(data.len() as u64).to_le_bytes());
        entries.extend_from_slice(&(strings.len() as u32).to_le_bytes());
        entries.extend_from_slice(&0x200u32.to_le_bytes());
        entries.extend_from_slice(&[0u8; 8 + 32]);
        strings.extend_from_slice(name.as_bytes());
        strings.push(0);
        data_offset += data.len() as u64;
    }
    strings.resize(
        (0x10 + entries.len() + strings.len()).next_multiple_of(0x200) - 0x10 - entries.len(),
        0,
    );
    let mut out = b"HFS0".to_vec();
    out.extend_from_slice(&(files.len() as u32).to_le_bytes());
    out.extend_from_slice(&(strings.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&entries);
    out.extend_from_slice(&strings);
    for (_, data) in files {
        out.extend_from_slice(data);
    }
    pad_to(&mut out, 0x200);
    out
}

/// Gamecard image: 0xF000 prefix, then a root HFS0 of update, normal and
/// secure partitions, with `secure` holding the NCAs.
pub fn xci(secure: &[Entry]) -> Vec<u8> {
    let root = hfs0(&[
        ("update".into(), hfs0(&[])),
        ("normal".into(), hfs0(&[])),
        ("secure".into(), hfs0(secure)),
    ]);
    let mut out = vec![0u8; 0xF000];
    out[0x100..0x104].copy_from_slice(b"HEAD");
    put_u64(&mut out, 0x130, 0xF000);
    out.extend_from_slice(&root);
    out
}

#[derive(Clone, Copy)]
pub enum Platform {
    Switch1,
    Switch2,
}

impl Platform {
    pub fn program_id(self) -> u64 {
        match self {
            Platform::Switch1 => APP_ID,
            Platform::Switch2 => 0x0400_AAAA_0001_0000,
        }
    }

    /// Offset of the `ACID` magic inside the ACID block.
    fn acid_magic(self) -> usize {
        match self {
            Platform::Switch1 => 0x200,
            Platform::Switch2 => 0x300,
        }
    }
}

/// A main.npdm that passes the reference `validate_npdm` for `platform`.
pub fn npdm(platform: Platform, program_id: u64) -> Vec<u8> {
    const ACI: usize = 0x80;
    const ACID: usize = 0xE0;
    let magic = platform.acid_magic();
    let acid_len = magic + 0x40 + 0x2C;
    let mut npdm = vec![0u8; ACID + acid_len];
    npdm[..4].copy_from_slice(b"META");
    npdm[0x0C] = 0x03;
    npdm[0x0E] = 0x2C;
    put_u32(&mut npdm, 0x1C, 0x10_0000);
    put_u32(&mut npdm, 0x70, ACI as u32);
    put_u32(&mut npdm, 0x74, (ACID - ACI) as u32);
    put_u32(&mut npdm, 0x78, ACID as u32);
    put_u32(&mut npdm, 0x7C, acid_len as u32);

    npdm[ACI..ACI + 4].copy_from_slice(b"ACI0");
    put_u64(&mut npdm, ACI + 0x10, program_id);
    put_u32(&mut npdm, ACI + 0x20, 0x40);
    put_u32(&mut npdm, ACI + 0x24, 0x1C);
    npdm[ACI + 0x40] = 1;

    let acid = ACID + magic;
    npdm[acid..acid + 4].copy_from_slice(b"ACID");
    put_u32(&mut npdm, acid + 4, (acid_len - magic / 2) as u32);
    put_u64(&mut npdm, acid + 0x18, u64::MAX);
    put_u32(&mut npdm, acid + 0x20, 0x40);
    put_u32(&mut npdm, acid + 0x24, 0x2C);
    npdm[acid + 0x40] = 1;
    npdm
}

/// A minimal NSO0 with three raw segments and a build id at 0x40..0x60.
pub fn nso(seed: u32) -> Vec<u8> {
    let mut nso = vec![0u8; 0x100];
    nso[..4].copy_from_slice(b"NSO0");
    for i in 0..3 {
        put_u32(&mut nso, 0x10 + i * 0x10, 0x100 + i as u32 * 0x20);
        put_u32(&mut nso, 0x14 + i * 0x10, i as u32 * 0x1000);
        put_u32(&mut nso, 0x18 + i * 0x10, 0x20);
        put_u32(&mut nso, 0x60 + i * 4, 0x20);
    }
    nso[0x40..0x60].copy_from_slice(&noise(0x20, seed));
    nso.extend(noise(0x60, seed + 1));
    nso
}

pub fn exefs(platform: Platform, program_id: u64, seed: u32) -> Vec<Entry> {
    vec![
        ("main".into(), nso(seed)),
        ("main.npdm".into(), npdm(platform, program_id)),
        ("rtld".into(), noise(0x300, seed + 2)),
        ("sdk".into(), noise(0x200, seed + 3)),
        ("subsdk0".into(), noise(0x400, seed + 4)),
    ]
}

/// RomFS files of a RAW package: one file shared by every package (so an
/// archive can dedupe it), one unique, one that compresses, one empty.
pub fn raw_romfs(seed: u32) -> Vec<Entry> {
    vec![
        ("shared.bin".into(), noise(0x2000, 1)),
        ("unique.bin".into(), noise(0x1800, seed)),
        ("deep/er/zeros.bin".into(), vec![0; 0x8000]),
        ("empty.txt".into(), Vec::new()),
    ]
}

/// A 0x4000-byte control.nacp with a title name and publisher in its
/// first language entry.
pub fn nacp(name: &str) -> Vec<u8> {
    let mut nacp = vec![0u8; 0x4000];
    nacp[..name.len()].copy_from_slice(name.as_bytes());
    nacp[0x200..0x200 + 4].copy_from_slice(b"Test");
    nacp
}

pub fn write_entries(root: &Path, files: &[Entry]) {
    for (path, data) in files {
        let target = root.join(path);
        fs::create_dir_all(target.parent().expect("parent dir")).expect("create dir");
        fs::write(target, data).expect("write file");
    }
}

/// One package folder: exefs and romfs, plus `program1` for an Edition.
fn write_package(dir: &Path, platform: Platform, seed: u32, edition: bool) {
    let id = platform.program_id();
    write_entries(&dir.join("exefs"), &exefs(platform, id, seed));
    write_entries(&dir.join("romfs"), &raw_romfs(seed));
    if edition {
        let aux = (id & !0xF) | 1;
        write_entries(
            &dir.join("program1/exefs"),
            &exefs(platform, aux, seed + 10),
        );
        write_entries(&dir.join("program1/romfs"), &raw_romfs(seed + 10));
    }
}

/// A RAW dump: base (with control.nacp and a data file), one update at
/// [`V1`] and one DLC. `edition` adds `program1` to base and update.
pub fn write_dump(root: &Path, platform: Platform, edition: bool) {
    let base = root.join("base");
    write_package(&base, platform, 100, edition);
    write_entries(&base.join("data"), &[("extra.bin".into(), noise(0x500, 7))]);
    fs::write(base.join("control.nacp"), nacp("Test Game")).expect("write nacp");
    write_package(
        &root.join("updates").join(V1.to_string()),
        platform,
        200,
        edition,
    );
    let dlc = root
        .join("dlc")
        .join(format!("{:016x}", platform.program_id() + 0x1001))
        .join("0");
    write_entries(&dlc.join("romfs"), &dlc_romfs());
}

/// The exefs/romfs/data files of a RAW tree. control.nacp and icons beside
/// them are metadata, not tree files.
pub fn tree_files(root: &Path) -> BTreeMap<String, Vec<u8>> {
    tree(root)
        .into_iter()
        .filter(|(path, _)| {
            path.split('/')
                .any(|part| matches!(part, "exefs" | "romfs" | "data"))
        })
        .collect()
}

pub fn assert_ok(output: &Output) {
    assert!(output.status.success(), "{}", combined(output));
}

pub fn assert_failed(output: &Output) {
    assert!(!output.status.success(), "{}", combined(output));
}

/// Same file list and same bytes, reported per file instead of as one
/// giant map diff.
pub fn assert_same_files(
    got: &BTreeMap<String, Vec<u8>>,
    want: &BTreeMap<String, Vec<u8>>,
    label: &str,
) {
    assert_eq!(
        got.keys().collect::<Vec<_>>(),
        want.keys().collect::<Vec<_>>(),
        "{label}: file list"
    );
    for (path, data) in want {
        assert!(got[path] == *data, "{label}: {path} differs");
    }
}
