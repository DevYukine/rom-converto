//! Streaming ZArchive (`.zar`) reader.
//!
//! The offset records, name table, and file tree are loaded into memory
//! on [`ZarReader::open`] (they are a few bytes per entry); block
//! payloads stay on disk and are decompressed on demand. There is no
//! block cache: conversions read each file once, front to back.

use super::format::{
    COMPRESSED_BLOCK_SIZE, CompressionOffsetRecord, ENTRIES_PER_OFFSET_RECORD,
    FILE_DIRECTORY_ENTRY_SIZE, FOOTER_SIZE, FileDirectoryEntry, Footer, OFFSET_RECORD_SIZE,
    Section, ZarError, ZarResult, decode_name_len, split_path,
};
use crate::util::CancelToken;
use crate::util::Cancelled;
use crate::util::extent_end;
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom, Write};

/// Largest offset record, name or file tree section read into memory. A
/// title with a million files stays below it.
const MAX_SECTION_BYTES: u64 = 64 << 20;

/// Most memory [`ZarReader::entries`] takes. A few nested directories that
/// share a long name would otherwise expand without a bound.
const MAX_LISTING_BYTES: usize = 64 << 20;

/// One node of the file tree paired with its full path from the root.
#[derive(Debug, Clone)]
pub struct ZarEntry {
    /// Slash-separated path, root excluded.
    pub path: String,
    /// Index into the file tree, usable with [`ZarReader::read_file`].
    pub index: u32,
    pub is_file: bool,
    /// Offset in the logical concatenated data stream; 0 for
    /// directories.
    pub offset: u64,
    pub size: u64,
}

/// Reader over a ZArchive container.
pub struct ZarReader<R: Read + Seek> {
    inner: R,
    footer: Footer,
    records: Vec<CompressionOffsetRecord>,
    names: Vec<u8>,
    tree: Vec<FileDirectoryEntry>,
    block_count: u64,
}

impl<R: Read + Seek> ZarReader<R> {
    /// Parse the footer and load the offset records, name table, and
    /// file tree.
    pub fn open(mut inner: R) -> ZarResult<Self> {
        let file_size = inner.seek(SeekFrom::End(0))?;
        if file_size < FOOTER_SIZE as u64 {
            return Err(ZarError::TooSmall(file_size));
        }
        inner.seek(SeekFrom::Start(file_size - FOOTER_SIZE as u64))?;
        let mut raw = [0u8; FOOTER_SIZE];
        inner.read_exact(&mut raw)?;
        let footer = Footer::from_bytes(&raw)?;

        if footer.total_size != file_size {
            return Err(ZarError::SizeMismatch {
                declared: footer.total_size,
                actual: file_size,
            });
        }
        for (name, section) in footer.sections() {
            if section
                .offset
                .checked_add(section.size)
                .is_none_or(|end| end > file_size)
            {
                return Err(ZarError::SectionOutOfBounds {
                    name,
                    offset: section.offset,
                    size: section.size,
                });
            }
        }

        let records = read_table::<_, OFFSET_RECORD_SIZE, _>(
            &mut inner,
            "offset records",
            footer.offset_records,
            CompressionOffsetRecord::from_bytes,
        )?;
        if records.is_empty() && footer.compressed_data.size > 0 {
            return Err(ZarError::BadSectionLength {
                name: "offset records",
                len: 0,
            });
        }

        let names = read_section(&mut inner, "names", footer.names)?;

        let tree = read_table::<_, FILE_DIRECTORY_ENTRY_SIZE, _>(
            &mut inner,
            "file tree",
            footer.file_tree,
            FileDirectoryEntry::from_bytes,
        )?;
        if tree.is_empty() {
            return Err(ZarError::BadSectionLength {
                name: "file tree",
                len: 0,
            });
        }

        let block_count = count_blocks(&records, footer.compressed_data.size);
        Ok(Self {
            inner,
            footer,
            records,
            names,
            tree,
            block_count,
        })
    }

    /// The archive's parsed footer.
    pub fn footer(&self) -> &Footer {
        &self.footer
    }

