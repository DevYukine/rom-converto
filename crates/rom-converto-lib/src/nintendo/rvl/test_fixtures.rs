//! Synthetic Wii disc fixtures for tests.

#![cfg(test)]

use crate::nintendo::rvl::constants::{WII_MAGIC, WII_MAGIC_OFFSET};

use crate::nintendo::rvl::common_keys::WII_COMMON_KEY;
use crate::nintendo::rvl::constants::{
    WII_BLOCKS_PER_GROUP, WII_GROUP_TOTAL_SIZE, WII_PARTITION_GROUPS,
    WII_PARTITION_HEADER_DATA_OFFSET_OFFSET, WII_PARTITION_HEADER_DATA_SIZE_OFFSET,
    WII_PARTITION_INFO_OFFSET, WII_SECTOR_PAYLOAD_SIZE, WII_SECTOR_SIZE,
    WII_TICKET_TITLE_ID_OFFSET, WII_TICKET_TITLE_KEY_OFFSET,
};
use crate::nintendo::rvl::disc::encrypt_sector;
use crate::nintendo::rvl::partition::{HASH_REGION_BYTES, recompute_hash_regions};
use aes::{
    Aes128,
    cipher::{BlockModeEncrypt, KeyIvInit},
};
use block_padding::NoPadding;
use cbc::Encryptor;

/// Build a U8 archive holding `entries`, creating intermediate directories
/// for every slash-separated path.
pub fn build_u8_archive(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
    struct Node {
        is_dir: bool,
        name: String,
        data: Vec<u8>,
        children: Vec<Node>,
    }

    fn insert(root: &mut Node, parts: &[&str], data: Vec<u8>) {
        if parts.len() == 1 {
            root.children.push(Node {
                is_dir: false,
                name: parts[0].to_string(),
                data,
                children: Vec::new(),
            });
            return;
        }
        let head = parts[0];
        let idx = match root
            .children
            .iter()
            .position(|c| c.is_dir && c.name == head)
        {
            Some(i) => i,
            None => {
                root.children.push(Node {
                    is_dir: true,
                    name: head.to_string(),
                    data: Vec::new(),
                    children: Vec::new(),
                });
                root.children.len() - 1
            }
        };
        insert(&mut root.children[idx], &parts[1..], data);
    }

    fn intern(table: &mut Vec<u8>, name: &str) -> u32 {
        if name.is_empty() {
            return 0;
        }
        let off = table.len() as u32;
        table.extend_from_slice(name.as_bytes());
        table.push(0);
        off
    }

    // (is_dir, name_offset, size); a directory's size is the exclusive end
    // index of its subtree, a file's is its byte length.
    fn emit(
        node: &Node,
        nodes: &mut Vec<(bool, u32, u32)>,
        table: &mut Vec<u8>,
        payloads: &mut Vec<Vec<u8>>,
    ) {
        let name_off = intern(table, &node.name);
        let idx = nodes.len();
        nodes.push((node.is_dir, name_off, 0));
        if node.is_dir {
            for child in &node.children {
                emit(child, nodes, table, payloads);
            }
            nodes[idx].2 = nodes.len() as u32;
        } else {
            nodes[idx].2 = node.data.len() as u32;
            payloads.push(node.data.clone());
        }
    }

    let mut root = Node {
        is_dir: true,
        name: String::new(),
        data: Vec::new(),
        children: Vec::new(),
    };
    for (path, data) in entries {
        let parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        insert(&mut root, &parts, data.clone());
    }

    let mut nodes: Vec<(bool, u32, u32)> = Vec::new();
    let mut string_table: Vec<u8> = vec![0];
    let mut payloads: Vec<Vec<u8>> = Vec::new();
    emit(&root, &mut nodes, &mut string_table, &mut payloads);

    let node_table_off = 0x20usize;
    let node_table_size = nodes.len() * 12;
    let string_table_off = node_table_off + node_table_size;
    let data_off = (string_table_off + string_table.len() + 0x1F) & !0x1F;

    let mut total = data_off;
    let mut file_offsets: Vec<u32> = Vec::new();
    for payload in &payloads {
        file_offsets.push(total as u32);
        total += payload.len();
    }

    let mut out = vec![0u8; total];
    out[0..4].copy_from_slice(&0x55AA_382Du32.to_be_bytes());
    out[4..8].copy_from_slice(&(node_table_off as u32).to_be_bytes());
    out[8..12].copy_from_slice(&((node_table_size + string_table.len()) as u32).to_be_bytes());
    out[12..16].copy_from_slice(&(data_off as u32).to_be_bytes());

    let mut file_cursor = 0usize;
    for (i, (is_dir, name_off, size)) in nodes.iter().enumerate() {
        let off = node_table_off + i * 12;
        let header = ((*is_dir as u32) << 24) | (name_off & 0x00FF_FFFF);
        out[off..off + 4].copy_from_slice(&header.to_be_bytes());
        let data_offset = if *is_dir {
            0
        } else {
            let v = file_offsets[file_cursor];
            file_cursor += 1;
            v
        };
        out[off + 4..off + 8].copy_from_slice(&data_offset.to_be_bytes());
        out[off + 8..off + 12].copy_from_slice(&size.to_be_bytes());
    }

    out[string_table_off..string_table_off + string_table.len()].copy_from_slice(&string_table);
    let mut cursor = data_off;
    for payload in &payloads {
        out[cursor..cursor + payload.len()].copy_from_slice(payload);
        cursor += payload.len();
    }
    out
}

