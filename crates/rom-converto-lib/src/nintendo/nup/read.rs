//! Validating NUP reader. [`NupReader::open`] checks the whole structure
//! before anything is trusted; file bytes are then streamed per file and
//! checked against their stored size and SHA-256.

use std::convert::Infallible;
use std::fs::File;
use std::io::{self, Read};

use sha2::{Digest as _, Sha256};

use super::error::{NupError, NupResult};
use super::format::{
    CODEC_RAW, CODEC_ZSTD, DIR_SIZE, DirRecord, EXTENT_ALIGN, FILE_SIZE, FLAG_STANDALONE_UPDATE,
    FileRecord, MAX_META_SIZE, MAX_NODES, MAX_TOC_SIZE, MAX_TOTAL_META_SIZE, MAX_TREE_PATH_BYTES,
    NO_DIR, NupKind, PACKAGE_SIZE, PackageRecord, SUPERBLOCK_SIZE, Superblock, TOC_HEADER_SIZE,
    TocHeader, ZSTD_WINDOW_LOG_MAX, check_package_roles, decode_meta, sha256,
};
use super::{FileId, TreeNode};
use crate::util::is_safe_dirent_name;
use crate::util::positional_reader::PositionalReader;
use crate::util::pread::file_read_exact_at;

/// One package of an opened NUP.
#[derive(Debug, Clone)]
pub struct NupPackage {
    /// Program or add-on title id as stored.
    pub title_id: u64,
    /// Content version as stored.
    pub version: u32,
    pub kind: NupKind,
    /// An update stored without its base.
    pub standalone: bool,
    /// Path of the ExeFS directory relative to the package root, when the
    /// package declares one.
    pub exefs: Option<String>,
    /// Path of the RomFS directory relative to the package root, when the
    /// package declares one.
    pub romfs: Option<String>,
    root_dir: u32,
    exefs_dir: u32,
    romfs_dir: u32,
    meta_offset: u64,
    meta_size: u32,
}

pub(super) struct DirEntry {
    name: Box<str>,
    first_child: u32,
    child_count: u32,
}

pub(super) struct FileEntry {
    pub name: Box<str>,
    pub size: u64,
    pub extent_offset: u64,
    pub extent_size: u64,
    pub sha256: [u8; 32],
    pub codec: u8,
}

/// An opened, fully validated NUP container.
pub struct NupReader {
    file: File,
    packages: Vec<NupPackage>,
    dirs: Vec<DirEntry>,
    pub(super) files: Vec<FileEntry>,
    children: Vec<u32>,
}

impl NupReader {
    /// Opens `file` and validates the superblock, the TOC hash, every
    /// record, the child tables, the names, the extents, and the meta block
    /// ranges. Counts and sizes are checked against the file length before
    /// anything is allocated.
    ///
    /// # Errors
    ///
    /// [`NupError::NotNup`] for another format, [`NupError::TocHashMismatch`],
    /// [`NupError::UnsupportedKind`], [`NupError::UnknownCodec`],
    /// [`NupError::UnsafeName`], [`NupError::DuplicateName`],
    /// [`NupError::Malformed`], [`NupError::LimitExceeded`], and
    /// [`NupError::InvalidPackages`] for a broken structure; I/O errors.
    pub fn open(file: File) -> NupResult<Self> {
        let len = file.metadata()?.len();
        let mut head = [0u8; SUPERBLOCK_SIZE];
        if len < SUPERBLOCK_SIZE as u64 {
            return Err(NupError::NotNup);
        }
        file_read_exact_at(&file, &mut head, 0)?;
        let sb = Superblock::decode(&head)?;
        let bad = NupError::Malformed;
        if sb.header_size < SUPERBLOCK_SIZE as u16 || sb.header_version == 0 {
            return Err(bad("unsupported superblock size or version"));
        }
        if sb.flags != 0 {
            return Err(bad("unknown superblock flags"));
        }
        if sb.file_size != len {
            return Err(bad("stored file size does not match the file length"));
        }
        if sb.package_count == 0 {
            return Err(bad("no packages"));
        }
        let toc_end = sb.toc_offset.checked_add(sb.toc_size);
        if sb.toc_offset != u64::from(sb.header_size)
            || !sb.blob_offset.is_multiple_of(EXTENT_ALIGN)
            || toc_end.is_none_or(|end| end > sb.blob_offset)
            || sb.blob_offset > len
        {
            return Err(bad("superblock regions are out of order or out of bounds"));
        }
        if sb.toc_size < TOC_HEADER_SIZE as u64 {
            return Err(bad("table of contents is truncated"));
        }
        if sb.toc_size > MAX_TOC_SIZE {
            return Err(NupError::LimitExceeded("table of contents size"));
        }
        let mut toc = vec![0u8; sb.toc_size as usize];
        file_read_exact_at(&file, &mut toc, sb.toc_offset)?;
        if sha256(&toc) != sb.toc_sha256 {
            return Err(NupError::TocHashMismatch);
        }
        let (packages, dirs, files, children) = parse_toc(&toc, &sb)?;
        let mut reader = Self {
            file,
            packages,
            dirs,
            files,
            children,
        };
        reader.check_trees()?;
        Ok(reader)
    }