    /// Index of the root directory.
    pub fn root(&self) -> u32 {
        0
    }

    /// Fetch one file-tree node.
    pub fn entry(&self, index: u32) -> ZarResult<FileDirectoryEntry> {
        self.tree
            .get(index as usize)
            .copied()
            .ok_or(ZarError::BadNodeIndex(index))
    }

    /// Resolve `path` to a node index. Components split on `/` or `\`
    /// and match case-insensitively over ASCII, as the reference reader
    /// does.
    pub fn lookup(&self, path: &str) -> ZarResult<u32> {
        let mut node = self.root();
        for component in split_path(path) {
            let entry = self.entry(node)?;
            if entry.is_file() {
                return Err(ZarError::PathThroughFile(path.to_string()));
            }
            node = self
                .children(node, &entry)?
                .find(|&index| {
                    self.name_of(index)
                        .is_ok_and(|name| name.eq_ignore_ascii_case(component.as_bytes()))
                })
                .ok_or_else(|| ZarError::NotFound(path.to_string()))?;
        }
        Ok(node)
    }

    /// Every entry below the root, breadth-first, with full paths.
    pub fn entries(&self) -> ZarResult<Vec<ZarEntry>> {
        self.entries_within(MAX_LISTING_BYTES)
    }

    fn entries_within(&self, max_bytes: usize) -> ZarResult<Vec<ZarEntry>> {
        let mut bytes = 0;
        // Doubles as the queue of folders to list, so no path is held twice.
        let mut out: Vec<ZarEntry> = Vec::new();
        let mut cursor = 0usize;
        let (mut index, mut prefix) = (self.root(), String::new());
        loop {
            let entry = self.entry(index)?;
            let children = if entry.is_file() {
                0..0
            } else {
                self.children(index, &entry)?
            };
            for child in children {
                let child_entry = self.entry(child)?;
                let name = String::from_utf8(self.name_of(child)?.to_vec()).map_err(|_| {
                    ZarError::CorruptStructure("entry name is not valid UTF-8".into())
                })?;
                let path = if prefix.is_empty() {
                    name
                } else {
                    format!("{prefix}/{name}")
                };
                bytes += size_of::<ZarEntry>() + path.len();
                if bytes > max_bytes {
                    return Err(ZarError::CorruptStructure(
                        "the file tree expands to too many paths".into(),
                    ));
                }
                out.push(ZarEntry {
                    path,
                    index: child,
                    is_file: child_entry.is_file(),
                    offset: if child_entry.is_file() {
                        child_entry.file_offset()
                    } else {
                        0
                    },
                    size: if child_entry.is_file() {
                        child_entry.file_size()
                    } else {
                        0
                    },
                });
            }
            // `children()` already rejects a range that doesn't start
            // after its own node, which rules out cycles; this is a
            // belt-and-suspenders cap on overlapping ranges blowing up
            // the traversal.
            if out.len() >= self.tree.len() {
                return Err(ZarError::CorruptStructure(format!(
                    "file tree traversal visited more than the {} nodes present",
                    self.tree.len()
                )));
            }
            let Some(next) = out[cursor..].iter().position(|entry| !entry.is_file) else {
                return Ok(out);
            };
            cursor += next + 1;
            index = out[cursor - 1].index;
            prefix.clone_from(&out[cursor - 1].path);
        }
    }

    /// Number of 64 KiB blocks in the compressed-data section.
    pub fn block_count(&self) -> u64 {
        self.block_count
    }

    /// Read one block's payload without decompressing it. The bool is
    /// set when the block was stored raw, meaning the payload is
    /// already the plain 65536 bytes.
    pub fn read_block_raw(&mut self, index: u64) -> ZarResult<(Vec<u8>, bool)> {
        let (offset, size) = self.block_location(index)?;
        self.inner.seek(SeekFrom::Start(offset))?;
        let mut payload = vec![0u8; size];
        self.inner.read_exact(&mut payload)?;
        Ok((payload, size == COMPRESSED_BLOCK_SIZE))
    }

