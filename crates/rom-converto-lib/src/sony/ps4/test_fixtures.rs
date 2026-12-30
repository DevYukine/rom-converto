//! Synthetic PFS images and fake-signed packages, built in memory.

use std::collections::BTreeMap;
use std::io::Write;

use super::cnt::test_fixtures::{CNT_PFS_OFFSET, Entry, build_cnt};

pub const BLOCK_SIZE: usize = 0x1000;

/// How [`build_pfs`] lays an image out.
#[derive(Clone, Copy, Default)]
pub struct Layout {
    /// 0x20-byte signatures before every block pointer.
    pub signed: bool,
    /// Leaves a gap after every file block, so files need block pointers.
    pub scattered: bool,
    /// Sets the compressed flag on every file.
    pub compressed: bool,
}

struct Node {
    is_dir: bool,
    data: Vec<u8>,
}

fn dirent(inode: usize, kind: u32, name: &str) -> Vec<u8> {
    let record_len = (0x10 + name.len() + 1).next_multiple_of(8);
    let mut out = Vec::new();
    for value in [inode as u32, kind, name.len() as u32, record_len as u32] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(name.as_bytes());
    out.resize(record_len, 0);
    out
}

fn dir_data(inode: usize, parent: usize, children: &[(usize, bool, String)]) -> Vec<u8> {
    let mut records = vec![dirent(inode, 4, "."), dirent(parent, 5, "..")];
    for (child, is_dir, name) in children {
        records.push(dirent(*child, if *is_dir { 3 } else { 2 }, name));
    }
    let mut out = Vec::new();
    for record in records {
        let left = BLOCK_SIZE - out.len() % BLOCK_SIZE;
        if record.len() > left {
            out.resize(out.len() + left, 0);
        }
        out.extend_from_slice(&record);
    }
    out.resize(out.len().next_multiple_of(BLOCK_SIZE), 0);
    out
}