/// Build a fake Wii disc image with the Wii magic at the correct offset and
/// a compressible repeating pattern for the body. The raw-data path accepts
/// this as a valid Wii disc without needing a real partition table.
pub fn make_fake_wii_iso(size: usize) -> Vec<u8> {
    assert!(size >= 0x80, "synthetic Wii ISO must fit the disc header");
    let mut data = vec![0u8; size];
    data[WII_MAGIC_OFFSET..WII_MAGIC_OFFSET + 4].copy_from_slice(&WII_MAGIC.to_be_bytes());
    for (i, b) in data.iter_mut().enumerate().skip(0x80) {
        *b = ((i.wrapping_mul(7)) % 251) as u8;
    }
    data
}

/// Like [`make_fake_wii_iso_with_partition`] but the partition's
/// declared `data_size` is not a multiple of the cluster size: the
/// last cluster carries `last_cluster_sectors` real sectors followed
/// by padding sectors that fall into the raw region immediately after
/// the partition. Exercises the encoder/decoder partial-chunk path
/// that real partitions hit when `data_size` is sub-cluster aligned.
///
/// The physical storage still covers the full last cluster; a
/// trailing raw region of a few clusters is appended after the
/// partition so the padding sectors and any following raw data have
/// somewhere to live.
pub fn make_fake_wii_iso_with_partial_partition(
    n_full_clusters: usize,
    last_cluster_sectors: usize,
) -> Vec<u8> {
    assert!(last_cluster_sectors > 0 && last_cluster_sectors < WII_BLOCKS_PER_GROUP);
    assert!(n_full_clusters >= 1);
    let physical_clusters = n_full_clusters + 1;
    let mut data = make_fake_wii_iso_with_partition(physical_clusters);
    // Rewrite the partition header's data_size to the partial value
    // (full clusters + partial last cluster in sector units). The
    // synthetic fixture's data_offset is `DATA_OFFSET_IN_PARTITION =
    // 0x20000`, partition at `0x050000`, so the header fields live at
    // `PARTITION_OFFSET + WII_PARTITION_HEADER_DATA_SIZE_OFFSET`.
    const PARTITION_OFFSET: usize = 0x050000;
    let partial_data_size: u64 = n_full_clusters as u64 * WII_GROUP_TOTAL_SIZE
        + last_cluster_sectors as u64 * WII_SECTOR_SIZE as u64;
    let ds_word = (partial_data_size >> 2) as u32;
    let ds_off = PARTITION_OFFSET + WII_PARTITION_HEADER_DATA_SIZE_OFFSET;
    data[ds_off..ds_off + 4].copy_from_slice(&ds_word.to_be_bytes());
    data
}

