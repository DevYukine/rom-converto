//! Synthetic Wii U CDN title folders for tests: a TMD with an FST content 0
//! and a data content 1, optionally a ticket, encrypted under a chosen key.

use std::path::Path;

#[cfg(feature = "embedded-keys")]
use crate::nintendo::wup::common_keys::WII_U_COMMON_KEY;
#[cfg(feature = "embedded-keys")]
use crate::nintendo::wup::models::ticket::{WUP_TICKET_BASE_SIZE, WUP_TICKET_FORMAT_V1};
use crate::nintendo::wup::models::tmd::{
    TmdContentEntry, TmdContentFlags, WUP_TMD_CONTENT_ENTRY_SIZE, WUP_TMD_HEADER_SIZE,
};
use crate::nintendo::wup::nus::fst_parser::{
    FST_CLUSTER_ENTRY_SIZE, FST_FILE_ENTRY_SIZE, FST_HEADER_SIZE, FST_MAGIC,
};
use aes::{
    Aes128,
    cipher::{BlockModeEncrypt, KeyIvInit},
};
use block_padding::NoPadding;
use cbc::Encryptor;
use sha1::{Digest, Sha1};

pub(crate) const TEST_TITLE_VERSION: u16 = 32;
pub(crate) const TEST_OS_VERSION: u64 = 0x0005_0010_1000_400A;
pub(crate) const TEST_SDK_VERSION: u32 = 21204;

/// The title key a ticket carries for [`WupTicketMode::Ticket`].
#[cfg(feature = "embedded-keys")]
const TICKET_TITLE_KEY: [u8; 16] = [
    0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99,
];
const OTHER_TITLE_KEY: [u8; 16] = [0x5A; 16];

#[derive(Clone, Copy)]
pub(crate) enum WupTicketMode {
    /// A ticket carrying the title key.
    #[cfg(feature = "embedded-keys")]
    Ticket,
    /// No ticket; contents are encrypted under the key derived from the title id.
    #[cfg(feature = "embedded-keys")]
    NoTicketDerivedKey,
    /// No ticket; contents are encrypted under a key nothing can derive.
    NoTicketOtherKey,
}

fn encrypt_in_place(key: &[u8; 16], iv: &[u8; 16], data: &mut [u8]) {
    Encryptor::<Aes128>::new_from_slices(key, iv)
        .unwrap()
        .encrypt_padded::<NoPadding>(data, data.len())
        .unwrap();
}