    /// Lists the packages in TOC order.
    pub fn packages(&self) -> &[NupPackage] {
        &self.packages
    }

    /// Lists the directories and files of package `pkg` in pre-order with
    /// children in name order. Paths are relative to the package root;
    /// files carry the id to read them with.
    ///
    /// # Panics
    ///
    /// When `pkg` is not a package index of this reader.
    pub fn tree(&self, pkg: usize) -> Vec<(TreeNode, Option<FileId>)> {
        let mut out = Vec::new();
        let Ok(()) = self.walk(self.packages[pkg].root_dir, |node, path| {
            out.push(match self.file_of(node) {
                Some(id) => (
                    TreeNode {
                        path: path.to_owned(),
                        size: Some(self.files[id.0 as usize].size),
                    },
                    Some(id),
                ),
                None => (
                    TreeNode {
                        path: path.to_owned(),
                        size: None,
                    },
                    None,
                ),
            });
            Ok::<(), Infallible>(())
        });
        out
    }

    /// Returns the size, codec id, and SHA-256 of file `id`.
    ///
    /// # Panics
    ///
    /// When `id` did not come from this reader.
    pub fn file_info(&self, id: FileId) -> (u64, u8, [u8; 32]) {
        let f = &self.files[id.0 as usize];
        (f.size, f.codec, f.sha256)
    }

    /// Reads and parses the meta TLVs of package `pkg` in stored order.
    ///
    /// # Errors
    ///
    /// [`NupError::InvalidMeta`] when a record overruns the block, and I/O
    /// errors.
    ///
    /// # Panics
    ///
    /// When `pkg` is not a package index of this reader.
    pub fn meta(&self, pkg: usize) -> NupResult<Vec<(u16, Vec<u8>)>> {
        let p = &self.packages[pkg];
        let mut block = vec![0u8; p.meta_size as usize];
        file_read_exact_at(&self.file, &mut block, p.meta_offset)?;
        decode_meta(&block)
    }