/// Build a synthetic Wii ISO with one valid encrypted partition
/// containing `n_clusters` clusters of payload. The title key is the
/// constant 0xA5 fill, encrypted with the standard Wii common key so
/// [`crate::nintendo::rvl::partition::read_partition_info`] can
/// recover it.
pub fn make_fake_wii_iso_with_partition(n_clusters: usize) -> Vec<u8> {
    type Aes128CbcEnc = Encryptor<Aes128>;

    // Layout:
    //   0x000000   disc header (Wii magic at 0x18, filler elsewhere)
    //   0x040000   partition info table (1 partition in group 0)
    //   0x050000   partition start (ticket + header padding)
    //              partition data starts at PARTITION_OFFSET + 0x20000
    //   ...        encrypted clusters
    //
    // `data_offset = 0x20000` leaves room for the partition header
    // and is a multiple of the 0x8000 sector size.

    const PARTITION_OFFSET: u64 = 0x050000;
    const DATA_OFFSET_IN_PARTITION: u64 = 0x020000;
    let data_size = n_clusters as u64 * WII_GROUP_TOTAL_SIZE;
    let total_size =
        PARTITION_OFFSET as usize + DATA_OFFSET_IN_PARTITION as usize + data_size as usize;

    let mut data = vec![0u8; total_size];

    data[WII_MAGIC_OFFSET..WII_MAGIC_OFFSET + 4].copy_from_slice(&WII_MAGIC.to_be_bytes());

    let info = WII_PARTITION_INFO_OFFSET as usize;
    let partition_table_offset = info + 0x100; // arbitrary, must point into the file
    data[info..info + 4].copy_from_slice(&1u32.to_be_bytes());
    data[info + 4..info + 8].copy_from_slice(&((partition_table_offset as u32) >> 2).to_be_bytes());

    data[partition_table_offset..partition_table_offset + 4]
        .copy_from_slice(&((PARTITION_OFFSET as u32) >> 2).to_be_bytes());
    data[partition_table_offset + 4..partition_table_offset + 8]
        .copy_from_slice(&0u32.to_be_bytes());

    let title_id = [0x00, 0x01, 0x00, 0x00, 0x12, 0x34, 0x56, 0x78];
    let plaintext_title_key = [0xA5u8; 16];

    // IV for AES-CBC title key encryption is the title_id zero-padded to 16 bytes.
    let mut iv = [0u8; 16];
    iv[..8].copy_from_slice(&title_id);
    let cipher = Aes128CbcEnc::new_from_slices(&WII_COMMON_KEY.unwrap(), &iv).unwrap();
    let mut enc_key = [0u8; 16];
    cipher
        .encrypt_padded_b2b::<NoPadding>(&plaintext_title_key, &mut enc_key)
        .unwrap();

    let part_off = PARTITION_OFFSET as usize;
    data[part_off + WII_TICKET_TITLE_ID_OFFSET..part_off + WII_TICKET_TITLE_ID_OFFSET + 8]
        .copy_from_slice(&title_id);
    data[part_off + WII_TICKET_TITLE_KEY_OFFSET..part_off + WII_TICKET_TITLE_KEY_OFFSET + 16]
        .copy_from_slice(&enc_key);
    // common_key_index at 0x1F1 stays 0 (standard key).

    let do_word = (DATA_OFFSET_IN_PARTITION >> 2) as u32;
    let ds_word = (data_size >> 2) as u32;
    data[part_off + WII_PARTITION_HEADER_DATA_OFFSET_OFFSET
        ..part_off + WII_PARTITION_HEADER_DATA_OFFSET_OFFSET + 4]
        .copy_from_slice(&do_word.to_be_bytes());
    data[part_off + WII_PARTITION_HEADER_DATA_SIZE_OFFSET
        ..part_off + WII_PARTITION_HEADER_DATA_SIZE_OFFSET + 4]
        .copy_from_slice(&ds_word.to_be_bytes());

    let data_start = part_off + DATA_OFFSET_IN_PARTITION as usize;
    for cluster in 0..n_clusters {
        let payloads: Vec<[u8; WII_SECTOR_PAYLOAD_SIZE]> = (0..64)
            .map(|sector_idx| {
                let mut p = [0u8; WII_SECTOR_PAYLOAD_SIZE];
                let seed = (cluster as u8)
                    .wrapping_mul(31)
                    .wrapping_add(sector_idx as u8);
                for (i, b) in p.iter_mut().enumerate() {
                    *b = ((i as u8).wrapping_mul(13)).wrapping_add(seed);
                }
                p
            })
            .collect();

        let regions = recompute_hash_regions(&payloads);

        for sector_idx in 0..64 {
            let mut sector = [0u8; WII_SECTOR_SIZE];
            sector[..HASH_REGION_BYTES].copy_from_slice(&regions[sector_idx]);
            sector[HASH_REGION_BYTES..].copy_from_slice(&payloads[sector_idx]);
            encrypt_sector(&mut sector, &plaintext_title_key).unwrap();

            let off =
                data_start + cluster * WII_GROUP_TOTAL_SIZE as usize + sector_idx * WII_SECTOR_SIZE;
            data[off..off + WII_SECTOR_SIZE].copy_from_slice(&sector);
        }
    }

    data
}