/// Write a small Wii U CDN title into `dir` (created if missing) and
/// return the plaintext of its data file, stored in the title as
/// `content/hello.bin` next to minimal `code/app.xml`, `code/cos.xml` and
/// `meta/meta.xml`. The TMD lists each content's real size and hash.
/// `raw_names` writes the names a CDN dump has (`tmd`,
/// `cetk`, bare `{id:08x}` contents and `.h3` sidecars) instead of
/// `title.tmd`, `title.tik` and `{id:08x}.app`.
pub(crate) fn write_wup_cdn_title(
    dir: &Path,
    title_id: u64,
    ticket: WupTicketMode,
    raw_names: bool,
) -> Vec<u8> {
    std::fs::create_dir_all(dir).unwrap();
    let (tmd_name, tik_name) = if raw_names {
        ("tmd", "cetk")
    } else {
        ("title.tmd", "title.tik")
    };
    let content_name = |id: u32| {
        if raw_names {
            format!("{id:08x}")
        } else {
            format!("{id:08x}.app")
        }
    };

    let title_key = match ticket {
        #[cfg(feature = "embedded-keys")]
        WupTicketMode::Ticket => TICKET_TITLE_KEY,
        #[cfg(feature = "embedded-keys")]
        WupTicketMode::NoTicketDerivedKey => {
            crate::nintendo::wup::title_key_derive::derive_title_key(title_id).unwrap()
        }
        WupTicketMode::NoTicketOtherKey => OTHER_TITLE_KEY,
    };

    #[cfg(feature = "embedded-keys")]
    if matches!(ticket, WupTicketMode::Ticket) {
        let mut bytes = vec![0u8; WUP_TICKET_BASE_SIZE];
        bytes[0..4].copy_from_slice(&0x0001_0004u32.to_be_bytes());
        bytes[0x1BC] = WUP_TICKET_FORMAT_V1;
        let mut iv = [0u8; 16];
        iv[0..8].copy_from_slice(&title_id.to_be_bytes());
        let mut encrypted_key = title_key;
        encrypt_in_place(&WII_U_COMMON_KEY.unwrap(), &iv, &mut encrypted_key);
        bytes[0x1BF..0x1CF].copy_from_slice(&encrypted_key);
        bytes[0x1DC..0x1E4].copy_from_slice(&title_id.to_be_bytes());
        bytes[0x1E6..0x1E8].copy_from_slice(&TEST_TITLE_VERSION.to_be_bytes());
        std::fs::write(dir.join(tik_name), bytes).unwrap();
    }
    #[cfg(not(feature = "embedded-keys"))]
    let _ = tik_name;

    let plaintext: Vec<u8> = (0u8..32).collect();
    let app_xml = format!(
        "<app><title_id>{title_id:016X}</title_id><title_version>{TEST_TITLE_VERSION:04X}</title_version>\
         <os_version>{TEST_OS_VERSION:016X}</os_version><sdk_version>{TEST_SDK_VERSION}</sdk_version></app>"
    );
    // Every file lives in content 1, each at a 0x40-aligned offset.
    let files: [(&str, &[u8]); 4] = [
        ("app.xml", app_xml.as_bytes()),
        ("cos.xml", b"<app></app>"),
        ("hello.bin", &plaintext),
        ("meta.xml", b"<menu></menu>"),
    ];
    let mut data = Vec::new();
    let mut offsets = Vec::new();
    for (_, bytes) in &files {
        offsets.push(data.len() as u32);
        data.extend_from_slice(bytes);
        data.resize(data.len().next_multiple_of(0x40), 0);
    }

    // FST: root with the `code`, `content` and `meta` directories a real
    // title has, every file in cluster 1. A directory entry holds its parent
    // index and the index just past its last child.
    let entries: [(bool, &str, u32, u32); 8] = [
        (true, "", 0, 8),
        (true, "code", 0, 4),
        (false, "app.xml", offsets[0], files[0].1.len() as u32),
        (false, "cos.xml", offsets[1], files[1].1.len() as u32),
        (true, "content", 0, 6),
        (false, "hello.bin", offsets[2], files[2].1.len() as u32),
        (true, "meta", 0, 8),
        (false, "meta.xml", offsets[3], files[3].1.len() as u32),
    ];
    let mut fst = build_fst(title_id, &entries);

    // A raw content's TMD hash is the SHA-1 of its decrypted bytes.
    let content = |content_id: u32, plain: &[u8]| {
        let digest: [u8; 20] = Sha1::digest(plain).into();
        let mut hash = [0u8; 32];
        hash[..20].copy_from_slice(&digest);
        TmdContentEntry {
            content_id,
            index: content_id as u16,
            flags: TmdContentFlags::ENCRYPTED,
            size: plain.len() as u64,
            hash,
        }
    };
    let contents = [content(0, &fst), content(1, &data)];
    let mut tmd = vec![0u8; WUP_TMD_HEADER_SIZE + contents.len() * WUP_TMD_CONTENT_ENTRY_SIZE];
    tmd[0..4].copy_from_slice(&0x0001_0004u32.to_be_bytes());
    tmd[0x180] = 1;
    tmd[0x18C..0x194].copy_from_slice(&title_id.to_be_bytes());
    tmd[0x1DC..0x1DE].copy_from_slice(&TEST_TITLE_VERSION.to_be_bytes());
    tmd[0x1DE..0x1E0].copy_from_slice(&(contents.len() as u16).to_be_bytes());
    for (i, entry) in contents.iter().enumerate() {
        let start = WUP_TMD_HEADER_SIZE + i * WUP_TMD_CONTENT_ENTRY_SIZE;
        tmd[start..start + 4].copy_from_slice(&entry.content_id.to_be_bytes());
        tmd[start + 4..start + 6].copy_from_slice(&entry.index.to_be_bytes());
        tmd[start + 6..start + 8].copy_from_slice(&entry.flags.bits().to_be_bytes());
        tmd[start + 8..start + 16].copy_from_slice(&entry.size.to_be_bytes());
        tmd[start + 16..start + 48].copy_from_slice(&entry.hash);
    }
    std::fs::write(dir.join(tmd_name), tmd).unwrap();

    encrypt_in_place(&title_key, &[0u8; 16], &mut fst);
    std::fs::write(dir.join(content_name(0)), &fst).unwrap();

    let mut iv = [0u8; 16];
    iv[1] = 1;
    encrypt_in_place(&title_key, &iv, &mut data);
    std::fs::write(dir.join(content_name(1)), &data).unwrap();

    if raw_names {
        for id in [0u32, 1] {
            std::fs::write(dir.join(format!("{id:08x}.h3")), [0u8; 20]).unwrap();
        }
    }

    plaintext
}

