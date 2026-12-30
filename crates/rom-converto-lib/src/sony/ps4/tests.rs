//! Conversion tests over synthetic packages and title folders.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::cnt::test_fixtures::Entry;
use super::pfs::{Pfs, XtsReader};
use super::pfsc::PfscReader;
use super::test_fixtures::{BLOCK_SIZE, Layout, build_package, build_pfs, build_pfsc};
use super::*;
use crate::util::NoProgress;
use crate::util::sfo::test_fixtures::{Val, build_sfo};
use crate::zar::ZarReader;

fn pattern(len: usize, seed: u32) -> Vec<u8> {
    (0..len as u32)
        .map(|i| (i.wrapping_mul(2_654_435_761).wrapping_add(seed) >> 24) as u8)
        .collect()
}

fn entry(id: u32, name: &'static str, data: &[u8], encrypted: bool) -> Entry {
    Entry {
        id,
        name: Some(name),
        data: data.to_vec(),
        encrypted,
    }
}

/// Wraps `inner` as the `pfs_image.dat` of an outer image.
fn outer_image(inner: &[u8]) -> Vec<u8> {
    build_pfs(
        &[("pfs_image.dat", &build_pfsc(inner))],
        Layout {
            signed: true,
            scattered: true,
            compressed: true,
        },
    )
}

fn read_zar(path: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut reader = ZarReader::open(std::fs::File::open(path).unwrap()).unwrap();
    let mut files = BTreeMap::new();
    for entry in reader.entries().unwrap().into_iter().filter(|e| e.is_file) {
        let index = reader.lookup(&entry.path).unwrap();
        let mut data = Vec::new();
        reader.read_file(index, &mut data).unwrap();
        files.insert(entry.path, data);
    }
    files
}

async fn convert(package: &[u8]) -> Ps4Result<BTreeMap<String, Vec<u8>>> {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("game.pkg");
    let output = dir.path().join("game.zar");
    std::fs::write(&input, package).unwrap();
    let result = to_zar(&input, &output, &NoProgress, CancelToken::new()).await;
    assert_eq!(output.exists(), result.is_ok());
    result.map(|()| read_zar(&output))
}

fn walk_and_read(image: Vec<u8>) -> Ps4Result<BTreeMap<String, Vec<u8>>> {
    let len = image.len() as u64;
    let mut pfs = Pfs::open(Cursor::new(image), len, &CancelToken::new())?;
    let uroot = pfs.uroot()?;
    let tree = pfs.walk(uroot)?;
    let mut files = BTreeMap::new();
    let mut buf = vec![0; 1000];
    for file in &tree.files {
        let mut data = Vec::new();
        pfs.read_file(file, &mut buf, |chunk| {
            data.extend_from_slice(chunk);
            Ok(())
        })?;
        files.insert(file.path.clone(), data);
    }
    Ok(files)
}

#[test]
fn pfs_reads_files_in_every_block_layout() {
    // Signed pointers fit 113 to a block, so 130 blocks need the double
    // indirect pointer; plain ones fit 1024, so 1040 do.
    for (signed, blocks) in [(true, 130), (false, 1040)] {
        let large = pattern(blocks * BLOCK_SIZE - 5, 1);
        let middle = pattern(20 * BLOCK_SIZE, 2);
        let files: [(&str, &[u8]); 4] = [
            ("eboot.bin", &middle),
            ("data/deep/large.bin", &large),
            ("data/small.txt", b"small"),
            ("empty", b""),
        ];
        for scattered in [false, true] {
            let image = build_pfs(
                &files,
                Layout {
                    signed,
                    scattered,
                    compressed: false,
                },
            );
            let got = walk_and_read(image).unwrap();
            let want: BTreeMap<String, Vec<u8>> = files
                .iter()
                .map(|(path, data)| (path.to_string(), data.to_vec()))
                .collect();
            assert!(got == want, "signed {signed}, scattered {scattered}");
        }
    }
}