/// Build a fake Wii disc with one partition per `(group, type)` entry, in
/// slice order. Each partition is the image [`make_fake_wii_iso_with_partition`]
/// builds, followed by 0x5A padding up to the next partition or the disc end.
/// Returns the disc and each partition's offset, in slice order.
pub fn make_fake_wii_iso_with_partitions(partitions: &[(u8, u32)]) -> (Vec<u8>, Vec<u64>) {
    const FIRST_PARTITION_OFFSET: usize = 0x050000;
    const PARTITION_STRIDE: usize = 0x240000;
    const PARTITION_TABLE_OFFSET: usize = 0x040100;
    const GROUP_TABLE_SIZE: usize = 0x40;
    const PADDING: u8 = 0x5A;

    assert!(
        partitions
            .iter()
            .all(|&(group, _)| usize::from(group) < WII_PARTITION_GROUPS),
        "partition group out of range"
    );
    let source = make_fake_wii_iso_with_partition(1);
    let image = &source[FIRST_PARTITION_OFFSET..];
    let offsets: Vec<usize> = (0..partitions.len())
        .map(|i| FIRST_PARTITION_OFFSET + i * PARTITION_STRIDE)
        .collect();
    let disc_len = FIRST_PARTITION_OFFSET + partitions.len() * PARTITION_STRIDE;

    let mut data = vec![0u8; disc_len];
    data[..0x40000].copy_from_slice(&source[..0x40000]);
    for (i, &offset) in offsets.iter().enumerate() {
        let end = offsets.get(i + 1).copied().unwrap_or(disc_len);
        data[offset..offset + image.len()].copy_from_slice(image);
        data[offset + image.len()..end].fill(PADDING);
    }

    let info = WII_PARTITION_INFO_OFFSET as usize;
    for group in 0..WII_PARTITION_GROUPS {
        let entries: Vec<(u32, u32)> = partitions
            .iter()
            .zip(&offsets)
            .filter(|((g, _), _)| usize::from(*g) == group)
            .map(|((_, kind), &offset)| ((offset >> 2) as u32, *kind))
            .collect();
        if entries.is_empty() {
            continue;
        }
        assert!(
            entries.len() * 8 <= GROUP_TABLE_SIZE,
            "a group holds 8 partitions"
        );
        let table = PARTITION_TABLE_OFFSET + group * GROUP_TABLE_SIZE;
        let header = info + group * 8;
        data[header..header + 4].copy_from_slice(&(entries.len() as u32).to_be_bytes());
        data[header + 4..header + 8].copy_from_slice(&((table as u32) >> 2).to_be_bytes());
        for (i, (offset_word, kind)) in entries.iter().enumerate() {
            let at = table + i * 8;
            data[at..at + 4].copy_from_slice(&offset_word.to_be_bytes());
            data[at + 4..at + 8].copy_from_slice(&kind.to_be_bytes());
        }
    }

    (data, offsets.iter().map(|&offset| offset as u64).collect())
}

