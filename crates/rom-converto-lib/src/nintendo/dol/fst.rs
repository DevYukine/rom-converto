//! GameCube / Wii File String Table (FST) walker.
//!
//! The FST is a flat array of 0x0C-byte records followed by a packed
//! string table. Record 0 is the root directory; its `size` field is
//! the total record count, which gives us the string-table offset.
//!
//! Reference: yagcd.chadderz.co.uk section "FST format".

use crate::util::bytes::cstr_shift_jis;
use anyhow::{Result, anyhow};
use byteorder::{BE, ReadBytesExt};
use std::io::Cursor;

pub const FST_ENTRY_SIZE: usize = 0x0C;

/// The paths of a real disc take a few megabytes. A crafted table can repeat
/// one long name in every entry, or nest directories, to need far more.
pub(crate) const MAX_PATH_BYTES: usize = 64 * 1024 * 1024;

/// One entry decoded from an FST: a file with its data offset and size,
/// or a directory (its extent is only used internally while walking).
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

/// Walks a GameCube FST and returns every file and directory it contains,
/// with paths joined by the parent directories found along the way.
pub fn list_files(fst: &[u8]) -> Result<Vec<FstNode>> {
    if fst.len() < FST_ENTRY_SIZE {
        return Err(anyhow!("FST too small"));
    }

    let root_type = fst[0];
    if root_type != 1 {
        return Err(anyhow!("FST root entry is not a directory"));
    }
    let total_entries = read_u32_be(fst, 0x08)? as usize;
    if total_entries == 0 || total_entries.saturating_mul(FST_ENTRY_SIZE) > fst.len() {
        return Err(anyhow!("FST total_entries overflows buffer"));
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
            .expect("dir_stack starts with one entry and is only popped while len() > 1")
            .1;

        let full_path = if parent_path.is_empty() {
            name.clone()
        } else {
            format!("{parent_path}/{name}")
        };
        path_bytes += full_path.len();
        if path_bytes > MAX_PATH_BYTES {
            return Err(anyhow!("FST paths take more than {MAX_PATH_BYTES} bytes"));
        }

        if kind == 0 {
            let offset = read_u32_be(fst, off + 4)? as u64;
            let size = read_u32_be(fst, off + 8)? as u64;
            out.push(FstNode::File {
                path: full_path,
                offset,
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

fn read_u32_be(buf: &[u8], offset: usize) -> Result<u32> {
    if offset + 4 > buf.len() {
        return Err(anyhow!("FST read out of bounds at {offset}"));
    }
    let mut cur = Cursor::new(&buf[offset..]);
    Ok(cur.read_u32::<BE>()?)
}

fn read_c_string(table: &[u8], offset: usize) -> String {
    table.get(offset..).map(cstr_shift_jis).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn build_fst() -> Vec<u8> {
        let total_entries: u32 = 4;
        let string_table = b"opening.bnr\0sub\0nested\0";
        let mut entries: Vec<u8> = Vec::new();

        entries.push(1);
        entries.extend_from_slice(&[0, 0, 0]);
        entries.extend_from_slice(&[0, 0, 0, 0]);
        entries.extend_from_slice(&total_entries.to_be_bytes());

        let entry1_data_offset: u32 = 0x40000;
        let entry1_size: u32 = 0x1840;
        entries.push(0);
        entries.extend_from_slice(&[0, 0, 0]);
        entries.extend_from_slice(&entry1_data_offset.to_be_bytes());
        entries.extend_from_slice(&entry1_size.to_be_bytes());

        entries.push(1);
        entries.extend_from_slice(&[0, 0, 12]);
        entries.extend_from_slice(&[0, 0, 0, 0]);
        entries.extend_from_slice(&4u32.to_be_bytes());

        entries.push(0);
        entries.extend_from_slice(&[0, 0, 16]);
        entries.extend_from_slice(&0x50000u32.to_be_bytes());
        entries.extend_from_slice(&0x100u32.to_be_bytes());

        let mut buf = Vec::new();
        buf.write_all(&entries).unwrap();
        buf.write_all(string_table).unwrap();
        buf
    }

    #[test]
    fn lists_files_with_paths() {
        let fst = build_fst();
        let nodes = list_files(&fst).unwrap();
        assert_eq!(nodes.len(), 3);
        match &nodes[0] {
            FstNode::File { path, offset, size } => {
                assert_eq!(path, "opening.bnr");
                assert_eq!(*offset, 0x40000);
                assert_eq!(*size, 0x1840);
            }
            _ => panic!("expected file"),
        }
        match &nodes[1] {
            FstNode::Directory { path } => assert_eq!(path, "sub"),
            _ => panic!("expected dir"),
        }
        match &nodes[2] {
            FstNode::File { path, offset, size } => {
                assert_eq!(path, "sub/nested");
                assert_eq!(*offset, 0x50000);
                assert_eq!(*size, 0x100);
            }
            _ => panic!("expected nested file"),
        }
    }

    #[test]
    fn deeply_nested_directories_are_refused() {
        const ENTRIES: u32 = 1024;
        let mut fst = Vec::new();
        for _ in 0..ENTRIES {
            fst.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 0]);
            fst.extend_from_slice(&ENTRIES.to_be_bytes());
        }
        fst.resize(fst.len() + 255, b'a');
        assert!(list_files(&fst).is_err());
    }
}