#[test]
fn pfs_reads_a_directory_longer_than_one_block() {
    let names: Vec<String> = (0..300).map(|i| format!("file_{i:04}.bin")).collect();
    let files: Vec<(&str, &[u8])> = names
        .iter()
        .map(|name| (name.as_str(), name.as_bytes()))
        .collect();
    let got = walk_and_read(build_pfs(&files, Layout::default())).unwrap();
    assert_eq!(got.len(), 300);
    assert!(got.iter().all(|(name, data)| name.as_bytes() == data));
}

#[test]
fn pfs_rejects_names_that_leave_the_archive() {
    for name in ["..", "a\\b"] {
        let result = walk_and_read(build_pfs(&[(name, b"x")], Layout::default()));
        assert!(matches!(result, Err(Ps4Error::UnsafePath(_))), "{name}");
    }
}

#[test]
fn pfs_rejects_a_folder_that_contains_itself() {
    let mut image = build_pfs(&[("aa/file", b"x")], Layout::default());
    // Points the record of `aa` back at uroot, inode 1.
    let at = image.windows(2).position(|w| w == b"aa").unwrap() - 0x10;
    image[at..at + 4].copy_from_slice(&1u32.to_le_bytes());
    assert!(matches!(walk_and_read(image), Err(Ps4Error::Pfs(_))));
}

#[test]
fn pfs_rejects_corrupt_headers_and_pointers() {
    let image = build_pfs(&[("file", &pattern(BLOCK_SIZE, 3))], Layout::default());
    let patched = |at: usize, bytes: &[u8]| {
        let mut image = image.clone();
        image[at..at + bytes.len()].copy_from_slice(bytes);
        walk_and_read(image)
    };
    assert!(patched(0, &[]).is_ok());
    for (what, at, bytes) in [
        ("magic", 0x08, [0xFF; 8]),
        ("64-bit inodes", 0x1C, [2, 0, 0, 0, 0, 0x10, 0, 0]),
        ("block size", 0x20, [1, 0, 0, 0, 0, 0, 0, 0]),
        ("inode count", 0x30, [0xFF; 8]),
        ("inode blocks", 0x40, [0xFF; 8]),
        ("root", 0x48, [0xFF; 8]),
        // First block pointer of inode 0.
        ("block pointer", BLOCK_SIZE + 0x64, [0xFE; 8]),
        ("inode size", BLOCK_SIZE + 0x08, [0xFF; 8]),
    ] {
        assert!(
            matches!(patched(at, &bytes), Err(Ps4Error::Pfs(_))),
            "{what}"
        );
    }
}

/// Offset of the record of inode `index` in an image without signatures.
fn inode_at(index: usize) -> usize {
    BLOCK_SIZE + index * (0x64 + 17 * 4)
}

/// Opens an image that claims to be `len` bytes long, as a compressed one
/// can.
fn open_sized(image: Vec<u8>, len: u64) -> Ps4Result<Pfs<Cursor<Vec<u8>>>> {
    Pfs::open(Cursor::new(image), len, &CancelToken::new())
}

/// Copies the inode record `from` over the record `to`.
fn copy_inode(image: &mut [u8], from: usize, to: usize) {
    image.copy_within(inode_at(from)..inode_at(from + 1), inode_at(to));
}

#[test]
fn pfs_limits_the_block_count() {
    let image = build_pfs(&[("file", b"x")], Layout::default());
    let limit = (1u64 << 27) * BLOCK_SIZE as u64;
    assert!(open_sized(image.clone(), limit).is_ok());
    assert!(matches!(
        open_sized(image, limit + 1),
        Err(Ps4Error::Pfs(_))
    ));
}

#[test]
fn pfs_limits_the_inode_count() {
    let mut image = build_pfs(&[("file", b"x")], Layout::default());
    image[0x30..0x38].copy_from_slice(&((1u64 << 19) + 1).to_le_bytes());
    image[0x40..0x48].copy_from_slice(&(1u64 << 19).to_le_bytes());
    match open_sized(image, 1 << 38) {
        Err(Ps4Error::Pfs(message)) => assert!(message.contains("inodes"), "{message}"),
        result => panic!("{:?}", result.err()),
    }
}