    /// Read and decompress one block.
    pub fn read_block(&mut self, index: u64) -> ZarResult<Vec<u8>> {
        let (payload, stored_raw) = self.read_block_raw(index)?;
        decompress_block(&payload, stored_raw)
    }

    /// Read a byte range of file node `index` without materializing the file.
    /// The range is relative to the file and must be entirely in bounds.
    pub fn read_file_range<W: Write>(
        &mut self,
        index: u32,
        offset: u64,
        length: u64,
        out: &mut W,
    ) -> ZarResult<u64> {
        let entry = self.entry(index)?;
        if !entry.is_file() {
            return Err(ZarError::NotAFile(index));
        }
        let size = entry.file_size();
        if extent_end(offset, length, size).is_none() {
            return Err(ZarError::CorruptStructure(
                "file range extends past end of file".to_string(),
            ));
        }
        let mut raw_offset = entry
            .file_offset()
            .checked_add(offset)
            .ok_or_else(|| ZarError::CorruptStructure("file range offset overflow".to_string()))?;
        let mut remaining = length;
        while remaining > 0 {
            let block_offset = (raw_offset % COMPRESSED_BLOCK_SIZE as u64) as usize;
            let step = remaining.min((COMPRESSED_BLOCK_SIZE - block_offset) as u64) as usize;
            let block = self.read_block(raw_offset / COMPRESSED_BLOCK_SIZE as u64)?;
            out.write_all(&block[block_offset..block_offset + step])?;
            raw_offset = raw_offset.checked_add(step as u64).ok_or_else(|| {
                ZarError::CorruptStructure("file range offset overflow".to_string())
            })?;
            remaining -= step as u64;
        }
        Ok(length)
    }

    /// Stream the contents of file node `index` to `out`, returning the
    /// number of bytes written.
    pub fn read_file<W: Write>(&mut self, index: u32, out: &mut W) -> ZarResult<u64> {
        let size = self.entry(index)?.file_size();
        self.read_file_range(index, 0, size, out)
    }

    /// The contents of the file at `path`, or `None` when it is missing,
    /// unreadable or over `max` bytes.
    pub fn read_small_file(&mut self, path: &str, max: u64) -> Option<Vec<u8>> {
        let index = self.lookup(path).ok()?;
        let entry = self.entry(index).ok()?;
        if !entry.is_file() || entry.file_size() > max {
            return None;
        }
        let mut data = Vec::new();
        self.read_file(index, &mut data).ok()?;
        Some(data)
    }

    /// Re-hash the archive and compare against the stored digest. The
    /// hash covers every byte before the footer plus the footer itself
    /// with its hash field zeroed.
    pub fn verify_integrity(&mut self, cancel: &CancelToken) -> ZarResult<()> {
        let mut hasher = Sha256::new();
        let mut remaining = self.footer.total_size - FOOTER_SIZE as u64;
        let mut buf = vec![0u8; 1 << 20];
        self.inner.seek(SeekFrom::Start(0))?;
        while remaining > 0 {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            let take = (buf.len() as u64).min(remaining) as usize;
            self.inner.read_exact(&mut buf[..take])?;
            hasher.update(&buf[..take]);
            remaining -= take as u64;
        }
        let mut footer = self.footer;
        footer.integrity_hash = [0u8; 32];
        hasher.update(footer.to_bytes());
        if hasher.finalize().as_slice() == self.footer.integrity_hash {
            Ok(())
        } else {
            Err(ZarError::HashMismatch)
        }
    }

    /// Absolute file offset and payload size of one block, following
    /// the record's base offset plus the biased sizes ahead of it.
    fn block_location(&self, index: u64) -> ZarResult<(u64, usize)> {
        if index >= self.block_count {
            return Err(ZarError::BadBlockIndex(index));
        }
        let overflow = || ZarError::CorruptStructure(format!("block {index} location overflows"));
        let record = &self.records[(index / ENTRIES_PER_OFFSET_RECORD as u64) as usize];
        let slot = (index % ENTRIES_PER_OFFSET_RECORD as u64) as usize;
        let mut offset = record.base_offset;
        for size in &record.sizes[..slot] {
            offset = offset.checked_add(*size as u64 + 1).ok_or_else(overflow)?;
        }
        let size = record.sizes[slot] as usize + 1;
        let end = offset.checked_add(size as u64).ok_or_else(overflow)?;
        if end > self.footer.compressed_data.size {
            return Err(ZarError::BadBlockIndex(index));
        }
        let abs_offset = self
            .footer
            .compressed_data
            .offset
            .checked_add(offset)
            .ok_or_else(overflow)?;
        Ok((abs_offset, size))
    }