/// Builds a plaintext PFS image holding `files`, given as paths below
/// `uroot`.
pub fn build_pfs(files: &[(&str, &[u8])], layout: Layout) -> Vec<u8> {
    // Inode 0 is the super root and inode 1 is uroot.
    let mut nodes = vec![
        Node {
            is_dir: true,
            data: Vec::new(),
        },
        Node {
            is_dir: true,
            data: Vec::new(),
        },
    ];
    let mut dirs = BTreeMap::from([(String::new(), 1usize)]);
    let mut parents = BTreeMap::from([(1usize, 0usize)]);
    let mut children: BTreeMap<usize, Vec<(usize, bool, String)>> =
        BTreeMap::from([(0, vec![(1, true, "uroot".to_string())]), (1, Vec::new())]);
    for (path, data) in files {
        let mut parent = 1;
        let mut prefix = String::new();
        let mut parts: Vec<&str> = path.split('/').collect();
        let name = parts.pop().unwrap();
        for part in parts {
            prefix = format!("{prefix}{part}/");
            parent = *dirs.entry(prefix.clone()).or_insert_with(|| {
                nodes.push(Node {
                    is_dir: true,
                    data: Vec::new(),
                });
                let index = nodes.len() - 1;
                children
                    .get_mut(&parent)
                    .unwrap()
                    .push((index, true, part.to_string()));
                children.insert(index, Vec::new());
                parents.insert(index, parent);
                index
            });
        }
        nodes.push(Node {
            is_dir: false,
            data: data.to_vec(),
        });
        children
            .get_mut(&parent)
            .unwrap()
            .push((nodes.len() - 1, false, name.to_string()));
    }
    for (&index, children) in &children {
        let parent = parents.get(&index).copied().unwrap_or(0);
        nodes[index].data = dir_data(index, parent, children);
    }

    let pointer_len = if layout.signed { 0x24 } else { 4 };
    let record_len = 0x64 + 17 * pointer_len;
    let inode_blocks = nodes.len().div_ceil(BLOCK_SIZE / record_len);
    let mut image = vec![0u8; (1 + inode_blocks) * BLOCK_SIZE];

    let pointer = |block: u32| {
        let mut out = vec![0xEE; pointer_len - 4];
        out.extend_from_slice(&block.to_le_bytes());
        out
    };
    let push_block = |image: &mut Vec<u8>, data: &[u8]| {
        let block = (image.len() / BLOCK_SIZE) as u32;
        image.extend_from_slice(data);
        image.resize(image.len().next_multiple_of(BLOCK_SIZE), 0);
        block
    };
    let push_pointers = |image: &mut Vec<u8>, blocks: &[u32]| {
        let table: Vec<u8> = blocks.iter().flat_map(|&block| pointer(block)).collect();
        push_block(image, &table)
    };

    for (index, node) in nodes.iter().enumerate() {
        let blocks: Vec<u32> = node
            .data
            .chunks(BLOCK_SIZE)
            .map(|chunk| {
                let block = push_block(&mut image, chunk);
                if layout.scattered && !node.is_dir {
                    push_block(&mut image, &[0xDD; BLOCK_SIZE]);
                }
                block
            })
            .collect();

        let mut pointers = [0u32; 17];
        if layout.scattered && !node.is_dir {
            let per_block = BLOCK_SIZE / pointer_len;
            for (slot, &block) in pointers.iter_mut().zip(blocks.iter().take(12)) {
                *slot = block;
            }
            let rest = blocks.get(12..).unwrap_or_default();
            let (single, double) = rest.split_at(rest.len().min(per_block));
            if !single.is_empty() {
                pointers[12] = push_pointers(&mut image, single);
            }
            if !double.is_empty() {
                let tables: Vec<u32> = double
                    .chunks(per_block)
                    .map(|blocks| push_pointers(&mut image, blocks))
                    .collect();
                pointers[13] = push_pointers(&mut image, &tables);
            }
        } else {
            pointers[0] = blocks.first().copied().unwrap_or(0);
            pointers[1] = u32::MAX;
        }

        let mut record = vec![0u8; 0x64];
        let mode: u16 = if node.is_dir { 0x4000 } else { 0x8000 };
        record[0..2].copy_from_slice(&mode.to_le_bytes());
        let compressed = layout.compressed && !node.is_dir;
        record[4..8].copy_from_slice(&u32::from(compressed).to_le_bytes());
        record[8..0x10].copy_from_slice(&(node.data.len() as u64).to_le_bytes());
        record[0x60..0x64].copy_from_slice(&(blocks.len() as u32).to_le_bytes());
        for block in pointers {
            record.extend_from_slice(&pointer(block));
        }
        let per_block = BLOCK_SIZE / record_len;
        let at = (1 + index / per_block) * BLOCK_SIZE + (index % per_block) * record_len;
        image[at..at + record_len].copy_from_slice(&record);
    }

    image[0x00..0x08].copy_from_slice(&1u64.to_le_bytes());
    image[0x08..0x10].copy_from_slice(&20130315u64.to_le_bytes());
    image[0x1C..0x1E].copy_from_slice(&u16::from(layout.signed).to_le_bytes());
    image[0x20..0x24].copy_from_slice(&(BLOCK_SIZE as u32).to_le_bytes());
    image[0x30..0x38].copy_from_slice(&(nodes.len() as u64).to_le_bytes());
    image[0x40..0x48].copy_from_slice(&(inode_blocks as u64).to_le_bytes());
    image
}

/// Wraps `data` in a PFSC file with 64 KiB blocks: an all-zero block becomes
/// a hole, and a block that does not shrink is stored.
pub fn build_pfsc(data: &[u8]) -> Vec<u8> {
    const PFSC_BLOCK: usize = 0x10000;
    let count = data.len().div_ceil(PFSC_BLOCK);
    let mut blocks = Vec::new();
    let mut offsets = Vec::new();
    let data_start = 0x400 + (count + 1) * 8;
    let mut offset = data_start as u64;
    for chunk in data.chunks(PFSC_BLOCK) {
        offsets.push(offset);
        let mut block = chunk.to_vec();
        block.resize(PFSC_BLOCK, 0);
        if block.iter().all(|&byte| byte == 0) {
            offset += 2 * PFSC_BLOCK as u64;
            blocks.resize(blocks.len() + 2 * PFSC_BLOCK, 0xCC);
            continue;
        }
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&block).unwrap();
        let packed = encoder.finish().unwrap();
        let stored = if packed.len() < PFSC_BLOCK {
            packed
        } else {
            block
        };
        offset += stored.len() as u64;
        blocks.extend_from_slice(&stored);
    }
    offsets.push(offset);

    let mut out = vec![0u8; 0x400];
    out[0..4].copy_from_slice(b"PFSC");
    out[0x0C..0x10].copy_from_slice(&(PFSC_BLOCK as u32).to_le_bytes());
    out[0x10..0x18].copy_from_slice(&(PFSC_BLOCK as u64).to_le_bytes());
    out[0x18..0x20].copy_from_slice(&0x400u64.to_le_bytes());
    out[0x28..0x30].copy_from_slice(&(data.len() as u64).to_le_bytes());
    for offset in offsets {
        out.extend_from_slice(&offset.to_le_bytes());
    }
    out.extend_from_slice(&blocks);
    out
}