#[test]
fn pfs_limits_what_all_directories_take_together() {
    // Folders of 1 GiB that share their blocks: uroot and three of them fit.
    let names: Vec<String> = (0..4).map(|i| format!("folder{i}/file")).collect();
    let files: Vec<(&str, &[u8])> = names.iter().map(|name| (name.as_str(), &b""[..])).collect();
    let mut image = build_pfs(&files, Layout::default());
    // Folder i is inode 2 + 2 * i. A folder of no blocks costs nothing.
    let blocks = (1u64 << 30) / 0x10000;
    for folder in 0..4 {
        let at = inode_at(2 + 2 * folder);
        image[at + 0x08..at + 0x10].copy_from_slice(&(blocks * BLOCK_SIZE as u64).to_le_bytes());
        image[at + 0x60..at + 0x64].copy_from_slice(&(blocks as u32).to_le_bytes());
    }
    image.resize(image.len() + blocks as usize * BLOCK_SIZE, 0);
    let len = image.len() as u64;
    let mut pfs = open_sized(image, len).unwrap();
    let uroot = pfs.uroot().unwrap();
    match pfs.walk(uroot) {
        Err(Ps4Error::Pfs(message)) => assert!(message.contains("directories"), "{message}"),
        result => panic!("{:?}", result.err()),
    }
}

#[test]
fn pfs_rejects_files_that_share_their_data() {
    let data = pattern(3 * BLOCK_SIZE, 1);
    let mut image = build_pfs(&[("one", &data), ("two", &data)], Layout::default());
    assert!(walk_and_read(image.clone()).is_ok());
    copy_inode(&mut image, 2, 3);
    assert!(matches!(walk_and_read(image), Err(Ps4Error::Pfs(_))));
}

#[test]
fn pfs_rejects_files_larger_than_the_image_together() {
    let image = build_pfs(&[("one", b"1"), ("two", b"2")], Layout::default());
    for size in [image.len() as u64, u64::MAX] {
        let mut image = image.clone();
        for inode in [2, 3] {
            let at = inode_at(inode) + 0x08;
            image[at..at + 8].copy_from_slice(&size.to_le_bytes());
        }
        let len = image.len() as u64;
        let mut pfs = open_sized(image, len).unwrap();
        let uroot = pfs.uroot().unwrap();
        assert!(matches!(pfs.walk(uroot), Err(Ps4Error::Pfs(_))), "{size}");
    }
}

#[test]
fn pfs_stops_when_it_is_cancelled() {
    let image = build_pfs(&[("file", b"x")], Layout::default());
    let len = image.len() as u64;
    let cancel = CancelToken::new();
    let mut pfs = Pfs::open(Cursor::new(image), len, &cancel).unwrap();
    cancel.cancel();
    assert!(matches!(pfs.uroot(), Err(Ps4Error::Cancelled(_))));
}

#[test]
fn pfs_rejects_a_folder_that_lists_more_files_than_there_are() {
    let mut image = build_pfs(&[("file", b"x")], Layout::default());
    // Fills the block after the record of `file` with copies of it.
    let at = image.windows(4).position(|w| w == b"file").unwrap() - 0x10;
    let record = image[at..at + 0x18].to_vec();
    for copy in 1..20 {
        let at = at + copy * record.len();
        image[at..at + record.len()].copy_from_slice(&record);
    }
    assert!(matches!(walk_and_read(image), Err(Ps4Error::Pfs(_))));
}

#[test]
fn pfs_limits_the_size_of_the_listing() {
    let folder = "d".repeat(200);
    let names: Vec<String> = (0..100).map(|i| format!("{folder}/{i:03}")).collect();
    let files: Vec<(&str, &[u8])> = names.iter().map(|name| (name.as_str(), &b""[..])).collect();
    let image = build_pfs(&files, Layout::default());
    // The 100 paths alone hold 20,400 bytes.
    for (left, fits) in [(100_000, true), (20_400, false)] {
        let len = image.len() as u64;
        let mut pfs = open_sized(image.clone(), len).unwrap();
        pfs.listing_left = left;
        let uroot = pfs.uroot().unwrap();
        assert_eq!(pfs.walk(uroot).is_ok(), fits, "{left}");
    }
}

