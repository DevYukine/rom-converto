//! Wii partition FST walker.
//!
//! Same shape as the GameCube FST in [`crate::nintendo::dol::fst`] but
//! file/dir offsets are stored as `u32 >> 2`, so they are shifted back to
//! byte offsets before returning them. Sizes are stored as raw bytes.

use anyhow::{Result, anyhow};
use byteorder::{BE, ReadBytesExt};
use std::io::Cursor;

use crate::nintendo::dol::fst::MAX_PATH_BYTES;
use crate::util::bytes::cstr_shift_jis;

pub const FST_ENTRY_SIZE: usize = 0x0C;

/// One entry from a Wii partition FST: a file with its byte offset and size, or a directory.
#[derive(Debug, Clone)]
pub enum FstNode {
    File {
        path: String,
        offset: u64,
        size: u64,
    },
    Directory {
        path: String,
    },
}

/// Walks a Wii partition FST and returns every file and directory entry, with file offsets shifted back to byte units.
pub fn list_files(fst: &[u8]) -> Result<Vec<FstNode>> {
    if fst.len() < FST_ENTRY_SIZE {
        return Err(anyhow!("Wii FST too small"));
    }
    let root_type = fst[0];
    if root_type != 1 {
        return Err(anyhow!("Wii FST root is not a directory"));
    }
    let total_entries = read_u32_be(fst, 0x08)? as usize;
    if total_entries == 0 || total_entries.saturating_mul(FST_ENTRY_SIZE) > fst.len() {
        return Err(anyhow!("Wii FST total_entries overflows buffer"));
    }
    let string_table_start = total_entries * FST_ENTRY_SIZE;
    let string_table = &fst[string_table_start..];

    let mut out = Vec::new();
    let mut dir_stack: Vec<(usize, String)> = vec![(total_entries, String::new())];

    let mut path_bytes = 0usize;
    let mut idx = 1usize;
    while idx < total_entries {
        let off = idx * FST_ENTRY_SIZE;
        let kind = fst[off];
        let name_offset =
            (u32::from_be_bytes([0, fst[off + 1], fst[off + 2], fst[off + 3]])) as usize;
        let name = read_c_string(string_table, name_offset);

        while let Some(&(end, _)) = dir_stack.last() {
            if idx >= end && dir_stack.len() > 1 {
                dir_stack.pop();
            } else {
                break;
            }
        }
        let parent_path = &dir_stack
            .last()
            .expect("dir_stack always has the root entry, only popped while len() > 1")
            .1;
        let full_path = if parent_path.is_empty() {
            name.clone()
        } else {
            format!("{parent_path}/{name}")
        };
        path_bytes += full_path.len();
        if path_bytes > MAX_PATH_BYTES {
            return Err(anyhow!(
                "Wii FST paths take more than {MAX_PATH_BYTES} bytes"
            ));
        }

        if kind == 0 {
            // Wii files: data_offset is u32 shifted left by 2 to get
            // bytes; size is raw byte count.
            let file_offset = (read_u32_be(fst, off + 4)? as u64) << 2;
            let size = read_u32_be(fst, off + 8)? as u64;
            out.push(FstNode::File {
                path: full_path,
                offset: file_offset,
                size,
            });
            idx += 1;
        } else {
            let next_index = read_u32_be(fst, off + 8)? as usize;
            out.push(FstNode::Directory {
                path: full_path.clone(),
            });
            dir_stack.push((next_index, full_path));
            idx += 1;
        }
    }

    Ok(out)
}

/// Looks up a file by exact path and returns its `(offset, size)` in bytes.
pub fn find_file(fst: &[u8], path: &str) -> Result<Option<(u64, u64)>> {
    for node in list_files(fst)? {
        if let FstNode::File {
            path: p,
            offset,
            size,
        } = node
            && p == path
        {
            return Ok(Some((offset, size)));
        }
    }
    Ok(None)
}

fn read_u32_be(buf: &[u8], offset: usize) -> Result<u32> {
    if offset + 4 > buf.len() {
        return Err(anyhow!("Wii FST read out of bounds at {offset}"));
    }
    let mut cur = Cursor::new(&buf[offset..]);
    Ok(cur.read_u32::<BE>()?)
}

fn read_c_string(table: &[u8], offset: usize) -> String {
    // FST entry names are Shift-JIS regardless of disc region.
    table.get(offset..).map(cstr_shift_jis).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn build_fst() -> Vec<u8> {
        let total_entries: u32 = 2;
        let string_table = b"opening.bnr\0";
        let mut entries: Vec<u8> = Vec::new();

        // Root
        entries.push(1);
        entries.extend_from_slice(&[0, 0, 0]);
        entries.extend_from_slice(&[0, 0, 0, 0]);
        entries.extend_from_slice(&total_entries.to_be_bytes());

        // opening.bnr: name_offset=0, raw_offset=0x10000>>2=0x4000, size=0x1840
        let raw_offset: u32 = 0x10000;
        let shifted: u32 = raw_offset >> 2;
        let size: u32 = 0x1840;
        entries.push(0);
        entries.extend_from_slice(&[0, 0, 0]);
        entries.extend_from_slice(&shifted.to_be_bytes());
        entries.extend_from_slice(&size.to_be_bytes());

        let mut buf = Vec::new();
        buf.write_all(&entries).unwrap();
        buf.write_all(string_table).unwrap();
        buf
    }

    #[test]
    fn lists_files_with_shifted_offsets() {
        let fst = build_fst();
        let nodes = list_files(&fst).unwrap();
        assert_eq!(nodes.len(), 1);
        match &nodes[0] {
            FstNode::File { path, offset, size } => {
                assert_eq!(path, "opening.bnr");
                assert_eq!(*offset, 0x10000);
                assert_eq!(*size, 0x1840);
            }
            _ => panic!("expected file"),
        }
    }

    #[test]
    fn entries_repeating_one_huge_name_are_refused() {
        const ENTRIES: u32 = 80;
        let mut fst = vec![0u8; ENTRIES as usize * FST_ENTRY_SIZE];
        fst[0] = 1;
        fst[8..12].copy_from_slice(&ENTRIES.to_be_bytes());
        fst.resize(fst.len() + 1024 * 1024, b'a');
        assert!(list_files(&fst).is_err());
    }

    #[test]
    fn finds_file_by_path() {
        let fst = build_fst();
        let found = find_file(&fst, "opening.bnr").unwrap();
        assert_eq!(found, Some((0x10000, 0x1840)));
    }
}