    /// Streams the bytes of file `id`. The reader fails with
    /// [`NupError::FileCorrupt`] (inside an [`io::Error`], which converts
    /// back into it) when the bytes do not decode to the stored size and
    /// SHA-256; the hash is checked when the end is reached.
    ///
    /// # Errors
    ///
    /// zstd decoder setup errors.
    ///
    /// # Panics
    ///
    /// When `id` did not come from this reader.
    pub fn open_file(&self, id: FileId) -> NupResult<Box<dyn Read + Send + '_>> {
        let f = &self.files[id.0 as usize];
        let stored = PositionalReader::new(&self.file, f.extent_offset, f.extent_size);
        let inner: Box<dyn Read + Send + '_> = if f.codec == CODEC_ZSTD {
            let mut decoder = zstd::stream::read::Decoder::new(stored)?;
            decoder.window_log_max(ZSTD_WINDOW_LOG_MAX)?;
            Box::new(decoder)
        } else {
            Box::new(stored)
        };
        Ok(Box::new(CheckedReader {
            inner,
            remaining: f.size,
            hasher: Sha256::new(),
            file: f,
            done: false,
        }))
    }

    pub(super) fn file_of(&self, node: u32) -> Option<FileId> {
        (node as usize)
            .checked_sub(self.dirs.len())
            .map(|i| FileId(i as u32))
    }

    fn node_name(&self, node: u32) -> &str {
        match self.file_of(node) {
            Some(id) => &self.files[id.0 as usize].name,
            None => &self.dirs[node as usize].name,
        }
    }

    /// Visits every node below directory `root` in pre-order, children in
    /// slot order, with its path relative to `root`. Stops at the first
    /// error of `visit`, which must reject a repeated node on trees not yet
    /// checked.
    fn walk<E>(
        &self,
        root: u32,
        mut visit: impl FnMut(u32, &str) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut path = String::new();
        let mut stack = vec![(root, 0u32, 0usize)];
        while let Some(&(dir, next, path_len)) = stack.last() {
            let d = &self.dirs[dir as usize];
            if next >= d.child_count {
                stack.pop();
                continue;
            }
            if let Some(top) = stack.last_mut() {
                top.1 += 1;
            }
            let node = self.children[(d.first_child + next) as usize];
            path.truncate(path_len);
            if path_len > 0 {
                path.push('/');
            }
            path.push_str(self.node_name(node));
            visit(node, &path)?;
            if self.file_of(node).is_none() {
                stack.push((node, 0, path.len()));
            }
        }
        Ok(())
    }

    /// Walks every package tree once: no node twice in one package, the
    /// resolved entries and path bytes stay bounded (packages may share
    /// nodes), and the ExeFS and RomFS directories lie inside the package.
    fn check_trees(&mut self) -> NupResult<()> {
        let mut seen = vec![0u32; self.dirs.len() + self.files.len()];
        let mut entries = 0u64;
        let mut path_bytes = 0u64;
        let mut found = Vec::with_capacity(self.packages.len());
        for (i, p) in self.packages.iter().enumerate() {
            let mark = i as u32 + 1;
            seen[p.root_dir as usize] = mark;
            let at_root = |dir: u32| (dir == p.root_dir).then(String::new);
            let (mut exefs, mut romfs) = (at_root(p.exefs_dir), at_root(p.romfs_dir));
            self.walk(p.root_dir, |node, path| {
                if std::mem::replace(&mut seen[node as usize], mark) == mark {
                    return Err(NupError::Malformed(
                        "a package tree repeats a node or loops",
                    ));
                }
                entries += 1;
                path_bytes += path.len() as u64;
                if entries > MAX_NODES {
                    return Err(NupError::LimitExceeded("resolved tree entries"));
                }
                if path_bytes > MAX_TREE_PATH_BYTES {
                    return Err(NupError::LimitExceeded("total tree path length"));
                }
                if node == p.exefs_dir {
                    exefs = Some(path.to_owned());
                }
                if node == p.romfs_dir {
                    romfs = Some(path.to_owned());
                }
                Ok(())
            })?;
            if exefs.is_none() && p.exefs_dir != NO_DIR || romfs.is_none() && p.romfs_dir != NO_DIR
            {
                return Err(NupError::Malformed(
                    "ExeFS or RomFS directory lies outside its package",
                ));
            }
            found.push((exefs, romfs));
        }
        for (p, (exefs, romfs)) in self.packages.iter_mut().zip(found) {
            p.exefs = exefs;
            p.romfs = romfs;
        }
        Ok(())
    }
}

type Toc = (Vec<NupPackage>, Vec<DirEntry>, Vec<FileEntry>, Vec<u32>);