#[test]
fn pfs_limits_how_far_a_file_is_scattered() {
    let mut image = build_pfs(&[("file", b"x")], Layout::default());
    // Every table of block pointers is the same one, and no two blocks in it
    // follow each other.
    let single = (image.len() / BLOCK_SIZE) as u32;
    for (blocks, repeat) in [([1u32, 3], 512), ([single, single], 512)] {
        let table = blocks.map(u32::to_le_bytes).concat().repeat(repeat);
        image.extend_from_slice(&table);
    }
    let blocks = 12 + 1024 + 1024 * 1024u32;
    let at = inode_at(2);
    image[at + 0x08..at + 0x10]
        .copy_from_slice(&(u64::from(blocks) * BLOCK_SIZE as u64).to_le_bytes());
    image[at + 0x60..at + 0x64].copy_from_slice(&blocks.to_le_bytes());
    let mut pointers = [1u32, 3].repeat(6);
    pointers.extend([single, single + 1]);
    for (slot, block) in pointers.iter().enumerate() {
        let at = at + 0x64 + slot * 4;
        image[at..at + 4].copy_from_slice(&block.to_le_bytes());
    }

    let mut pfs = open_sized(image, 1 << 38).unwrap();
    let uroot = pfs.uroot().unwrap();
    let tree = pfs.walk(uroot).unwrap();
    let mut read = 0;
    let result = pfs.read_file(&tree.files[0], &mut [0; 1], |_| {
        read += 1;
        Ok(())
    });
    assert!(matches!(result, Err(Ps4Error::Pfs(_))));
    assert_eq!(read, 0);
}

/// Counts the bytes read from the source.
struct Counted(Cursor<Vec<u8>>, Arc<AtomicU64>);

impl Read for Counted {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let read = self.0.read(buf)?;
        self.1.fetch_add(read as u64, Ordering::Relaxed);
        Ok(read)
    }
}

impl Seek for Counted {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.0.seek(pos)
    }
}

#[test]
fn image_reads_cost_little_more_than_their_bytes_in_any_order() {
    let image = build_pfs(&[("file", &pattern(16 << 20, 6))], Layout::default());
    // Pairs of blocks from one half of the image and then the other.
    let halves = (0..256).flat_map(|pair| {
        let start = (pair % 2) * (8 << 20) + pair * 2 * BLOCK_SIZE;
        [start, start + BLOCK_SIZE]
    });
    // One block at the end of each window that doubles from one to the next.
    let ends = (0..8)
        .map(|power| ((1 << power) - 1) * BLOCK_SIZE)
        .chain((1..15).map(|window| (window << 20) - BLOCK_SIZE));
    for (what, starts) in [
        ("halves", halves.collect::<Vec<_>>()),
        ("window ends", ends.collect()),
    ] {
        let count = Arc::new(AtomicU64::new(0));
        let source = Counted(Cursor::new(image.clone()), count.clone());
        let len = image.len() as u64;
        let mut reader =
            XtsReader::open(source, len, |_| unreachable!("a plaintext image")).unwrap();
        let mut buf = [0; BLOCK_SIZE];
        for &start in &starts {
            reader.seek(SeekFrom::Start(start as u64)).unwrap();
            reader.read_exact(&mut buf).unwrap();
            assert!(buf == image[start..start + BLOCK_SIZE], "{what} {start:#x}");
        }
        let (count, read) = (count.load(Ordering::Relaxed), starts.len() * BLOCK_SIZE);
        assert!(count < 3 * read as u64, "{what}: {count} bytes for {read}");
    }
}