/// A plaintext FST, padded to 16 bytes, with two clusters owned by
/// `title_id` and every file in cluster 1. Each entry is `(is_dir, name,
/// a, b)`: a directory holds its parent index and the index just past its
/// last child, a file its offset and size. On a disc cluster 0 starts the
/// content area and cluster 1 sits one sector later; NUS reads ignore the
/// cluster offsets.
fn build_fst(title_id: u64, entries: &[(bool, &str, u32, u32)]) -> Vec<u8> {
    let num_clusters: u32 = 2;
    let mut name_table = Vec::new();
    let mut name_offsets = Vec::new();
    for (_, name, _, _) in entries {
        name_offsets.push(name_table.len() as u32);
        name_table.extend_from_slice(name.as_bytes());
        name_table.push(0);
    }
    let cluster_table_size = num_clusters as usize * FST_CLUSTER_ENTRY_SIZE;
    let entries_start = FST_HEADER_SIZE + cluster_table_size;
    let entries_size = entries.len() * FST_FILE_ENTRY_SIZE;
    let fst_total = entries_start + entries_size + name_table.len();
    let mut fst = vec![0u8; fst_total.div_ceil(16) * 16];

    fst[0..4].copy_from_slice(&FST_MAGIC.to_be_bytes());
    fst[4..8].copy_from_slice(&1u32.to_be_bytes());
    fst[8..12].copy_from_slice(&num_clusters.to_be_bytes());
    for (cluster, sector) in [0u32, 2].into_iter().enumerate() {
        let at = FST_HEADER_SIZE + cluster * FST_CLUSTER_ENTRY_SIZE;
        fst[at..at + 4].copy_from_slice(&sector.to_be_bytes());
        fst[at + 0x08..at + 0x10].copy_from_slice(&title_id.to_be_bytes());
        fst[at + 0x14] = 0;
    }
    for (idx, &(is_dir, _, a, b)) in entries.iter().enumerate() {
        let at = entries_start + idx * FST_FILE_ENTRY_SIZE;
        let type_and_name = (u32::from(is_dir) << 24) | (name_offsets[idx] & 0x00FF_FFFF);
        let cluster: u16 = if is_dir { 0 } else { 1 };
        fst[at..at + 4].copy_from_slice(&type_and_name.to_be_bytes());
        fst[at + 4..at + 8].copy_from_slice(&a.to_be_bytes());
        fst[at + 8..at + 12].copy_from_slice(&b.to_be_bytes());
        fst[at + 14..at + 16].copy_from_slice(&cluster.to_be_bytes());
    }
    let names_start = entries_start + entries_size;
    fst[names_start..names_start + name_table.len()].copy_from_slice(&name_table);
    fst
}