    /// Children of the directory at `own_index`. The writer always
    /// assigns a directory's children a higher index than the directory
    /// itself (root's children start at 1), so a range that doesn't
    /// start after `own_index` means the tree is corrupt and would
    /// otherwise let a self- or ancestor-referencing directory loop the
    /// BFS in [`Self::entries`] forever.
    fn children(
        &self,
        own_index: u32,
        entry: &FileDirectoryEntry,
    ) -> ZarResult<std::ops::Range<u32>> {
        let start = entry.node_start_index();
        if start <= own_index {
            return Err(ZarError::CorruptStructure(format!(
                "node {own_index}'s directory entry starts at {start}, which is not after itself"
            )));
        }
        let end = start
            .checked_add(entry.count())
            .filter(|&end| end as usize <= self.tree.len())
            .ok_or(ZarError::BadNodeIndex(start))?;
        Ok(start..end)
    }

    fn name_of(&self, index: u32) -> ZarResult<&[u8]> {
        let offset = self.entry(index)?.name_offset() as usize;
        let (len, header) = decode_name_len(&self.names, offset)?;
        self.names
            .get(offset + header..offset + header + len)
            .ok_or(ZarError::BadNameOffset(offset as u32))
    }
}

/// Turn a block payload into its 65536 plain bytes. Stored-raw blocks
/// pass through untouched; everything else is a zstd frame that must
/// expand to exactly one block.
pub fn decompress_block(payload: &[u8], stored_raw: bool) -> ZarResult<Vec<u8>> {
    if stored_raw {
        return Ok(payload.to_vec());
    }
    let block = zstd::bulk::decompress(payload, COMPRESSED_BLOCK_SIZE)
        .map_err(|e| ZarError::Zstd(e.to_string()))?;
    if block.len() != COMPRESSED_BLOCK_SIZE {
        return Err(ZarError::BadBlockSize {
            actual: block.len(),
        });
    }
    Ok(block)
}

/// Number of blocks the compressed-data section holds. Unused slots in
/// the final record are zero, so counting stops once the accumulated
/// offset reaches the section size.
fn count_blocks(records: &[CompressionOffsetRecord], section_size: u64) -> u64 {
    let Some(last) = records.last() else {
        return 0;
    };
    let mut count = ((records.len() - 1) * ENTRIES_PER_OFFSET_RECORD) as u64;
    let mut offset = last.base_offset;
    for size in &last.sizes {
        if offset >= section_size {
            break;
        }
        offset += *size as u64 + 1;
        count += 1;
    }
    count
}

fn read_section<R: Read + Seek>(
    inner: &mut R,
    name: &'static str,
    section: Section,
) -> ZarResult<Vec<u8>> {
    if section.size > MAX_SECTION_BYTES {
        return Err(ZarError::BadSectionLength {
            name,
            len: section.size,
        });
    }
    inner.seek(SeekFrom::Start(section.offset))?;
    let mut buf = vec![0u8; section.size as usize];
    inner.read_exact(&mut buf)?;
    Ok(buf)
}

