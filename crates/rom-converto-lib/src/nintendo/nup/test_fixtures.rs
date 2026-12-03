//! Synthetic NUP containers for the codec tests, plus helpers that patch
//! a written container while keeping its TOC hash valid.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};

use super::format::{SUPERBLOCK_SIZE, sha256};
use super::{NupKind, NupPackageSpec, NupWriter, TreeNode};
use crate::util::CancelToken;

/// A package spec with the bytes of each of its files.
pub struct Pkg {
    pub spec: NupPackageSpec,
    pub files: Vec<(String, Vec<u8>)>,
}

/// A package of `kind` holding `files`; parent directories are implied.
pub fn pkg(kind: NupKind, title_id: u64, files: &[(&str, &[u8])]) -> Pkg {
    Pkg {
        spec: NupPackageSpec {
            title_id,
            version: 0,
            kind,
            standalone: false,
            meta: Vec::new(),
            tree: files
                .iter()
                .map(|(path, data)| TreeNode {
                    path: (*path).to_owned(),
                    size: Some(data.len() as u64),
                })
                .collect(),
        },
        files: files
            .iter()
            .map(|(path, data)| ((*path).to_owned(), data.to_vec()))
            .collect(),
    }
}

/// Writes `pkgs` into a temp file, every file in declaration order.
pub fn write(pkgs: Vec<Pkg>) -> File {
    let (specs, data): (Vec<_>, Vec<_>) = pkgs.into_iter().map(|p| (p.spec, p.files)).unzip();
    let (mut writer, ids) = NupWriter::create(tempfile::tempfile().unwrap(), specs, 3).unwrap();
    for (files, ids) in data.iter().zip(ids) {
        for (path, id) in ids {
            let bytes = &files.iter().find(|(p, _)| *p == path).unwrap().1;
            writer
                .write_file(id, &mut bytes.as_slice(), &CancelToken::new())
                .unwrap();
        }
    }
    writer.finish().unwrap()
}

/// Bytes that zstd shrinks well.
pub fn compressible(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i / 64 % 7) as u8).collect()
}

/// Bytes that zstd cannot shrink.
pub fn noise(len: usize, mut seed: u64) -> Vec<u8> {
    (0..len)
        .map(|_| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as u8
        })
        .collect()
}

pub fn read_all(file: &mut File) -> Vec<u8> {
    let mut bytes = Vec::new();
    file.seek(SeekFrom::Start(0)).unwrap();
    file.read_to_end(&mut bytes).unwrap();
    bytes
}

pub fn patch(file: &mut File, offset: u64, bytes: &[u8]) {
    file.seek(SeekFrom::Start(offset)).unwrap();
    file.write_all(bytes).unwrap();
}

/// Applies `edit` to the TOC and stores its new SHA-256 in the superblock.
pub fn patch_toc(file: &mut File, edit: impl FnOnce(&mut Vec<u8>)) {
    let all = read_all(file);
    let toc_size = u64::from_le_bytes(all[0x10..0x18].try_into().unwrap()) as usize;
    let mut toc = all[SUPERBLOCK_SIZE..SUPERBLOCK_SIZE + toc_size].to_vec();
    edit(&mut toc);
    patch(file, 0x18, &sha256(&toc));
    patch(file, SUPERBLOCK_SIZE as u64, &toc);
}

/// Offset of file record `index` inside the TOC.
pub fn file_record(toc: &[u8], index: usize) -> usize {
    let packages = u32::from_le_bytes(toc[4..8].try_into().unwrap()) as usize;
    let dirs = u64::from_le_bytes(toc[8..16].try_into().unwrap()) as usize;
    0x30 + packages * 0x40 + dirs * 0x18 + index * 0x50
}

/// Replaces the first occurrence of `from` in the TOC string pool.
pub fn rename_in_pool(toc: &mut [u8], from: &[u8], to: &[u8]) {
    let pool = u64::from_le_bytes(toc[0x18..0x20].try_into().unwrap()) as usize;
    let at = pool
        + toc[pool..]
            .windows(from.len())
            .position(|w| w == from)
            .unwrap();
    toc[at..at + to.len()].copy_from_slice(to);
}