fn parse_toc(toc: &[u8], sb: &Superblock) -> NupResult<Toc> {
    let bad = NupError::Malformed;
    let head = TocHeader::decode(toc)?;
    if head.package_count != sb.package_count {
        return Err(bad("package count differs between superblock and TOC"));
    }
    let node_count = head
        .dir_count
        .checked_add(head.file_count)
        .filter(|&n| n <= MAX_NODES)
        .ok_or(NupError::LimitExceeded("too many directories and files"))?;
    let children_at = TOC_HEADER_SIZE as u64
        + u64::from(head.package_count) * PACKAGE_SIZE as u64
        + head.dir_count * DIR_SIZE as u64
        + head.file_count * FILE_SIZE as u64;
    let pool_end = head.pool_offset.checked_add(head.pool_size);
    if children_at > head.pool_offset
        || !(head.pool_offset - children_at).is_multiple_of(4)
        || pool_end.is_none_or(|end| end > toc.len() as u64)
    {
        return Err(bad("TOC regions are out of order or out of bounds"));
    }
    let pool = &toc[head.pool_offset as usize..(head.pool_offset + head.pool_size) as usize];
    let dir_count = head.dir_count as u32;

    let mut at = TOC_HEADER_SIZE;
    let mut packages = Vec::with_capacity(head.package_count as usize);
    let mut is_root = vec![false; dir_count as usize];
    let mut meta_total = 0u64;
    for _ in 0..head.package_count {
        let r = PackageRecord::decode(&toc[at..at + PACKAGE_SIZE])?;
        at += PACKAGE_SIZE;
        let kind = NupKind::from_u8(r.kind)?;
        if r.flags & !FLAG_STANDALONE_UPDATE != 0 {
            return Err(bad("unknown package flags"));
        }
        let dir_ok = |dir: u32| dir == NO_DIR || dir < dir_count;
        if r.root_dir >= dir_count || !dir_ok(r.exefs_dir) || !dir_ok(r.romfs_dir) {
            return Err(bad("package directory index out of range"));
        }
        if r.meta_size > MAX_META_SIZE {
            return Err(NupError::LimitExceeded("package meta block"));
        }
        meta_total += u64::from(r.meta_size);
        if meta_total > MAX_TOTAL_META_SIZE {
            return Err(NupError::LimitExceeded("total package meta size"));
        }
        let meta_end = r.meta_offset.checked_add(u64::from(r.meta_size));
        if r.meta_size > 0
            && (r.meta_offset < sb.blob_offset || meta_end.is_none_or(|end| end > sb.file_size))
        {
            return Err(bad("package meta block out of bounds"));
        }
        is_root[r.root_dir as usize] = true;
        packages.push(NupPackage {
            title_id: r.title_id,
            version: r.version,
            kind,
            standalone: r.flags & FLAG_STANDALONE_UPDATE != 0,
            exefs: None,
            romfs: None,
            root_dir: r.root_dir,
            exefs_dir: r.exefs_dir,
            romfs_dir: r.romfs_dir,
            meta_offset: r.meta_offset,
            meta_size: r.meta_size,
        });
    }
    check_package_roles(packages.iter().map(|p| (p.kind, p.standalone)))?;

    let name = |offset: u32, len: u32, may_be_empty: bool| -> NupResult<Box<str>> {
        let start = offset as usize;
        let bytes = start
            .checked_add(len as usize)
            .and_then(|end| pool.get(start..end))
            .ok_or(bad("name outside the string pool"))?;
        let text = std::str::from_utf8(bytes)
            .map_err(|_| NupError::UnsafeName(String::from_utf8_lossy(bytes).into_owned()))?;
        if !(is_safe_dirent_name(text) || may_be_empty && text.is_empty()) {
            return Err(NupError::UnsafeName(text.to_owned()));
        }
        Ok(text.into())
    };

    let mut dirs = Vec::with_capacity(head.dir_count as usize);
    for root in is_root {
        let r = DirRecord::decode(&toc[at..at + DIR_SIZE])?;
        at += DIR_SIZE;
        dirs.push(DirEntry {
            name: name(r.name_offset, r.name_len, root)?,
            first_child: r.first_child,
            child_count: r.child_count,
        });
    }

    let mut files = Vec::with_capacity(head.file_count as usize);
    for _ in 0..head.file_count {
        let r = FileRecord::decode(&toc[at..at + FILE_SIZE])?;
        at += FILE_SIZE;
        if r.codec != CODEC_RAW && r.codec != CODEC_ZSTD {
            return Err(NupError::UnknownCodec(r.codec));
        }
        let extent_ok = if r.size == 0 {
            r.extent_offset == 0 && r.extent_size == 0 && r.codec == CODEC_RAW
        } else {
            r.extent_size > 0
                && (r.codec != CODEC_RAW || r.extent_size == r.size)
                && r.extent_offset >= sb.blob_offset
                && r.extent_offset.is_multiple_of(EXTENT_ALIGN)
                && r.extent_offset
                    .checked_add(r.extent_size)
                    .is_some_and(|end| end <= sb.file_size)
        };
        if !extent_ok {
            return Err(bad(
                "file extent is misaligned, out of bounds, or the wrong size",
            ));
        }
        files.push(FileEntry {
            name: name(r.name_offset, r.name_len, false)?,
            size: r.size,
            extent_offset: r.extent_offset,
            extent_size: r.extent_size,
            sha256: r.sha256,
            codec: r.codec,
        });
    }
    check_meta_blocks(&packages, &files)?;

    let children: Vec<u32> = toc[at..head.pool_offset as usize]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
        .collect();
    check_children(&dirs, &files, &children, node_count)?;
    Ok((packages, dirs, files, children))
}