/// Write a one-title WUD at `path`: the title [`write_wup_cdn_title`] makes,
/// in a game partition at TOC index 1, with its ticket and TMD in the SI
/// partition. The TOC, SI FST and SI files are encrypted under `disc_key`.
#[cfg(feature = "embedded-keys")]
pub(crate) fn write_wup_test_wud(path: &Path, title_id: u64, disc_key: &[u8; 16]) {
    use crate::nintendo::wup::disc::SECTOR_SIZE;
    use crate::nintendo::wup::disc::partition::{PARTITION_HEADER_SIGNATURE, file_offset_iv};
    use crate::nintendo::wup::disc::partition_table::DECRYPTED_AREA_SIGNATURE;

    const SI: usize = 4;
    const GM: usize = 7;
    let cdn = tempfile::tempdir().unwrap();
    write_wup_cdn_title(cdn.path(), title_id, WupTicketMode::Ticket, false);
    let read = |name: &str| std::fs::read(cdn.path().join(name)).unwrap();
    let mut disc = vec![0u8; (GM + 3) * SECTOR_SIZE];
    let mut put = |at: usize, bytes: &[u8]| disc[at..at + bytes.len()].copy_from_slice(bytes);

    // The TOC holds a count at 0x1C and 0x80-byte entries from 0x800.
    let mut toc = vec![0u8; SECTOR_SIZE];
    toc[0..4].copy_from_slice(&DECRYPTED_AREA_SIGNATURE);
    toc[0x1C..0x20].copy_from_slice(&2u32.to_be_bytes());
    for (i, (name, start)) in [("SI".to_string(), SI), (format!("GM{title_id:016X}"), GM)]
        .iter()
        .enumerate()
    {
        let at = 0x800 + i * 0x80;
        toc[at..at + name.len()].copy_from_slice(name.as_bytes());
        toc[at + 0x20..at + 0x24].copy_from_slice(&(*start as u32).to_be_bytes());
    }
    encrypt_in_place(disc_key, &[0u8; 16], &mut toc);
    put(3 * SECTOR_SIZE, &toc);

    let (tik, tmd) = (read("title.tik"), read("title.tmd"));
    let mut si_fst = build_fst(
        title_id,
        &[
            (true, "", 0, 4),
            (true, "01", 0, 4),
            (false, "title.tik", 0, tik.len() as u32),
            (false, "title.tmd", 0x1000, tmd.len() as u32),
        ],
    );
    for (start, fst_size) in [(SI, si_fst.len() as u32), (GM, 0)] {
        let mut header = [0u8; 0x18];
        header[0..4].copy_from_slice(&PARTITION_HEADER_SIGNATURE);
        header[4..8].copy_from_slice(&(SECTOR_SIZE as u32).to_be_bytes());
        header[0x14..0x18].copy_from_slice(&fst_size.to_be_bytes());
        put(start * SECTOR_SIZE, &header);
    }
    encrypt_in_place(disc_key, &[0u8; 16], &mut si_fst);
    put((SI + 1) * SECTOR_SIZE, &si_fst);
    for (offset, bytes) in [(0, tik), (0x1000, tmd)] {
        let at = (SI + 2) * SECTOR_SIZE + offset;
        let mut padded = bytes;
        padded.resize(padded.len().next_multiple_of(16), 0);
        encrypt_in_place(disc_key, &file_offset_iv(at as u64), &mut padded);
        put(at, &padded);
    }

    put((GM + 1) * SECTOR_SIZE, &read("00000000.app"));
    put((GM + 2) * SECTOR_SIZE, &read("00000001.app"));
    std::fs::write(path, disc).unwrap();
}