/// Places the PFS image `pfs` in a container holding `entries`.
pub fn build_package(entries: &[Entry], pfs: &[u8]) -> Vec<u8> {
    let mut out = build_cnt(0x1A, 0, entries);
    assert!(
        out.len() as u64 <= CNT_PFS_OFFSET,
        "entries reach the image"
    );
    out.resize(CNT_PFS_OFFSET as usize, 0);
    out.extend_from_slice(pfs);
    out[0x418..0x420].copy_from_slice(&(pfs.len() as u64).to_be_bytes());
    let len = out.len() as u64;
    out[0x430..0x438].copy_from_slice(&len.to_be_bytes());
    out
}

/// Primes `p` and `q` of a throwaway RSA key that takes the place of
/// `ps4_pkg_entry_key_3`.
#[cfg(feature = "embedded-keys")]
pub const TEST_ENTRY_KEY_3: [u8; 256] = hex_literal::hex!(
    "f525f348d845cae7788c98053532189e68705fcdc2af94981cf57f1750cfbe7f"
    "d22b606f65daa4c4496060ea5b7e6c32e55d8d0e91af8c3d51c6eb93b95ce531"
    "65d0f18ca1d7ca24dd3c8a982506330fff5ad7ee0bb2259a920710b9ab421bd5"
    "51dc852051fd82ade9d95c165334d389dd2cc3e9ea2cad3762498fb52b0f48a3"
    "f3e3f3d854aab0e96dcdff2c37f729f5cc78aec8d6c738ee32f0e5f47515983f"
    "e91adba09d764822d1fe432e820374d4dd855bfe30a1af5cb82d31db9e16cf25"
    "8f8a23b06e480a5560a5a8d7da9632749b04333a0e2726ae1ac908c1e7865458"
    "f1d6d286525deefde6c567becbbf5f7d2f87acfc9cd1d94175ae54af1bc15f23"
);

/// Padding bytes that are the same on every run.
#[cfg(feature = "embedded-keys")]
struct FixedRng;

#[cfg(feature = "embedded-keys")]
impl rsa::rand_core::TryRng for FixedRng {
    type Error = std::convert::Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        Ok(0xA5A5_A5A5)
    }

    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        Ok(0xA5A5_A5A5_A5A5_A5A5)
    }

    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Self::Error> {
        dst.fill(0xA5);
        Ok(())
    }
}

#[cfg(feature = "embedded-keys")]
impl rsa::rand_core::TryCryptoRng for FixedRng {}

/// How [`build_fake_signed`] derives the keys of the outer image.
#[cfg(feature = "embedded-keys")]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ImageKey {
    /// From the file system key.
    Plain,
    /// From the file system key with the image's seed in it, as header flag
    /// bit 61 asks for.
    Seeded,
}