#[test]
fn pfsc_limits_the_block_count() {
    let mut file = build_pfsc(b"data");
    file[0x28..0x30].copy_from_slice(&(((1u64 << 23) + 1) * 0x10000).to_le_bytes());
    assert!(matches!(
        PfscReader::open(Cursor::new(file), 1 << 50),
        Err(Ps4Error::Pfs(_))
    ));
}

#[test]
fn pfsc_reads_every_block_kind_and_seeks() {
    let mut data = vec![b'a'; 0x10000];
    data.extend_from_slice(&[0; 0x10000]);
    // Incompressible, so the block is stored.
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    data.extend(
        std::iter::repeat_with(|| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .take(0x10000),
    );
    data.extend_from_slice(&pattern(1234, 9));

    let file = build_pfsc(&data);
    let len = file.len() as u64;
    let mut reader = PfscReader::open(Cursor::new(file), len).unwrap();
    assert_eq!(reader.logical_size(), data.len() as u64);
    let mut got = Vec::new();
    reader.read_to_end(&mut got).unwrap();
    assert!(got == data);

    let mut part = [0; 64];
    reader.seek(SeekFrom::Start(0x1FFE0)).unwrap();
    reader.read_exact(&mut part).unwrap();
    assert_eq!(part, data[0x1FFE0..0x20020]);
}

#[test]
fn pfsc_rejects_corrupt_files() {
    let file = build_pfsc(&pattern(0x18000, 4));
    let open = |at: usize, bytes: &[u8]| {
        let mut file = file.clone();
        file[at..at + bytes.len()].copy_from_slice(bytes);
        let len = file.len() as u64;
        PfscReader::open(Cursor::new(file), len)
    };
    for (what, at, bytes) in [
        ("magic", 0x00, vec![0; 4]),
        ("block size", 0x0C, vec![3, 0, 0, 0]),
        // Both size fields say 128 KiB.
        ("large blocks", 0x0C, [0, 0, 2, 0].repeat(2)),
        ("table offset", 0x18, vec![0xFF; 8]),
        ("logical size", 0x28, vec![0xFF; 8]),
        ("empty", 0x28, vec![0; 8]),
        ("block order", 0x400, vec![0xFF; 8]),
    ] {
        assert!(matches!(open(at, &bytes), Err(Ps4Error::Pfs(_))), "{what}");
    }

    // Damage inside a block surfaces on read, not as wrong bytes.
    let data_start = 0x400 + 3 * 8;
    let mut reader = open(data_start, &[0xFF; 16]).unwrap();
    assert!(reader.read_to_end(&mut Vec::new()).is_err());
}

/// A package that converts without a key.
pub(crate) fn plaintext_package() -> Vec<u8> {
    let inner = build_pfs(&[("eboot.bin", b"code")], Layout::default());
    let sfo = entry(0x1000, "param.sfo", b"sfo", false);
    build_package(&[sfo], &outer_image(&inner))
}

#[tokio::test(flavor = "multi_thread")]
async fn packs_a_plaintext_package() {
    let eboot = pattern(200_000, 5);
    let inner = build_pfs(
        &[("eboot.bin", &eboot), ("sce_sys/keystone", b"keystone")],
        Layout::default(),
    );
    let package = build_package(
        &[
            entry(0x0400, "license.dat", b"license", false),
            entry(0x1000, "param.sfo", b"sfo", false),
            entry(0x1400, "trophy/trophy00.trp", b"trophies", false),
        ],
        &outer_image(&inner),
    );
    let files = convert(&package).await.unwrap();
    assert_eq!(
        files.keys().collect::<Vec<_>>(),
        [
            "eboot.bin",
            "sce_sys/keystone",
            "sce_sys/license.dat",
            "sce_sys/param.sfo",
            "sce_sys/trophy/trophy00.trp"
        ]
    );
    assert!(files["eboot.bin"] == eboot);
    assert_eq!(files["sce_sys/trophy/trophy00.trp"], b"trophies");
}

#[tokio::test(flavor = "multi_thread")]
async fn packs_an_add_on_without_a_file_system() {
    let package = build_package(
        &[
            entry(0x0400, "license.dat", b"license", false),
            entry(0x1000, "param.sfo", b"sfo", false),
        ],
        &[],
    );
    let files = convert(&package).await.unwrap();
    assert_eq!(files.len(), 2);
    // shadPS4 reads the add-on's entitlement key from the license.
    assert_eq!(files["sce_sys/license.dat"], b"license");
    assert_eq!(files["sce_sys/param.sfo"], b"sfo");
}

#[tokio::test(flavor = "multi_thread")]
async fn rejects_entries_that_share_their_data() {
    let mut package = build_package(
        &[
            entry(0x1000, "param.sfo", &[1; 0x3000], false),
            entry(0x1200, "icon0.png", b"", false),
            entry(0x1220, "pic0.png", b"", false),
        ],
        &[],
    );
    // Records 2 and 3 get the offset and size of record 1. The name table
    // is record 0.
    let table = crate::util::bytes::u32_be(&package, 0x18) as usize;
    let extent = package[table + 0x30..table + 0x38].to_vec();
    for index in [2, 3] {
        let at = table + index * 0x20 + 0x10;
        package[at..at + 8].copy_from_slice(&extent);
    }
    assert!(package.len() < 3 * 0x3000);
    assert!(matches!(
        convert(&package).await,
        Err(Ps4Error::EntriesTooLarge { .. })
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn rejects_an_entry_name_that_steps_out_of_its_folder() {
    for name in ["trophy/../../eboot.bin", "a//b", "a\\b"] {
        let package = build_package(&[entry(0x1400, name, b"x", false)], &[]);
        assert!(
            matches!(convert(&package).await, Err(Ps4Error::UnsafePath(_))),
            "{name}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn rejects_what_is_not_a_whole_ps4_package() {
    assert!(matches!(convert(&[0; 0x3000]).await, Err(Ps4Error::NotPs4)));

    let mut package = build_package(
        &[entry(0x1000, "param.sfo", b"sfo", false)],
        &outer_image(&build_pfs(&[("eboot.bin", b"x")], Layout::default())),
    );
    package.truncate(package.len() - 1);
    assert!(matches!(
        convert(&package).await,
        Err(Ps4Error::Truncated { .. })
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_conversion_leaves_no_output() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("game.pkg");
    let output = dir.path().join("game.zar");
    let inner = build_pfs(&[("eboot.bin", &pattern(9000, 6))], Layout::default());
    std::fs::write(&input, build_package(&[], &outer_image(&inner))).unwrap();
    let cancel = CancelToken::new();
    cancel.cancel();
    let result = to_zar(&input, &output, &NoProgress, cancel).await;
    assert!(matches!(result, Err(Ps4Error::Cancelled(_))));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

/// Writes a title folder with an empty folder, returning what it holds.
pub(crate) fn write_title_folder(dir: &Path, category: &'static str) -> BTreeMap<String, Vec<u8>> {
    let files = BTreeMap::from([
        ("eboot.bin".to_string(), pattern(200_000, 8)),
        ("data/empty.bin".to_string(), Vec::new()),
        ("data/deep/level.bin".to_string(), b"level".to_vec()),
        ("sce_sys/license.dat".to_string(), b"license".to_vec()),
        (
            "sce_sys/param.sfo".to_string(),
            build_sfo(&[
                ("CATEGORY", Val::Str(category)),
                ("TITLE", Val::Str("Test Game")),
                ("TITLE_ID", Val::Str("CUSA00001")),
            ]),
        ),
    ]);
    std::fs::create_dir_all(dir.join("save")).unwrap();
    for (path, data) in &files {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    }
    files
}

#[tokio::test(flavor = "multi_thread")]
async fn packs_the_folder_of_a_game_an_update_and_an_add_on() {
    for category in ["gd", "gp", "ac"] {
        let work = tempfile::tempdir().unwrap();
        let folder = work.path().join("title");
        let want = write_title_folder(&folder, category);
        let output = work.path().join("title.zar");
        to_zar(&folder, &output, &NoProgress, CancelToken::new())
            .await
            .unwrap();
        assert!(read_zar(&output) == want, "{category}");
        let reader = ZarReader::open(std::fs::File::open(&output).unwrap()).unwrap();
        let empty = reader.lookup("save").unwrap();
        assert!(!reader.entry(empty).unwrap().is_file(), "{category}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_archive_verifies_reads_like_its_folder_and_extracts_back() {
    let work = tempfile::tempdir().unwrap();
    let folder = work.path().join("title");
    let want = write_title_folder(&folder, "gp");
    let zar = work.path().join("title.zar");
    to_zar(&folder, &zar, &NoProgress, CancelToken::new())
        .await
        .unwrap();
    assert!(
        verify_zar(&zar, &NoProgress, CancelToken::new())
            .await
            .unwrap()
            .ok()
    );

    assert!(is_title_folder(&folder) && is_title_zar(&zar));
    let size: usize = want.values().map(Vec::len).sum();
    let zar_size = std::fs::metadata(&zar).unwrap().len();
    for (path, source, size) in [
        (&folder, Ps4Source::Folder, size as u64),
        (&zar, Ps4Source::Zar, zar_size),
    ] {
        let info = read_folder_info(path).unwrap();
        assert_eq!(info.title.as_deref(), Some("Test Game"));
        assert_eq!(info.title_id.as_deref(), Some("CUSA00001"));
        assert_eq!(info.content_kind, Some(crate::info::ContentKind::Update));
        assert_eq!((info.source, info.file_size), (source, size));
    }

    let out = work.path().join("out");
    extract_zar(&zar, &out, &NoProgress, CancelToken::new())
        .await
        .unwrap();
    assert!(out.join("save").is_dir());
    for (path, data) in &want {
        assert!(std::fs::read(out.join(path)).unwrap() == *data, "{path}");
    }
}

#[test]
fn an_archive_of_the_current_folder_goes_beside_it() {
    let work = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(work.path().join("Game v1.02/data")).unwrap();
    let root = work.path().canonicalize().unwrap();
    assert_eq!(
        derive_zar_path(&work.path().join("Game v1.02/data/..")),
        root.join("Game v1.02.zar")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn rejects_a_folder_that_is_not_a_ps4_title() {
    let work = tempfile::tempdir().unwrap();
    let title = work.path().join("title");
    write_title_folder(&title, "gd");
    let vita = work.path().join("vita");
    write_title_folder(&vita, "gd");
    let sfo = build_sfo(&[
        ("CATEGORY", Val::Str("gd")),
        ("PSP2_DISP_VER", Val::Str("03.600")),
    ]);
    std::fs::write(vita.join("sce_sys/param.sfo"), sfo).unwrap();
    let corrupt = work.path().join("corrupt");
    write_title_folder(&corrupt, "gd");
    std::fs::write(corrupt.join("sce_sys/param.sfo"), b"not an sfo").unwrap();

    let output = work.path().join("out.zar");
    // The first two are the parent of several titles and a title's subfolder.
    for input in [work.path(), &title.join("data"), &vita, &corrupt] {
        let result = to_zar(input, &output, &NoProgress, CancelToken::new()).await;
        assert!(
            matches!(result, Err(Ps4Error::NotTitleFolder(_))),
            "{input:?}"
        );
        assert!(!output.exists(), "{input:?}");
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn rejects_a_folder_with_a_link_or_a_pipe() {
    let work = tempfile::tempdir().unwrap();
    std::fs::write(work.path().join("private.txt"), b"secret").unwrap();
    let output = work.path().join("out.zar");
    for kind in ["link", "pipe"] {
        let folder = work.path().join(kind);
        write_title_folder(&folder, "gd");
        let size = read_folder_info(&folder).unwrap().file_size;
        let member = folder.join("data/member");
        if kind == "link" {
            std::os::unix::fs::symlink(work.path().join("private.txt"), &member).unwrap();
        } else {
            let made = std::process::Command::new("mkfifo").arg(&member).status();
            assert!(made.unwrap().success());
        }
        let result = to_zar(&folder, &output, &NoProgress, CancelToken::new()).await;
        assert!(result.unwrap_err().to_string().contains("member"), "{kind}");
        assert!(!output.exists(), "{kind}");
        assert_eq!(read_folder_info(&folder).unwrap().file_size, size);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_folder_leaves_no_output() {
    let work = tempfile::tempdir().unwrap();
    let folder = work.path().join("title");
    write_title_folder(&folder, "gd");
    let cancel = CancelToken::new();
    cancel.cancel();
    let result = to_zar(&folder, &work.path().join("title.zar"), &NoProgress, cancel).await;
    assert!(crate::util::Cancelled::in_chain(
        &result.unwrap_err().into()
    ));
    assert_eq!(std::fs::read_dir(work.path()).unwrap().count(), 1);
}

#[cfg(feature = "embedded-keys")]
pub(crate) mod fake_signed {
    use super::super::package::Package;
    use super::super::test_fixtures::{ImageKey, TEST_ENTRY_KEY_3, build_fake_signed};
    use super::*;

    /// Converts `package` with the key it is locked with.
    fn unlock(package: &[u8]) -> Ps4Result<BTreeMap<String, Vec<u8>>> {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.pkg");
        let output = dir.path().join("game.zar");
        std::fs::write(&input, package).unwrap();
        let cancel = CancelToken::new();
        Package::open(&input, Some(TEST_ENTRY_KEY_3), &cancel)?.pack(
            std::fs::File::create(&output).unwrap(),
            &AtomicU64::new(0),
            &cancel,
        )?;
        Ok(read_zar(&output))
    }

    /// A package that needs [`TEST_ENTRY_KEY_3`], and its `eboot.bin`.
    pub(crate) fn package(image_key: ImageKey) -> (Vec<u8>, Vec<u8>) {
        let eboot = pattern(3_000_000, 7);
        let inner = build_pfs(
            &[("eboot.bin", &eboot), ("data/level.bin", b"level")],
            Layout::default(),
        );
        let entries = vec![
            entry(0x0400, "license.dat", b"license secret", true),
            entry(0x0402, "nptitle.dat", b"title secret", true),
            entry(0x1000, "param.sfo", b"sfo", false),
        ];
        let package = build_fake_signed(entries, outer_image(&inner), image_key);
        (package, eboot)
    }

    #[test]
    fn packs_an_encrypted_package() {
        for image_key in [ImageKey::Plain, ImageKey::Seeded] {
            let (package, eboot) = package(image_key);
            let files = unlock(&package).unwrap();
            assert_eq!(files.len(), 5);
            assert!(files["eboot.bin"] == eboot);
            assert_eq!(files["data/level.bin"], b"level");
            assert_eq!(files["sce_sys/license.dat"], b"license secret");
            assert_eq!(files["sce_sys/nptitle.dat"], b"title secret");
            assert_eq!(files["sce_sys/param.sfo"], b"sfo");
        }
    }

    #[test]
    fn an_encrypted_package_needs_the_users_key() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.pkg");
        std::fs::write(&input, package(ImageKey::Plain).0).unwrap();
        let error = Package::open(&input, None, &CancelToken::new())
            .err()
            .unwrap();
        assert!(matches!(error, Ps4Error::NoEntryKey));
        for part in ["ps4_pkg_entry_key_3", "ps4.keys", "docs/keys.md"] {
            assert!(error.to_string().contains(part), "{error}");
        }
    }

    #[test]
    fn names_a_package_locked_to_an_account() {
        let (mut package, _) = package(ImageKey::Plain);
        let table = crate::util::bytes::u32_be(&package, 0x18) as usize;
        // Record 2, after the name table and the entry keys.
        let offset = crate::util::bytes::u32_be(&package, table + 2 * 0x20 + 0x10) as usize;
        package[offset] ^= 1;
        assert!(matches!(unlock(&package), Err(Ps4Error::NotFakeSigned)));
    }
}