/// Meta blocks must not overlap each other or a file extent, so the total
/// meta cap also bounds what callers keep of every package's TLVs. Both
/// were bounds-checked against the file size, so the ends cannot overflow.
fn check_meta_blocks(packages: &[NupPackage], files: &[FileEntry]) -> NupResult<()> {
    let mut metas: Vec<(u64, u64)> = packages
        .iter()
        .filter(|p| p.meta_size > 0)
        .map(|p| (p.meta_offset, p.meta_offset + u64::from(p.meta_size)))
        .collect();
    metas.sort_unstable();
    // Disjoint and sorted by start, so the ends are sorted too.
    let hits_meta = |start: u64, end: u64| {
        let i = metas.partition_point(|&(_, meta_end)| meta_end <= start);
        metas
            .get(i)
            .is_some_and(|&(meta_start, _)| meta_start < end)
    };
    if metas.windows(2).any(|w| w[1].0 < w[0].1)
        || files
            .iter()
            .filter(|f| f.extent_size > 0)
            .any(|f| hits_meta(f.extent_offset, f.extent_offset + f.extent_size))
    {
        return Err(NupError::Malformed(
            "package meta blocks overlap each other or a file extent",
        ));
    }
    Ok(())
}

/// Child ranges must tile the slot array exactly, every slot must name a
/// node, and siblings must be strictly ascending by UTF-8 bytes.
fn check_children(
    dirs: &[DirEntry],
    files: &[FileEntry],
    children: &[u32],
    node_count: u64,
) -> NupResult<()> {
    let mut ranges: Vec<(u64, u64)> = dirs
        .iter()
        .filter(|d| d.child_count > 0)
        .map(|d| {
            let first = u64::from(d.first_child);
            (first, first + u64::from(d.child_count))
        })
        .collect();
    ranges.sort_unstable();
    let mut covered = 0u64;
    for (first, end) in ranges {
        if first != covered {
            return Err(NupError::Malformed(
                "child slot ranges overlap or leave gaps",
            ));
        }
        covered = end;
    }
    if covered != children.len() as u64 {
        return Err(NupError::Malformed(
            "child slot ranges do not cover the slot array",
        ));
    }
    if children.iter().any(|&node| u64::from(node) >= node_count) {
        return Err(NupError::Malformed("child slot names no node"));
    }
    let name = |node: u32| match (node as usize).checked_sub(dirs.len()) {
        Some(i) => &*files[i].name,
        None => &*dirs[node as usize].name,
    };
    for d in dirs.iter().filter(|d| d.child_count > 0) {
        // The tiling check above keeps every range inside the slot array.
        let first = d.first_child as usize;
        let slots = &children[first..first + d.child_count as usize];
        for pair in slots.windows(2) {
            if name(pair[0]).as_bytes() >= name(pair[1]).as_bytes() {
                return Err(NupError::DuplicateName(name(pair[1]).to_owned()));
            }
        }
        // A package root may be nameless, but never as somebody's child.
        if let Some(&node) = slots.iter().find(|&&node| name(node).is_empty()) {
            return Err(NupError::UnsafeName(name(node).to_owned()));
        }
    }
    Ok(())
}

/// Streams one file's decoded bytes and fails when they run short or long
/// or hash differently than stored.
struct CheckedReader<'a> {
    inner: Box<dyn Read + Send + 'a>,
    remaining: u64,
    hasher: Sha256,
    file: &'a FileEntry,
    done: bool,
}

impl CheckedReader<'_> {
    fn corrupt(&self) -> io::Error {
        io::Error::new(
            io::ErrorKind::InvalidData,
            NupError::FileCorrupt(self.file.name.to_string()),
        )
    }
}