#[cfg(feature = "embedded-keys")]
pub(crate) use wii_cdn::{
    WiiCdnContent, WiiCdnTitle, WiiTicketMode, write_wii_cdn_title, write_wii_cdn_title_with,
};

/// Synthetic Wii CDN (NUS) title folders: a `tmd` and `cetk` with the certs
/// NUS appends, and encrypted contents named `{id:08x}`.
#[cfg(feature = "embedded-keys")]
mod wii_cdn {
    use crate::nintendo::rvl::common_keys::common_key;
    use crate::nintendo::wup::title_key_derive::derive_title_key;
    use aes::{
        Aes128,
        cipher::{BlockModeEncrypt, KeyIvInit},
    };
    use block_padding::NoPadding;
    use cbc::Encryptor;
    use sha1::{Digest, Sha1};
    use std::path::Path;

    pub(crate) const TEST_VERSION: u16 = 0x0203;
    const TICKET_TITLE_KEY: [u8; 16] = [
        0xC0, 0xDE, 0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF, 0x10, 0x32, 0x54, 0x76, 0x98,
        0xBA,
    ];
    const OTHER_TITLE_KEY: [u8; 16] = [0x5A; 16];
    const TICKET_SIZE: usize = 0x2A4;
    const TMD_HEADER_SIZE: usize = 0x1E4;
    const TMD_RECORD_SIZE: usize = 0x24;
    /// `(content id, index, size)`: ids differ from indexes, and the sizes
    /// leave the encrypted file and the 0x40 slot at different lengths.
    const CONTENTS: [(u32, u16, usize); 3] =
        [(0x0000_0000, 0, 69), (0x0000_000a, 1, 4147), (3, 2, 48)];

    #[derive(Clone, Copy)]
    pub(crate) enum WiiTicketMode {
        /// A `cetk` carrying the title key under common key 0.
        Ticket,
        /// No `cetk`; contents are encrypted under `derive_title_key(title_id)`.
        NoTicketDerivedKey,
        /// No `cetk`; contents are encrypted under a key nothing derives.
        NoTicketOtherKey,
    }

    /// One content as the dump holds it.
    pub(crate) struct WiiCdnContent {
        pub id: u32,
        /// The TMD size: the plaintext length.
        pub size: usize,
        /// The file bytes, `round_up(size, 16)` long.
        pub encrypted: Vec<u8>,
    }

    /// The bytes a conversion of the written title must carry through.
    pub(crate) struct WiiCdnTitle {
        pub title_id: u64,
        pub version: u16,
        /// The TMD body, `0x1E4 + 0x24 * n` bytes, as the head of the `tmd` file.
        pub tmd: Vec<u8>,
        /// The 0x2A4 ticket at the head of `cetk`; empty without a ticket.
        pub ticket: Vec<u8>,
        /// CA00000001, 0x400 bytes.
        pub ca_cert: Vec<u8>,
        /// CP00000004, 0x300 bytes.
        pub cp_cert: Vec<u8>,
        /// XS00000003, 0x300 bytes; empty without a ticket.
        pub xs_cert: Vec<u8>,
        pub contents: Vec<WiiCdnContent>,
    }

    fn encrypt_in_place(key: &[u8; 16], iv: &[u8; 16], data: &mut [u8]) {
        Encryptor::<Aes128>::new_from_slices(key, iv)
            .unwrap()
            .encrypt_padded::<NoPadding>(data, data.len())
            .unwrap();
    }

    fn put(buf: &mut [u8], at: usize, bytes: &[u8]) {
        buf[at..at + bytes.len()].copy_from_slice(bytes);
    }