/// A fake-signed package: the outer image and the entries flagged encrypted
/// are locked with keys wrapped the way a packaging tool wraps them, entry
/// key 3 with [`TEST_ENTRY_KEY_3`].
#[cfg(feature = "embedded-keys")]
pub fn build_fake_signed(
    mut entries: Vec<Entry>,
    mut outer: Vec<u8>,
    image_key: ImageKey,
) -> Vec<u8> {
    use aes::Aes128;
    use aes::cipher::KeyInit;
    use hmac::{Hmac, Mac};
    use rsa::{BoxedUint, Pkcs1v15Encrypt, PrivateKey, PublicKey};
    use sha2::{Digest, Sha256};
    use xts_mode::{Xts128, get_tweak_default};

    use super::crypto::PKG_IMAGE_KEY;
    use crate::util::aes::aes128_cbc_encrypt_nopad;
    use crate::util::bytes::u32_be;

    const ENTRY_KEY: [u8; 32] = [0x33; 32];
    const FILE_SYSTEM_KEY: [u8; 32] = [0x77; 32];
    const SEED: [u8; 16] = [0x5E; 16];

    let wrap = |primes: [u8; 256], data: &[u8]| {
        let key = PrivateKey::from_p_q(
            BoxedUint::from_be_slice_vartime(&primes[..128]),
            BoxedUint::from_be_slice_vartime(&primes[128..]),
            BoxedUint::from(65537u32),
        )
        .unwrap();
        PublicKey::from(&key)
            .encrypt(&mut FixedRng, Pkcs1v15Encrypt, data)
            .unwrap()
    };

    let mode = u16::from_le_bytes([outer[0x1C], outer[0x1D]]) | 0x4;
    outer[0x1C..0x1E].copy_from_slice(&mode.to_le_bytes());
    outer[0x370..0x380].copy_from_slice(&SEED);
    let hmac = |key: &[u8], message: &[u8]| {
        <Hmac<Sha256> as KeyInit>::new_from_slice(key)
            .unwrap()
            .chain_update(message)
            .finalize()
            .into_bytes()
    };
    let key = match image_key {
        ImageKey::Plain => FILE_SYSTEM_KEY.to_vec(),
        ImageKey::Seeded => hmac(&FILE_SYSTEM_KEY, &SEED).to_vec(),
    };
    let secret = hmac(&key, &[&[1, 0, 0, 0], &SEED[..]].concat());
    let cipher = |half: &[u8]| Aes128::new_from_slice(half).unwrap();
    Xts128::new(cipher(&secret[16..]), cipher(&secret[..16])).encrypt_area(
        &mut outer[BLOCK_SIZE..],
        0x1000,
        (BLOCK_SIZE / 0x1000) as u128,
        get_tweak_default,
    );

    let mut entry_keys = vec![0u8; 0x20 + 7 * 0x20 + 7 * 256];
    entry_keys[0x400..0x500].copy_from_slice(&wrap(TEST_ENTRY_KEY_3, &ENTRY_KEY));
    entries.insert(
        0,
        Entry {
            id: 0x10,
            name: None,
            data: entry_keys,
            encrypted: false,
        },
    );
    entries.insert(
        1,
        Entry {
            id: 0x20,
            name: None,
            data: wrap(PKG_IMAGE_KEY.unwrap(), &FILE_SYSTEM_KEY),
            encrypted: true,
        },
    );

    // An encrypted payload is stored padded; its record keeps the true size.
    let sizes: Vec<usize> = entries.iter().map(|entry| entry.data.len()).collect();
    for entry in entries.iter_mut().filter(|entry| entry.encrypted) {
        entry.data.resize(entry.data.len().next_multiple_of(16), 0);
    }
    let mut package = build_package(&entries, &outer);
    if image_key == ImageKey::Seeded {
        package[0x408] = 0x20;
    }
    let table = u32_be(&package, 0x18) as usize;
    let count = u32_be(&package, 0x10) as usize;
    // Record 0 is the name table, which the builder adds.
    for (index, size) in (1..count).zip(sizes) {
        let at = table + index * 0x20;
        package[at + 0x14..at + 0x18].copy_from_slice(&(size as u32).to_be_bytes());
        if u32_be(&package, at + 8) & 0x8000_0000 == 0 {
            continue;
        }
        package[at + 12..at + 16].copy_from_slice(&(3u32 << 12).to_be_bytes());
        let record = package[at..at + 0x20].to_vec();
        let secret = Sha256::new()
            .chain_update(&record)
            .chain_update(ENTRY_KEY)
            .finalize();
        let offset = u32_be(&record, 0x10) as usize;
        let size = (u32_be(&record, 0x14) as usize).next_multiple_of(16);
        aes128_cbc_encrypt_nopad(
            secret[16..].try_into().unwrap(),
            secret[..16].try_into().unwrap(),
            &mut package[offset..offset + size],
        )
        .unwrap();
    }
    package
}