impl Read for CheckedReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.done {
            return Ok(0);
        }
        if self.remaining == 0 {
            if self.inner.read(&mut [0u8; 1])? != 0
                || <[u8; 32]>::from(self.hasher.finalize_reset()) != self.file.sha256
            {
                return Err(self.corrupt());
            }
            self.done = true;
            return Ok(0);
        }
        let n = buf
            .len()
            .min(usize::try_from(self.remaining).unwrap_or(usize::MAX));
        let got = self.inner.read(&mut buf[..n])?;
        if got == 0 {
            return Err(self.corrupt());
        }
        self.hasher.update(&buf[..got]);
        self.remaining -= got as u64;
        Ok(got)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;
    use crate::nintendo::nup::test_fixtures::{
        compressible, file_record, noise, patch, patch_toc, pkg, read_all, rename_in_pool, write,
    };

    type Edit = fn(&mut Vec<u8>);
    type EditAt = fn(&mut Vec<u8>, usize);

    /// A base package with one `romfs` directory: `aa` and `ab`, a raw
    /// `noise`, an empty `zero`, and a zstd `zip`.
    fn sample() -> File {
        write(vec![pkg(
            NupKind::Base,
            0x0100_0000_0000_1000,
            &[
                ("romfs/aa", b"first"),
                ("romfs/ab", b"second"),
                ("romfs/noise", &noise(5000, 3)),
                ("romfs/zip", &compressible(100_000)),
                ("romfs/zero", b""),
            ],
        )])
    }

    fn open_err(file: File) -> NupError {
        NupReader::open(file).err().expect("open must fail")
    }

    fn file_index(name: &str) -> usize {
        ["aa", "ab", "noise", "zero", "zip"]
            .iter()
            .position(|n| *n == name)
            .unwrap()
    }

    fn read_named(reader: &NupReader, name: &str) -> NupResult<Vec<u8>> {
        let mut bytes = Vec::new();
        reader
            .open_file(FileId(file_index(name) as u32))?
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    #[test]
    fn opens_valid_files() {
        let reader = NupReader::open(sample()).unwrap();
        assert_eq!(read_named(&reader, "zip").unwrap(), compressible(100_000));
        assert_eq!(read_named(&reader, "zero").unwrap(), b"");
        let zip = FileId(file_index("zip") as u32);
        assert_eq!(reader.file_info(zip).1, CODEC_ZSTD);
    }

    #[test]
    fn rejects_other_formats_and_bad_superblocks() {
        let mut file = tempfile::tempfile().unwrap();
        patch(&mut file, 0, &[0x42; 0x100]);
        assert!(matches!(open_err(file), NupError::NotNup));

        let mut file = sample();
        patch(&mut file, 0x70, &[1]);
        assert!(matches!(open_err(file), NupError::Malformed(_)));

        let mut file = sample();
        patch(&mut file, 0x4C, &[1]);
        assert!(matches!(open_err(file), NupError::Malformed(_)));

        let mut file = sample();
        let len = file.metadata().unwrap().len();
        patch(&mut file, len, &[0]);
        assert!(matches!(open_err(file), NupError::Malformed(_)));
    }

    #[test]
    fn rejects_a_bad_toc_hash() {
        let mut file = sample();
        patch(&mut file, SUPERBLOCK_SIZE as u64 + 0x40, &[0xFF]);
        assert!(matches!(open_err(file), NupError::TocHashMismatch));
    }

    #[test]
    fn rejects_oversized_regions_and_counts_before_allocating() {
        let mut file = sample();
        patch(&mut file, 0x10, &(1u64 << 62).to_le_bytes());
        assert!(matches!(open_err(file), NupError::Malformed(_)));

        for (field, value) in [(0x08, u64::MAX), (0x10, 1 << 40), (0x08, MAX_NODES - 10)] {
            let mut file = sample();
            patch_toc(&mut file, |toc| {
                toc[field..field + 8].copy_from_slice(&value.to_le_bytes())
            });
            let err = open_err(file);
            assert!(
                matches!(err, NupError::LimitExceeded(_) | NupError::Malformed(_)),
                "{err}"
            );
        }
        let mut file = sample();
        patch_toc(&mut file, |toc| {
            toc[4..8].copy_from_slice(&u32::MAX.to_le_bytes())
        });
        assert!(matches!(
            open_err(file.try_clone().unwrap()),
            NupError::Malformed(_)
        ));
        patch(&mut file, 0x48, &u32::MAX.to_le_bytes());
        assert!(matches!(open_err(file), NupError::Malformed(_)));
    }

    #[test]
    fn rejects_bad_extents_and_codecs() {
        let cases: [(&str, EditAt); 7] = [
            ("noise", |toc, at| toc[at + 0x10] += 1),
            ("noise", |toc, at| toc[at + 0x18] ^= 1),
            ("noise", |toc, at| toc[at + 0x08..at + 0x10].fill(0)),
            ("zip", |toc, at| toc[at + 0x18..at + 0x20].fill(0xFF)),
            ("zip", |toc, at| toc[at + 0x10..at + 0x18].fill(0xF0)),
            ("zip", |toc, at| toc[at + 0x18..at + 0x20].fill(0)),
            ("zip", |toc, at| {
                toc[at + 0x10..at + 0x18].copy_from_slice(&0x10u64.to_le_bytes());
            }),
        ];
        for (i, (name, edit)) in cases.into_iter().enumerate() {
            let mut file = sample();
            patch_toc(&mut file, |toc| {
                let at = file_record(toc, file_index(name));
                edit(toc, at);
            });
            assert!(matches!(open_err(file), NupError::Malformed(_)), "case {i}");
        }
        for codec in [2u8, 3, 0xFF] {
            let mut file = sample();
            patch_toc(&mut file, |toc| {
                let at = file_record(toc, file_index("noise"));
                toc[at + 0x40] = codec;
            });
            assert!(matches!(open_err(file), NupError::UnknownCodec(c) if c == codec));
        }
    }

    #[test]
    fn rejects_reserved_kinds_flags_and_bytes() {
        for kind in [3u8, 4, 5] {
            let mut file = sample();
            patch_toc(&mut file, |toc| toc[0x30 + 0x18] = kind);
            assert!(matches!(open_err(file), NupError::UnsupportedKind(k) if k == kind));
        }
        let mut file = sample();
        patch_toc(&mut file, |toc| toc[0x30 + 0x19] = 1);
        assert!(matches!(open_err(file), NupError::InvalidPackages(_)));
        let mut file = sample();
        patch_toc(&mut file, |toc| toc[0x30 + 0x19] = 2);
        assert!(matches!(open_err(file), NupError::Malformed(_)));
        for at in [0x28, 0x30 + 0x1A, 0x30 + 0x3F, 0x30 + 0x40 + 0x10] {
            let mut file = sample();
            patch_toc(&mut file, |toc| toc[at] = 1);
            assert!(matches!(open_err(file), NupError::Malformed(_)), "{at:#x}");
        }
        for at in [0x41, 0x42, 0x4F] {
            let mut file = sample();
            patch_toc(&mut file, |toc| {
                let record = file_record(toc, 0);
                toc[record + at] = 1;
            });
            assert!(matches!(open_err(file), NupError::Malformed(_)), "{at:#x}");
        }
    }

    #[test]
    fn rejects_unsafe_and_duplicate_names() {
        for (to, unsafe_name) in [
            (&b".."[..], true),
            (b"a/", true),
            (b"a\0", true),
            (b"aa", false),
        ] {
            let mut file = sample();
            patch_toc(&mut file, |toc| rename_in_pool(toc, b"ab", to));
            let err = open_err(file);
            if unsafe_name {
                assert!(matches!(err, NupError::UnsafeName(_)), "{to:?}: {err}");
            } else {
                assert!(matches!(err, NupError::DuplicateName(_)), "{err}");
            }
        }
        let mut file = sample();
        patch_toc(&mut file, |toc| {
            let at = file_record(toc, 0);
            toc[at + 4..at + 8].copy_from_slice(&0u32.to_le_bytes());
        });
        assert!(matches!(open_err(file), NupError::UnsafeName(_)));
        let mut file = sample();
        patch_toc(&mut file, |toc| {
            let at = file_record(toc, 0);
            toc[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        });
        assert!(matches!(open_err(file), NupError::Malformed(_)));
    }

    #[test]
    fn rejects_broken_child_tables() {
        const DIR: usize = 0x30 + 0x40;
        let cases: [(Edit, &str); 4] = [
            (|toc| toc[DIR + 0x18 + 0x08] = 0, "overlap"),
            (|toc| toc[DIR + 0x0C] = 2, "uncovered"),
            (|toc| toc[DIR + 0x18 + 0x0B] = 0x80, "out of range"),
            (
                |toc| {
                    let slots = file_record(toc, 5);
                    toc[slots..slots + 4].copy_from_slice(&9u32.to_le_bytes());
                },
                "dangling",
            ),
        ];
        for (edit, what) in cases {
            let mut file = sample();
            patch_toc(&mut file, edit);
            assert!(matches!(open_err(file), NupError::Malformed(_)), "{what}");
        }
        // Directory `z` listing itself as its only child loops.
        let mut file = write(vec![pkg(NupKind::Base, 1, &[("a", b"a"), ("z/b", b"b")])]);
        patch_toc(&mut file, |toc| {
            let last_slot = file_record(toc, 2) + 2 * 4;
            toc[last_slot..last_slot + 4].copy_from_slice(&1u32.to_le_bytes());
        });
        assert!(matches!(open_err(file), NupError::Malformed(_)));
    }

    /// A base and four add-ons, each with a meta block.
    fn five_with_meta() -> File {
        write(
            (0..5u64)
                .map(|i| {
                    let kind = if i == 0 {
                        NupKind::Base
                    } else {
                        NupKind::Addon
                    };
                    let mut p = pkg(kind, 0x0100_0000_0000_1000 + i, &[("a", b"a")]);
                    p.spec.meta = vec![(1, b"meta".to_vec())];
                    p
                })
                .collect(),
        )
    }

    fn set_meta(toc: &mut [u8], pkg: usize, offset: u64, size: u32) {
        let at = 0x30 + pkg * PACKAGE_SIZE;
        toc[at + 0x20..at + 0x28].copy_from_slice(&offset.to_le_bytes());
        toc[at + 0x28..at + 0x2C].copy_from_slice(&size.to_le_bytes());
    }

    fn meta_offset(toc: &[u8], pkg: usize) -> u64 {
        let at = 0x30 + pkg * PACKAGE_SIZE + 0x20;
        u64::from_le_bytes(toc[at..at + 8].try_into().unwrap())
    }

    #[test]
    fn rejects_overlapping_or_oversized_meta_blocks() {
        let reader = NupReader::open(five_with_meta()).unwrap();
        assert_eq!(reader.meta(4).unwrap(), [(1, b"meta".to_vec())]);

        // Every package reads the first package's block.
        let mut file = five_with_meta();
        patch_toc(&mut file, |toc| {
            let first = meta_offset(toc, 0);
            for pkg in 1..5 {
                set_meta(toc, pkg, first, 12);
            }
        });
        assert!(matches!(open_err(file), NupError::Malformed(_)));

        // A meta block over the first file extent, at the blob start.
        let mut file = five_with_meta();
        let blob = u64::from_le_bytes(read_all(&mut file)[0x38..0x40].try_into().unwrap());
        patch_toc(&mut file, |toc| set_meta(toc, 0, blob, 12));
        assert!(matches!(open_err(file), NupError::Malformed(_)));

        // Five disjoint 64 MiB blocks in a sparse tail pass every per-block
        // check but exceed the total.
        let mut file = five_with_meta();
        let len = file.metadata().unwrap().len();
        let tail = len + 5 * u64::from(MAX_META_SIZE);
        file.set_len(tail).unwrap();
        patch(&mut file, 0x40, &tail.to_le_bytes());
        patch_toc(&mut file, |toc| {
            for pkg in 0..5 {
                let offset = len + pkg as u64 * u64::from(MAX_META_SIZE);
                set_meta(toc, pkg, offset, MAX_META_SIZE);
            }
        });
        assert!(matches!(open_err(file), NupError::LimitExceeded(_)));
    }

    #[test]
    fn reads_fail_on_corrupt_or_mis_sized_bytes() {
        let mut file = sample();
        let bytes = read_all(&mut file);
        let reader = NupReader::open(file.try_clone().unwrap()).unwrap();
        for (name, at) in [("noise", 10), ("zip", 20)] {
            let offset = reader.files[file_index(name)].extent_offset + at;
            patch(&mut file, offset, &[!bytes[offset as usize]]);
            let err = read_named(&reader, name).unwrap_err();
            assert!(
                matches!(err, NupError::FileCorrupt(_) | NupError::Io(_)),
                "{err}"
            );
        }
        assert!(matches!(
            read_named(&reader, "noise"),
            Err(NupError::FileCorrupt(_))
        ));
        assert_eq!(read_named(&reader, "aa").unwrap(), b"first");

        for delta in [1i64, -1] {
            let mut file = sample();
            patch_toc(&mut file, |toc| {
                let at = file_record(toc, file_index("zip")) + 8;
                let size = u64::from_le_bytes(toc[at..at + 8].try_into().unwrap());
                let size = size.checked_add_signed(delta).unwrap();
                toc[at..at + 8].copy_from_slice(&size.to_le_bytes());
            });
            let reader = NupReader::open(file).unwrap();
            assert!(matches!(
                read_named(&reader, "zip"),
                Err(NupError::FileCorrupt(_))
            ));
        }
    }
}