    /// A certificate: signature type, signature, padding, issuer, key type,
    /// name, key id, key, exponent, padding. `fill` makes the signature and
    /// key bytes tell the certs apart. CA00000001 is signed RSA-4096 by
    /// Root (0x400 bytes), the others RSA-2048 by the CA (0x300 bytes).
    fn cert(issuer: &str, name: &str, fill: u8) -> Vec<u8> {
        let (sig_type, sig_len): (u32, usize) = if issuer == "Root" {
            (0x0001_0000, 0x200)
        } else {
            (0x0001_0001, 0x100)
        };
        let mut out = Vec::new();
        out.extend_from_slice(&sig_type.to_be_bytes());
        out.extend(std::iter::repeat_n(fill, sig_len));
        out.resize(out.len() + 0x3C, 0);
        let mut issuer_field = [0u8; 0x40];
        put(&mut issuer_field, 0, issuer.as_bytes());
        out.extend_from_slice(&issuer_field);
        out.extend_from_slice(&1u32.to_be_bytes());
        let mut name_field = [0u8; 0x40];
        put(&mut name_field, 0, name.as_bytes());
        out.extend_from_slice(&name_field);
        out.extend_from_slice(&u32::from(fill).to_be_bytes());
        out.extend(std::iter::repeat_n(fill ^ 0xFF, 0x100));
        out.extend_from_slice(&0x0001_0001u32.to_be_bytes());
        out.resize(out.len() + 0x34, 0);
        out
    }

    fn content_plaintext(id: u32, size: usize) -> Vec<u8> {
        (0..size)
            .map(|i| (i as u8).wrapping_mul(7).wrapping_add(id as u8) ^ 0x3C)
            .collect()
    }

    /// Write a small Wii CDN title into `dir` (created if missing) with the
    /// raw CDN names `tmd`, `cetk` (ticket mode only) and `{id:08x}`.
    pub(crate) fn write_wii_cdn_title(
        dir: &Path,
        title_id: u64,
        mode: WiiTicketMode,
    ) -> WiiCdnTitle {
        write_wii_cdn_title_with(dir, title_id, mode, None)
    }