/// Reads the `name` section as records of `LEN` bytes.
fn read_table<R: Read + Seek, const LEN: usize, T>(
    inner: &mut R,
    name: &'static str,
    section: Section,
    parse: fn(&[u8; LEN]) -> T,
) -> ZarResult<Vec<T>> {
    let bytes = read_section(inner, name, section)?;
    let (records, rest) = bytes.as_chunks::<LEN>();
    if !rest.is_empty() {
        return Err(ZarError::BadSectionLength {
            name,
            len: section.size,
        });
    }
    Ok(records.iter().map(parse).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zar::format::{ROOT_NAME_OFFSET_SENTINEL, encode_name_len};
    use crate::zar::writer::ZarWriter;
    use std::io::Cursor;

    /// Deterministic bytes zstd cannot shrink.
    fn incompressible(len: usize) -> Vec<u8> {
        let mut state: u64 = 0x1234_5678_9ABC_DEF0;
        (0..len)
            .map(|_| {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                (state >> 33) as u8
            })
            .collect()
    }

    fn compressible(len: usize, seed: u8) -> Vec<u8> {
        (0..len)
            .map(|i| seed.wrapping_add((i % 61) as u8))
            .collect()
    }

    /// Nested dirs, an empty dir, an empty file, a file spanning more
    /// than 16 blocks, and a file that starts mid-block.
    fn sample_archive() -> (Vec<u8>, Vec<(String, Vec<u8>)>) {
        let files = vec![
            ("head.bin".to_string(), compressible(100, 1)),
            ("dir/mid.bin".to_string(), compressible(200_000, 2)),
            (
                "dir/sub/big.bin".to_string(),
                compressible(17 * COMPRESSED_BLOCK_SIZE + 7, 3),
            ),
            ("dir/sub/empty.bin".to_string(), Vec::new()),
            (
                "noise.bin".to_string(),
                incompressible(COMPRESSED_BLOCK_SIZE),
            ),
        ];
        let mut buf = Vec::new();
        let mut writer = ZarWriter::new(&mut buf, 3).expect("writer spawns");
        writer.make_dir("dir/empty", true).expect("dir is created");
        for (path, data) in &files {
            writer.start_file(path).expect("file opens");
            writer.append_data(data).expect("data appends");
        }
        writer.finish().expect("archive finishes");
        (buf, files)
    }

    /// An archive without data whose name table holds `name` alone.
    fn bare_archive(tree: &[FileDirectoryEntry], name: &[u8]) -> Vec<u8> {
        let mut buf = Vec::new();
        encode_name_len(name.len(), &mut buf);
        buf.extend_from_slice(name);
        let names = Section {
            offset: 0,
            size: buf.len() as u64,
        };
        for entry in tree {
            buf.extend_from_slice(&entry.to_bytes());
        }
        let end = buf.len() as u64;
        let empty = |offset| Section { offset, size: 0 };
        let footer = Footer {
            compressed_data: empty(0),
            offset_records: empty(0),
            names,
            file_tree: Section {
                offset: names.size,
                size: end - names.size,
            },
            meta_directory: empty(end),
            meta_data: empty(end),
            integrity_hash: [0u8; 32],
            total_size: end + FOOTER_SIZE as u64,
        };
        buf.extend_from_slice(&footer.to_bytes());
        buf
    }

    #[test]
    fn round_trips_a_full_tree() {
        let (buf, files) = sample_archive();
        let mut reader = ZarReader::open(Cursor::new(buf)).expect("archive opens");

        let entries = reader.entries().expect("tree walks");
        let dirs: Vec<&str> = entries
            .iter()
            .filter(|e| !e.is_file)
            .map(|e| e.path.as_str())
            .collect();
        assert_eq!(dirs, vec!["dir", "dir/empty", "dir/sub"]);

        for (path, data) in &files {
            let index = reader.lookup(path).expect("path resolves");
            let entry = reader.entry(index).expect("node exists");
            assert!(entry.is_file());
            assert_eq!(entry.file_size(), data.len() as u64);
            let mut out = Vec::new();
            let written = reader.read_file(index, &mut out).expect("file reads");
            assert_eq!(written, data.len() as u64);
            assert_eq!(&out, data, "contents differ for {path}");
        }

        // A file after a short one starts mid-block.
        let mid = reader.lookup("dir/mid.bin").expect("path resolves");
        assert_eq!(reader.entry(mid).expect("node exists").file_offset(), 100);

        reader
            .verify_integrity(&CancelToken::new())
            .expect("hash matches");
    }

    #[test]
    fn file_range_reads_across_blocks_and_rejects_out_of_bounds() {
        let (buf, files) = sample_archive();
        let expected = &files[2].1;
        let mut reader = ZarReader::open(Cursor::new(buf)).expect("archive opens");
        let index = reader.lookup("dir/sub/big.bin").expect("path resolves");
        let start = COMPRESSED_BLOCK_SIZE as u64 - 5;
        let mut out = Vec::new();
        assert_eq!(
            reader
                .read_file_range(index, start, 32, &mut out)
                .expect("range reads"),
            32
        );
        assert_eq!(out, expected[start as usize..start as usize + 32]);
        assert!(
            reader
                .read_file_range(index, expected.len() as u64, 1, &mut Vec::new())
                .is_err()
        );
    }

    #[test]
    fn lookup_is_case_insensitive_and_separator_agnostic() {
        let (buf, _) = sample_archive();
        let reader = ZarReader::open(Cursor::new(buf)).expect("archive opens");
        let a = reader.lookup("dir/sub/big.bin").expect("path resolves");
        let b = reader.lookup("\\DIR\\SUB\\BIG.BIN").expect("path resolves");
        assert_eq!(a, b);
        assert!(matches!(
            reader.lookup("dir/missing"),
            Err(ZarError::NotFound(_))
        ));
        assert!(matches!(
            reader.lookup("head.bin/child"),
            Err(ZarError::PathThroughFile(_))
        ));
    }

    #[test]
    fn stored_raw_block_round_trips() {
        let data = incompressible(COMPRESSED_BLOCK_SIZE);
        let mut buf = Vec::new();
        let mut writer = ZarWriter::new(&mut buf, 1).expect("writer spawns");
        writer.start_file("noise.bin").expect("file opens");
        writer.append_data(&data).expect("data appends");
        writer.finish().expect("archive finishes");

        let mut reader = ZarReader::open(Cursor::new(buf)).expect("archive opens");
        assert_eq!(reader.block_count(), 1);
        let (payload, stored_raw) = reader.read_block_raw(0).expect("block reads");
        assert!(stored_raw);
        assert_eq!(payload, data);
        assert_eq!(reader.read_block(0).expect("block decodes"), data);
        assert!(matches!(
            reader.read_block_raw(1),
            Err(ZarError::BadBlockIndex(1))
        ));
    }

    #[test]
    fn verify_integrity_detects_a_flipped_payload_byte() {
        let (mut buf, _) = sample_archive();
        buf[64] ^= 0x01;
        let mut reader = ZarReader::open(Cursor::new(buf)).expect("archive opens");
        assert!(matches!(
            reader.verify_integrity(&CancelToken::new()),
            Err(ZarError::HashMismatch)
        ));
    }

    #[test]
    fn entries_rejects_a_self_referencing_directory_instead_of_hanging() {
        // Node 1 is a directory whose own child range starts at its own
        // index, so a naive BFS would keep re-visiting it forever.
        let root = FileDirectoryEntry::directory(ROOT_NAME_OFFSET_SENTINEL, 1, 1);
        let looped = FileDirectoryEntry::directory(0, 1, 1);
        let buf = bare_archive(&[root, looped], b"loop");
        let reader = ZarReader::open(Cursor::new(buf)).expect("archive opens");
        assert!(matches!(
            reader.entries(),
            Err(ZarError::CorruptStructure(_))
        ));
    }

    #[test]
    fn entries_bounds_the_paths_of_a_deep_tree() {
        let mut tree = vec![FileDirectoryEntry::directory(
            ROOT_NAME_OFFSET_SENTINEL,
            1,
            1,
        )];
        tree.extend((2..=100).map(|child| FileDirectoryEntry::directory(0, child, 1)));
        tree.push(FileDirectoryEntry::file(0, 0, 0).expect("offsets fit"));
        let reader = ZarReader::open(Cursor::new(bare_archive(&tree, b"dir"))).expect("opens");

        // Paths of 3, 7, 11, ... bytes: 100 of them hold 20,100 bytes.
        let bytes = 20_100 + 100 * size_of::<ZarEntry>();
        assert_eq!(reader.entries_within(bytes).expect("fits").len(), 100);
        assert!(matches!(
            reader.entries_within(bytes - 1),
            Err(ZarError::CorruptStructure(_))
        ));
    }

    #[test]
    fn open_rejects_a_name_table_over_the_limit() {
        let mut archive = tempfile::tempfile().expect("temp file");
        let size = MAX_SECTION_BYTES + 1;
        let empty = Section { offset: 0, size: 0 };
        let footer = Footer {
            compressed_data: empty,
            offset_records: empty,
            names: Section { offset: 0, size },
            file_tree: empty,
            meta_directory: empty,
            meta_data: empty,
            integrity_hash: [0u8; 32],
            total_size: size + FOOTER_SIZE as u64,
        };
        archive.seek(SeekFrom::Start(size)).expect("seeks");
        archive.write_all(&footer.to_bytes()).expect("writes");
        assert!(matches!(
            ZarReader::open(archive),
            Err(ZarError::BadSectionLength { name: "names", .. })
        ));
    }

    #[test]
    fn entries_rejects_invalid_utf8_name() {
        let mut buf = Vec::new();
        let mut writer = ZarWriter::new(&mut buf, 1).expect("writer spawns");
        writer.start_file("a.bin").expect("file opens");
        writer.finish().expect("archive finishes");

        let name_pos = {
            let reader = ZarReader::open(Cursor::new(&buf)).expect("archive opens");
            let node = reader.lookup("a.bin").expect("path resolves");
            let offset = reader.entry(node).expect("node exists").name_offset() as usize;
            let (_, header) = decode_name_len(&reader.names, offset).expect("name length decodes");
            reader.footer().names.offset as usize + offset + header
        };
        buf[name_pos] = 0xFF;

        let reader = ZarReader::open(Cursor::new(buf)).expect("archive opens");
        assert!(matches!(
            reader.entries(),
            Err(ZarError::CorruptStructure(message))
                if message == "entry name is not valid UTF-8"
        ));
    }

    #[test]
    fn open_rejects_damaged_containers() {
        let (buf, _) = sample_archive();

        let mut bad_magic = buf.clone();
        let end = bad_magic.len();
        bad_magic[end - 4] ^= 0xFF;
        assert!(matches!(
            ZarReader::open(Cursor::new(bad_magic)),
            Err(ZarError::BadMagic(_))
        ));

        let mut bad_version = buf.clone();
        bad_version[end - 8] ^= 0xFF;
        assert!(matches!(
            ZarReader::open(Cursor::new(bad_version)),
            Err(ZarError::BadVersion(_))
        ));

        let mut truncated = buf.clone();
        truncated.truncate(end - 1);
        assert!(ZarReader::open(Cursor::new(truncated)).is_err());

        // Footer declares a size the file does not have.
        let mut bad_size = buf.clone();
        bad_size[end - FOOTER_SIZE + 128..end - FOOTER_SIZE + 136]
            .copy_from_slice(&u64::MAX.to_be_bytes());
        assert!(matches!(
            ZarReader::open(Cursor::new(bad_size)),
            Err(ZarError::SizeMismatch { .. })
        ));

        assert!(matches!(
            ZarReader::open(Cursor::new(buf[..64].to_vec())),
            Err(ZarError::TooSmall(64))
        ));
    }

    #[test]
    fn trailing_pad_is_excluded_from_file_sizes() {
        let mut buf = Vec::new();
        let mut writer = ZarWriter::new(&mut buf, 1).expect("writer spawns");
        writer.start_file("tail.bin").expect("file opens");
        writer.append_data(&[9u8; 100]).expect("data appends");
        writer.finish().expect("archive finishes");

        let mut reader = ZarReader::open(Cursor::new(buf)).expect("archive opens");
        assert_eq!(reader.block_count(), 1);
        let index = reader.lookup("tail.bin").expect("path resolves");
        let mut out = Vec::new();
        reader.read_file(index, &mut out).expect("file reads");
        assert_eq!(out, vec![9u8; 100]);
    }
}