    /// [`write_wii_cdn_title`] whose content 0 holds `content0` when given.
    pub(crate) fn write_wii_cdn_title_with(
        dir: &Path,
        title_id: u64,
        mode: WiiTicketMode,
        content0: Option<&[u8]>,
    ) -> WiiCdnTitle {
        std::fs::create_dir_all(dir).unwrap();
        let title_key = match mode {
            WiiTicketMode::Ticket => TICKET_TITLE_KEY,
            WiiTicketMode::NoTicketDerivedKey => derive_title_key(title_id).unwrap(),
            WiiTicketMode::NoTicketOtherKey => OTHER_TITLE_KEY,
        };

        let ca_cert = cert("Root", "CA00000001", 0xA1);
        let cp_cert = cert("Root-CA00000001", "CP00000004", 0xC2);
        let xs_cert = cert("Root-CA00000001", "XS00000003", 0x53);
        assert_eq!(
            (ca_cert.len(), cp_cert.len(), xs_cert.len()),
            (0x400, 0x300, 0x300)
        );

        let mut tmd = vec![0u8; TMD_HEADER_SIZE + CONTENTS.len() * TMD_RECORD_SIZE];
        tmd[0..4].copy_from_slice(&0x0001_0001u32.to_be_bytes());
        tmd[4..0x104].fill(0x66);
        put(&mut tmd, 0x140, b"Root-CA00000001-CP00000004");
        put(&mut tmd, 0x184, &0x0000_0001_0000_0023u64.to_be_bytes());
        tmd[0x18C..0x194].copy_from_slice(&title_id.to_be_bytes());
        put(&mut tmd, 0x19C, &1u16.to_be_bytes());
        tmd[0x1DC..0x1DE].copy_from_slice(&TEST_VERSION.to_be_bytes());
        tmd[0x1DE..0x1E0].copy_from_slice(&(CONTENTS.len() as u16).to_be_bytes());

        let mut contents = Vec::new();
        for (slot, &(id, index, size)) in CONTENTS.iter().enumerate() {
            let plain = match content0 {
                Some(bytes) if index == 0 => bytes.to_vec(),
                _ => content_plaintext(id, size),
            };
            let size = plain.len();
            let digest: [u8; 20] = Sha1::digest(&plain).into();
            let at = TMD_HEADER_SIZE + slot * TMD_RECORD_SIZE;
            tmd[at..at + 4].copy_from_slice(&id.to_be_bytes());
            tmd[at + 4..at + 6].copy_from_slice(&index.to_be_bytes());
            tmd[at + 6..at + 8].copy_from_slice(&1u16.to_be_bytes());
            tmd[at + 8..at + 16].copy_from_slice(&(size as u64).to_be_bytes());
            tmd[at + 16..at + 36].copy_from_slice(&digest);

            let mut encrypted = plain;
            encrypted.resize(size.next_multiple_of(16), 0);
            let mut iv = [0u8; 16];
            iv[..2].copy_from_slice(&index.to_be_bytes());
            encrypt_in_place(&title_key, &iv, &mut encrypted);
            std::fs::write(dir.join(format!("{id:08x}")), &encrypted).unwrap();
            contents.push(WiiCdnContent {
                id,
                size,
                encrypted,
            });
        }
        let mut tmd_file = tmd.clone();
        tmd_file.extend_from_slice(&cp_cert);
        tmd_file.extend_from_slice(&ca_cert);
        std::fs::write(dir.join("tmd"), tmd_file).unwrap();

        let (ticket, xs_cert) = if matches!(mode, WiiTicketMode::Ticket) {
            let mut ticket = vec![0u8; TICKET_SIZE];
            ticket[0..4].copy_from_slice(&0x0001_0001u32.to_be_bytes());
            ticket[4..0x104].fill(0x77);
            put(&mut ticket, 0x140, b"Root-CA00000001-XS00000003");
            ticket[0x180..0x1BC].fill(0x21);
            let mut iv = [0u8; 16];
            iv[..8].copy_from_slice(&title_id.to_be_bytes());
            let mut encrypted_key = title_key;
            encrypt_in_place(&common_key(0).unwrap().unwrap(), &iv, &mut encrypted_key);
            put(&mut ticket, 0x1BF, &encrypted_key);
            put(&mut ticket, 0x1D0, &0x1122_3344_5566_7788u64.to_be_bytes());
            put(&mut ticket, 0x1D8, &0x0BAD_CAFEu32.to_be_bytes());
            put(&mut ticket, 0x1DC, &title_id.to_be_bytes());
            put(&mut ticket, 0x1E4, &0xFFFFu16.to_be_bytes());
            put(&mut ticket, 0x1E6, &TEST_VERSION.to_be_bytes());
            ticket[0x222..0x262].fill(0xFF);
            let mut cetk = ticket.clone();
            cetk.extend_from_slice(&xs_cert);
            cetk.extend_from_slice(&ca_cert);
            std::fs::write(dir.join("cetk"), cetk).unwrap();
            (ticket, xs_cert)
        } else {
            (Vec::new(), Vec::new())
        };

        WiiCdnTitle {
            title_id,
            version: TEST_VERSION,
            tmd,
            ticket,
            ca_cert,
            cp_cert,
            xs_cert,
            contents,
        }
    }

    #[test]
    fn the_fixture_writes_what_a_wii_cdn_dump_holds() {
        let dir = tempfile::tempdir().unwrap();
        let title = write_wii_cdn_title(dir.path(), 0x0001_0001_5241_4241, WiiTicketMode::Ticket);
        let parsed = crate::nintendo::rvl::models::tmd::WiiTmd::parse(&title.tmd).unwrap();
        assert_eq!(parsed.title_id, title.title_id);
        assert_eq!(parsed.title_version, TEST_VERSION);
        let sizes: Vec<_> = parsed
            .contents
            .iter()
            .map(|c| (c.content_id, c.index, c.size))
            .collect();
        assert_eq!(sizes, [(0, 0, 69), (0xa, 1, 4147), (3, 2, 48)]);
        assert_eq!(
            std::fs::read(dir.path().join("tmd")).unwrap().len(),
            title.tmd.len() + 0x700
        );
        assert_eq!(
            std::fs::read(dir.path().join("cetk")).unwrap().len(),
            0x2A4 + 0x700
        );
        for content in &title.contents {
            let file = std::fs::read(dir.path().join(format!("{:08x}", content.id))).unwrap();
            assert_eq!(file, content.encrypted);
            assert_eq!(file.len(), content.size.next_multiple_of(16));
        }
    }
}
