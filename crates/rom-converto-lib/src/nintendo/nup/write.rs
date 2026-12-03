//! Push-style NUP writer. Every package tree is declared up front so the
//! TOC size is known and its space reserved; file data then arrives by id
//! in any order and is stored in 16-byte aligned extents, raw or as one
//! zstd frame, deduplicated by SHA-256 across all packages.

use std::collections::{BTreeMap, HashMap, btree_map};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};

use sha2::{Digest as _, Sha256};

use super::error::{NupError, NupResult};
use super::format::{
    CODEC_RAW, CODEC_ZSTD, DIR_SIZE, DirRecord, EXTENT_ALIGN, FILE_SIZE, FLAG_STANDALONE_UPDATE,
    FileRecord, MAX_NODES, MAX_TOC_SIZE, MAX_TOTAL_META_SIZE, MAX_TREE_PATH_BYTES, NO_DIR, NupKind,
    PACKAGE_SIZE, PackageRecord, SUPERBLOCK_SIZE, Superblock, TOC_HEADER_SIZE, TocHeader, align16,
    check_package_roles, encode_meta, sha256, uuid,
};
use super::{Digest, FileId, TreeNode};
use crate::util::{CancelToken, Cancelled, is_safe_dirent_name};

/// Bytes read before choosing a codec. Files up to this size are
/// compressed in one shot and stored raw unless the frame is smaller;
/// larger ones are streamed as zstd only when this prefix compresses, so
/// every source is read exactly once.
const PREFIX_SIZE: u64 = 1 << 20;

/// Marks a file index in a child slot until the directory count is final.
const FILE_TAG: u32 = 1 << 31;

/// One package to store: identity, meta TLVs, and its file tree.
#[derive(Debug, Clone)]
pub struct NupPackageSpec {
    /// Program or add-on title id, stored verbatim.
    pub title_id: u64,
    /// Content version, stored verbatim.
    pub version: u32,
    pub kind: NupKind,
    /// An update stored without its base. Required on every update of a
    /// container without a base, forbidden everywhere else.
    pub standalone: bool,
    /// `(type, payload)` meta TLVs, stored sorted by type.
    pub meta: Vec<(u16, Vec<u8>)>,
    /// Directories and files relative to the package root. Missing parent
    /// directories are created.
    pub tree: Vec<TreeNode>,
}

#[derive(Clone, Copy)]
struct Extent {
    offset: u64,
    size: u64,
    codec: u8,
}

/// Where the spec puts every empty file.
const EMPTY: Extent = Extent {
    offset: 0,
    size: 0,
    codec: CODEC_RAW,
};

struct Slot {
    path: String,
    /// Byte offset of the file name inside `path`.
    name_at: usize,
    /// String pool offset and length of the name.
    name: (u32, u32),
    size: u64,
    stored: Option<(Extent, [u8; 32])>,
}

/// Per package, every declared file path with the id to write it under.
pub type NupFileIds = Vec<Vec<(String, FileId)>>;

/// Writes a NUP container: [`NupWriter::create`], then
/// [`NupWriter::write_file`] once per declared file, then
/// [`NupWriter::finish`]. The same declarations and file data written in
/// the same order give the same bytes.
pub struct NupWriter {
    out: File,
    level: i32,
    compressor: zstd::bulk::Compressor<'static>,
    packages: Vec<PackageRecord>,
    metas: Vec<Vec<u8>>,
    dirs: Vec<DirRecord>,
    files: Vec<Slot>,
    children: Vec<u32>,
    pool: Vec<u8>,
    toc_size: u64,
    blob_offset: u64,
    /// End of the last stored extent.
    cursor: u64,
    extents: HashMap<[u8; 32], Extent>,
}

#[derive(Default)]
struct DirNode {
    entries: BTreeMap<String, Node>,
}

enum Node {
    Dir(DirNode),
    File(u64),
}

impl NupWriter {
    /// Lays out every package tree and reserves the TOC space at the start
    /// of `out`. Returns the writer and, per package, each file path with
    /// the id to pass to [`NupWriter::write_file`]. `level` is the zstd
    /// level.
    ///
    /// # Errors
    ///
    /// [`NupError::InvalidPackages`] for an empty set, more than one base,
    /// or a standalone flag that breaks the base rule;
    /// [`NupError::UnsafeName`] or [`NupError::DuplicatePath`] for a bad
    /// tree; [`NupError::LimitExceeded`] when a count, the TOC, a meta
    /// block or all of them exceed what the reader accepts; zstd setup
    /// errors.
    pub fn create(
        out: File,
        pkgs: Vec<NupPackageSpec>,
        level: i32,
    ) -> NupResult<(Self, NupFileIds)> {
        if pkgs.is_empty() {
            return Err(NupError::InvalidPackages("no packages"));
        }
        check_package_roles(pkgs.iter().map(|p| (p.kind, p.standalone)))?;
        let mut compressor = zstd::bulk::Compressor::new(level)?;
        compressor.include_contentsize(true)?;
        let mut writer = Self {
            out,
            level,
            compressor,
            packages: Vec::with_capacity(pkgs.len()),
            metas: Vec::with_capacity(pkgs.len()),
            dirs: Vec::new(),
            files: Vec::new(),
            children: Vec::new(),
            pool: Vec::new(),
            toc_size: 0,
            blob_offset: 0,
            cursor: 0,
            extents: HashMap::new(),
        };
        let mut dir_names = Vec::new();
        let mut path_bytes = 0u64;
        let mut meta_total = 0u64;
        let mut ids = Vec::with_capacity(pkgs.len());
        for mut spec in pkgs {
            let root = build_tree(&spec.tree)?;
            let root_dir = writer.dirs.len() as u32;
            ids.push(writer.add_tree(root, &mut dir_names, &mut path_bytes));
            if writer.dirs.len() as u64 + writer.files.len() as u64 > MAX_NODES {
                return Err(NupError::LimitExceeded("too many directories and files"));
            }
            if path_bytes > MAX_TREE_PATH_BYTES {
                return Err(NupError::LimitExceeded("total tree path length"));
            }
            spec.meta.sort_by_key(|(ty, _)| *ty);
            let meta = encode_meta(&spec.meta)?;
            meta_total += meta.len() as u64;
            if meta_total > MAX_TOTAL_META_SIZE {
                return Err(NupError::LimitExceeded("total package meta size"));
            }
            writer.metas.push(meta);
            writer.packages.push(PackageRecord {
                title_id: spec.title_id,
                root_dir,
                exefs_dir: NO_DIR,
                romfs_dir: NO_DIR,
                version: spec.version,
                kind: spec.kind.to_u8(),
                flags: if spec.standalone {
                    FLAG_STANDALONE_UPDATE
                } else {
                    0
                },
                meta_offset: 0,
                meta_size: 0,
            });
        }
        writer.finish_layout(&dir_names);
        writer.toc_size = (TOC_HEADER_SIZE
            + writer.packages.len() * PACKAGE_SIZE
            + writer.dirs.len() * DIR_SIZE
            + writer.files.len() * FILE_SIZE
            + writer.children.len() * 4
            + writer.pool.len()) as u64;
        if writer.toc_size > MAX_TOC_SIZE {
            return Err(NupError::LimitExceeded("table of contents size"));
        }
        writer.blob_offset = align16(SUPERBLOCK_SIZE as u64 + writer.toc_size);
        writer.cursor = writer.blob_offset;
        Ok((writer, ids))
    }

    /// Numbers one package tree: directories in pre-order, each directory's
    /// files before its subdirectories, and its children in name order in
    /// one contiguous slot range.
    fn add_tree(
        &mut self,
        root: DirNode,
        dir_names: &mut Vec<String>,
        path_bytes: &mut u64,
    ) -> Vec<(String, FileId)> {
        let mut ids = Vec::new();
        let mut stack = vec![(root, String::new(), None::<usize>)];
        while let Some((node, path, slot)) = stack.pop() {
            let id = self.dirs.len() as u32;
            if let Some(slot) = slot {
                self.children[slot] = id;
            }
            let first = self.children.len();
            dir_names.push(path.rsplit('/').next().unwrap_or_default().to_owned());
            self.dirs.push(DirRecord {
                name_offset: 0,
                name_len: 0,
                first_child: first as u32,
                child_count: node.entries.len() as u32,
            });
            self.children.resize(first + node.entries.len(), 0);
            let mut subdirs = Vec::new();
            for (i, (name, node)) in node.entries.into_iter().enumerate() {
                let child = if path.is_empty() {
                    name
                } else {
                    format!("{path}/{name}")
                };
                *path_bytes += child.len() as u64;
                match node {
                    Node::File(size) => {
                        let file = FileId(self.files.len() as u32);
                        self.children[first + i] = FILE_TAG | file.0;
                        ids.push((child.clone(), file));
                        self.files.push(Slot {
                            name_at: child.rfind('/').map_or(0, |at| at + 1),
                            path: child,
                            name: (0, 0),
                            size,
                            stored: None,
                        });
                    }
                    Node::Dir(dir) => subdirs.push((dir, child, Some(first + i))),
                }
            }
            stack.extend(subdirs.into_iter().rev());
        }
        ids
    }

    /// Interns names (directories first, then files, each in id order),
    /// points packages at their `exefs`/`romfs` directories when those hold
    /// a file, and turns tagged child slots into node ids.
    fn finish_layout(&mut self, dir_names: &[String]) {
        let mut offsets = HashMap::new();
        let dir_ranges: Vec<_> = dir_names
            .iter()
            .map(|name| intern(&mut self.pool, &mut offsets, name))
            .collect();
        let file_ranges: Vec<_> = self
            .files
            .iter()
            .map(|f| intern(&mut self.pool, &mut offsets, &f.path[f.name_at..]))
            .collect();
        for (dir, (offset, len)) in self.dirs.iter_mut().zip(dir_ranges) {
            dir.name_offset = offset;
            dir.name_len = len;
        }
        for (file, name) in self.files.iter_mut().zip(file_ranges) {
            file.name = name;
        }

        let slots = |dir: &DirRecord| {
            dir.first_child as usize..(dir.first_child + dir.child_count) as usize
        };
        // Pre-order numbering places every subdirectory after its parent.
        let mut has_files = vec![false; self.dirs.len()];
        for d in (0..self.dirs.len()).rev() {
            has_files[d] = self.children[slots(&self.dirs[d])]
                .iter()
                .any(|&c| c & FILE_TAG != 0 || has_files[c as usize]);
        }
        for pkg in &mut self.packages {
            for &child in &self.children[slots(&self.dirs[pkg.root_dir as usize])] {
                if child & FILE_TAG != 0 || !has_files[child as usize] {
                    continue;
                }
                match dir_names[child as usize].as_str() {
                    "exefs" => pkg.exefs_dir = child,
                    "romfs" => pkg.romfs_dir = child,
                    _ => {}
                }
            }
        }
        let dir_count = self.dirs.len() as u32;
        for child in &mut self.children {
            if *child & FILE_TAG != 0 {
                *child = dir_count + (*child & !FILE_TAG);
            }
        }
    }

    /// Stores the bytes of a declared file, read once from `src`, and
    /// returns their digest. Files may arrive in any order; bytes already
    /// stored for another file are referenced instead of stored again.
    ///
    /// # Errors
    ///
    /// [`NupError::SizeMismatch`] when `src` is shorter or longer than the
    /// declared size, [`NupError::AlreadyWritten`],
    /// [`NupError::UnknownFileId`], [`NupError::Cancelled`] when `cancel`
    /// fires, and I/O or zstd errors. The file stays unwritten on error.
    pub fn write_file(
        &mut self,
        id: FileId,
        src: &mut dyn Read,
        cancel: &CancelToken,
    ) -> NupResult<Digest> {
        let slot = self
            .files
            .get(id.0 as usize)
            .ok_or(NupError::UnknownFileId)?;
        if slot.stored.is_some() {
            return Err(NupError::AlreadyWritten(slot.path.clone()));
        }
        let size = slot.size;
        let mut source = Source {
            src,
            size,
            remaining: size,
            hasher: Sha256::new(),
            path: slot.path.clone(),
            cancel,
        };
        let mut buf = vec![0u8; size.min(PREFIX_SIZE) as usize];
        source.fill(&mut buf)?;
        let (sha, extent) = if source.remaining == 0 {
            let sha = source.finish()?;
            if size == 0 {
                (sha, EMPTY)
            } else if let Some(&prior) = self.extents.get(&sha) {
                (sha, prior)
            } else {
                let packed = self.compressor.compress(&buf)?;
                let (payload, codec) = if packed.len() < buf.len() {
                    (&packed, CODEC_ZSTD)
                } else {
                    (&buf, CODEC_RAW)
                };
                let start = self.start_extent()?;
                self.out.write_all(payload)?;
                (sha, self.commit(sha, start, codec)?)
            }
        } else {
            let start = self.start_extent()?;
            let codec = if self.compressor.compress(&buf)?.len() < buf.len() {
                let mut encoder = zstd::stream::write::Encoder::new(&mut self.out, self.level)?;
                encoder.set_pledged_src_size(Some(size))?;
                // Multithreaded zstd output is the same for any worker count,
                // so the bytes do not depend on the machine.
                let workers = crate::util::worker_pool::parallelism().min(u32::MAX as usize);
                encoder.multithread(workers as u32)?;
                source.copy(&mut buf, &mut encoder)?;
                encoder.finish()?;
                CODEC_ZSTD
            } else {
                source.copy(&mut buf, &mut self.out)?;
                CODEC_RAW
            };
            let sha = source.finish()?;
            match self.extents.get(&sha) {
                // The cursor stays put, so the next extent overwrites this copy.
                Some(&prior) => (sha, prior),
                None => (sha, self.commit(sha, start, codec)?),
            }
        };
        self.files[id.0 as usize].stored = Some((extent, sha));
        Ok(Digest { size, sha256: sha })
    }

    /// Stores file `id` as the bytes a file written before holds, given the
    /// digest [`write_file`](Self::write_file) returned for it, without
    /// reading them again.
    ///
    /// # Errors
    ///
    /// [`NupError::SizeMismatch`] when `id` declares another size,
    /// [`NupError::UnknownDigest`] when no written file has `digest`,
    /// [`NupError::AlreadyWritten`] and [`NupError::UnknownFileId`].
    pub fn link_file(&mut self, id: FileId, digest: Digest) -> NupResult<()> {
        let slot = self
            .files
            .get(id.0 as usize)
            .ok_or(NupError::UnknownFileId)?;
        if slot.stored.is_some() {
            return Err(NupError::AlreadyWritten(slot.path.clone()));
        }
        if slot.size != digest.size {
            return Err(NupError::SizeMismatch {
                path: slot.path.clone(),
                expected: slot.size,
            });
        }
        let extent = match self.extents.get(&digest.sha256) {
            Some(&extent) if digest.size > 0 => extent,
            None if digest.size == 0 && digest.sha256 == sha256(&[]) => EMPTY,
            _ => return Err(NupError::UnknownDigest),
        };
        self.files[id.0 as usize].stored = Some((extent, digest.sha256));
        Ok(())
    }

    /// Zero-pads the blob up to the next aligned offset and returns it.
    fn start_extent(&mut self) -> io::Result<u64> {
        let start = align16(self.cursor);
        self.out.seek(SeekFrom::Start(self.cursor))?;
        self.out
            .write_all(&[0; EXTENT_ALIGN as usize][..(start - self.cursor) as usize])?;
        Ok(start)
    }

    /// Records the extent that ends at the current write position.
    fn commit(&mut self, sha: [u8; 32], start: u64, codec: u8) -> io::Result<Extent> {
        let end = self.out.stream_position()?;
        let extent = Extent {
            offset: start,
            size: end - start,
            codec,
        };
        self.extents.insert(sha, extent);
        self.cursor = end;
        Ok(extent)
    }

    /// Writes the meta blocks after the last extent, then the TOC and the
    /// superblock, and returns the finished file.
    ///
    /// # Errors
    ///
    /// [`NupError::Unwritten`] when a declared file was never written, and
    /// I/O errors.
    pub fn finish(mut self) -> NupResult<File> {
        let mut end = self.cursor;
        for (pkg, meta) in self.packages.iter_mut().zip(&self.metas) {
            if !meta.is_empty() {
                pkg.meta_offset = end;
                pkg.meta_size = meta.len() as u32;
                end += meta.len() as u64;
            }
        }
        let toc = self.encode_toc()?;
        self.out.seek(SeekFrom::Start(self.cursor))?;
        for meta in &self.metas {
            self.out.write_all(meta)?;
        }
        let superblock = Superblock {
            header_size: SUPERBLOCK_SIZE as u16,
            header_version: 1,
            toc_offset: SUPERBLOCK_SIZE as u64,
            toc_size: self.toc_size,
            toc_sha256: sha256(&toc),
            blob_offset: self.blob_offset,
            file_size: end,
            package_count: self.packages.len() as u32,
            flags: 0,
            uuid: uuid(&self.packages),
        };
        self.out.seek(SeekFrom::Start(0))?;
        self.out.write_all(&superblock.encode())?;
        self.out.write_all(&toc)?;
        let gap = self.blob_offset - SUPERBLOCK_SIZE as u64 - self.toc_size;
        self.out.write_all(&[0; 16][..gap as usize])?;
        self.out.set_len(end)?;
        Ok(self.out)
    }

    fn encode_toc(&self) -> NupResult<Vec<u8>> {
        let mut toc = Vec::with_capacity(self.toc_size as usize);
        TocHeader {
            package_count: self.packages.len() as u32,
            dir_count: self.dirs.len() as u64,
            file_count: self.files.len() as u64,
            pool_offset: self.toc_size - self.pool.len() as u64,
            pool_size: self.pool.len() as u64,
        }
        .encode(&mut toc);
        for pkg in &self.packages {
            pkg.encode(&mut toc);
        }
        for dir in &self.dirs {
            dir.encode(&mut toc);
        }
        for file in &self.files {
            let (extent, sha256) = file
                .stored
                .ok_or_else(|| NupError::Unwritten(file.path.clone()))?;
            FileRecord {
                name_offset: file.name.0,
                name_len: file.name.1,
                size: file.size,
                extent_offset: extent.offset,
                extent_size: extent.size,
                sha256,
                codec: extent.codec,
            }
            .encode(&mut toc);
        }
        for child in &self.children {
            toc.extend_from_slice(&child.to_le_bytes());
        }
        toc.extend_from_slice(&self.pool);
        Ok(toc)
    }
}

fn intern<'a>(
    pool: &mut Vec<u8>,
    offsets: &mut HashMap<&'a str, u32>,
    name: &'a str,
) -> (u32, u32) {
    let offset = *offsets.entry(name).or_insert_with(|| {
        let offset = pool.len() as u32;
        pool.extend_from_slice(name.as_bytes());
        offset
    });
    (offset, name.len() as u32)
}

/// Builds the nested tree of one package from its declared nodes.
fn build_tree(nodes: &[TreeNode]) -> NupResult<DirNode> {
    let mut root = DirNode::default();
    for node in nodes {
        let duplicate = || NupError::DuplicatePath(node.path.clone());
        let mut parts = node.path.split('/');
        let name = parts.next_back().unwrap_or_default();
        if !node.path.split('/').all(is_safe_dirent_name) {
            return Err(NupError::UnsafeName(node.path.clone()));
        }
        let mut dir = &mut root;
        for part in parts {
            dir = match dir
                .entries
                .entry(part.to_owned())
                .or_insert_with(|| Node::Dir(DirNode::default()))
            {
                Node::Dir(sub) => sub,
                Node::File(_) => return Err(duplicate()),
            };
        }
        match (dir.entries.entry(name.to_owned()), node.size) {
            (btree_map::Entry::Vacant(slot), size) => {
                slot.insert(size.map_or_else(|| Node::Dir(DirNode::default()), Node::File));
            }
            (btree_map::Entry::Occupied(slot), None) if matches!(slot.get(), Node::Dir(_)) => {}
            _ => return Err(duplicate()),
        }
    }
    Ok(root)
}

/// The declared bytes of one file, hashed as they are read.
struct Source<'a> {
    src: &'a mut dyn Read,
    size: u64,
    remaining: u64,
    hasher: Sha256,
    path: String,
    cancel: &'a CancelToken,
}

impl Source<'_> {
    fn mismatch(&self) -> NupError {
        NupError::SizeMismatch {
            path: self.path.clone(),
            expected: self.size,
        }
    }

    /// Fills `buf`, or the declared bytes left when fewer, and returns how
    /// many were read; 0 once every declared byte was read.
    fn fill(&mut self, buf: &mut [u8]) -> NupResult<usize> {
        if self.cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        let n = buf
            .len()
            .min(usize::try_from(self.remaining).unwrap_or(usize::MAX));
        self.src.read_exact(&mut buf[..n]).map_err(|err| {
            if err.kind() == io::ErrorKind::UnexpectedEof {
                self.mismatch()
            } else {
                err.into()
            }
        })?;
        self.hasher.update(&buf[..n]);
        self.remaining -= n as u64;
        Ok(n)
    }

    /// Writes the bytes already in `buf`, then the rest of the source.
    fn copy(&mut self, buf: &mut [u8], out: &mut impl Write) -> NupResult<()> {
        out.write_all(buf)?;
        loop {
            let n = self.fill(buf)?;
            if n == 0 {
                return Ok(());
            }
            out.write_all(&buf[..n])?;
        }
    }

    /// Checks that the source ends after the declared bytes and returns
    /// their SHA-256.
    fn finish(self) -> NupResult<[u8; 32]> {
        if io::copy(&mut (&mut *self.src).take(1), &mut io::sink())? != 0 {
            return Err(self.mismatch());
        }
        Ok(self.hasher.finalize().into())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;
    use crate::nintendo::nup::NupReader;
    use crate::nintendo::nup::format::TLV_TITLE_NAME;
    use crate::nintendo::nup::test_fixtures::{Pkg, compressible, noise, pkg, read_all, write};

    fn read(reader: &NupReader, id: FileId) -> Vec<u8> {
        let mut bytes = Vec::new();
        reader
            .open_file(id)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        bytes
    }

    fn file_id(reader: &NupReader, pkg: usize, path: &str) -> FileId {
        reader
            .tree(pkg)
            .into_iter()
            .find(|(node, _)| node.path == path)
            .and_then(|(_, id)| id)
            .unwrap()
    }

    fn create(pkgs: Vec<NupPackageSpec>) -> NupResult<(NupWriter, NupFileIds)> {
        NupWriter::create(tempfile::tempfile().unwrap(), pkgs, 3)
    }

    fn three_packages() -> Vec<Pkg> {
        let big = compressible(3 << 20);
        let random = noise(300_000, 1);
        let mut base = pkg(
            NupKind::Base,
            0x0100_0000_0000_1000,
            &[
                ("exefs/main", b"NSO0 main"),
                ("exefs/main.npdm", b"META npdm"),
                ("romfs/big.bin", &big),
                ("romfs/random.bin", &random),
                ("romfs/small.txt", &compressible(4096)),
                ("romfs/empty", b""),
                ("romfs/a/b/c/d/e/deep.txt", b"deep"),
            ],
        );
        base.spec.meta = vec![
            (TLV_TITLE_NAME, b"Game".to_vec()),
            (0x0001, b"META npdm".to_vec()),
        ];
        base.spec.tree.push(TreeNode {
            path: "romfs/emptydir".into(),
            size: None,
        });
        let mut update = pkg(
            NupKind::Update,
            0x0100_0000_0000_1800,
            &[("exefs/main", b"NSO0 patched"), ("romfs/big.bin", &big)],
        );
        update.spec.version = 0x10000;
        let addon = pkg(
            NupKind::Addon,
            0x0100_0000_0000_2001,
            &[("romfs/random.bin", &random), ("romfs/dlc.bin", b"dlc")],
        );
        vec![base, update, addon]
    }

    #[test]
    fn packages_round_trip_with_dedup_and_both_codecs() {
        let pkgs = three_packages();
        let expected: Vec<_> = pkgs.iter().map(|p| p.files.clone()).collect();
        let mut file = write(pkgs);
        let len = file.metadata().unwrap().len();
        let reader = NupReader::open(file.try_clone().unwrap()).unwrap();

        let kinds: Vec<_> = reader.packages().iter().map(|p| p.kind).collect();
        assert_eq!(kinds, [NupKind::Base, NupKind::Update, NupKind::Addon]);
        assert_eq!(reader.packages()[1].version, 0x10000);
        assert_eq!(reader.packages()[0].exefs.as_deref(), Some("exefs"));
        assert_eq!(reader.packages()[0].romfs.as_deref(), Some("romfs"));
        assert_eq!(reader.packages()[2].exefs, None);
        for (pkg, files) in expected.iter().enumerate() {
            for (path, data) in files {
                assert_eq!(&read(&reader, file_id(&reader, pkg, path)), data, "{path}");
            }
        }
        let tree = reader.tree(0);
        assert!(
            tree.iter()
                .any(|(n, id)| n.path == "romfs/emptydir" && id.is_none())
        );
        let paths: Vec<_> = tree.iter().map(|(n, _)| n.path.as_str()).collect();
        assert_eq!(paths[..3], ["exefs", "exefs/main", "exefs/main.npdm"]);

        let info = |pkg, path| {
            let id = file_id(&reader, pkg, path);
            let f = &reader.files[id.0 as usize];
            (f.extent_offset, f.extent_size, f.codec)
        };
        assert_eq!(info(0, "romfs/big.bin"), info(1, "romfs/big.bin"));
        assert_eq!(info(0, "romfs/random.bin"), info(2, "romfs/random.bin"));
        assert_eq!(info(0, "romfs/big.bin").2, CODEC_ZSTD);
        assert_eq!(info(0, "romfs/small.txt").2, CODEC_ZSTD);
        assert_eq!(info(0, "romfs/random.bin").2, CODEC_RAW);
        assert_eq!(info(0, "romfs/empty"), (0, 0, CODEC_RAW));

        let bytes = read_all(&mut file);
        for path in ["romfs/big.bin", "romfs/small.txt"] {
            let (offset, _, _) = info(0, path);
            let size = reader.file_info(file_id(&reader, 0, path)).0;
            let frame = &bytes[offset as usize..];
            assert_eq!(
                zstd::zstd_safe::get_frame_content_size(frame).unwrap(),
                Some(size),
                "{path}"
            );
        }
        assert_eq!(bytes.len() as u64, len);
        let blob_offset = u64::from_le_bytes(bytes[0x38..0x40].try_into().unwrap());
        assert!(blob_offset.is_multiple_of(16));
        assert_eq!(
            reader.meta(0).unwrap(),
            vec![
                (0x0001, b"META npdm".to_vec()),
                (TLV_TITLE_NAME, b"Game".to_vec())
            ]
        );
        assert!(reader.meta(1).unwrap().is_empty());
        let records: Vec<_> = reader
            .packages()
            .iter()
            .map(|p| PackageRecord {
                title_id: p.title_id,
                root_dir: 0,
                exefs_dir: NO_DIR,
                romfs_dir: NO_DIR,
                version: p.version,
                kind: p.kind.to_u8(),
                flags: 0,
                meta_offset: 0,
                meta_size: 0,
            })
            .collect();
        assert_eq!(bytes[0x50..0x60], uuid(&records));
    }

    #[test]
    fn output_is_deterministic_and_order_independent() {
        let first = read_all(&mut write(three_packages()));
        assert_eq!(first, read_all(&mut write(three_packages())));

        let pkgs = three_packages();
        let (specs, data): (Vec<_>, Vec<_>) = pkgs.into_iter().map(|p| (p.spec, p.files)).unzip();
        let (mut writer, ids) = create(specs).unwrap();
        let mut jobs: Vec<_> = data
            .iter()
            .zip(ids)
            .flat_map(|(files, ids)| {
                ids.into_iter().map(move |(path, id)| {
                    (
                        id,
                        files.iter().find(|(p, _)| *p == path).unwrap().1.clone(),
                    )
                })
            })
            .collect();
        jobs.reverse();
        for (id, bytes) in jobs {
            writer
                .write_file(id, &mut bytes.as_slice(), &CancelToken::new())
                .unwrap();
        }
        let reader = NupReader::open(writer.finish().unwrap()).unwrap();
        assert_eq!(read(&reader, file_id(&reader, 2, "romfs/dlc.bin")), b"dlc");
        assert_eq!(
            read(&reader, file_id(&reader, 1, "romfs/big.bin")),
            compressible(3 << 20)
        );
    }

    #[test]
    fn deep_trees_round_trip() {
        let path = (0..300)
            .map(|i| format!("d{i}"))
            .collect::<Vec<_>>()
            .join("/")
            + "/leaf";
        let reader = NupReader::open(write(vec![pkg(
            NupKind::Base,
            1,
            &[(&path, b"leaf"), ("romfs/x", b"x")],
        )]))
        .unwrap();
        assert_eq!(read(&reader, file_id(&reader, 0, &path)), b"leaf");
        assert_eq!(reader.tree(0).len(), 300 + 1 + 2);
    }

    #[test]
    fn empty_content_dirs_are_not_marked() {
        let mut base = pkg(NupKind::Base, 1, &[("romfs/a", b"a")]);
        base.spec.tree.push(TreeNode {
            path: "exefs/sub".into(),
            size: None,
        });
        let reader = NupReader::open(write(vec![base])).unwrap();
        assert_eq!(reader.packages()[0].exefs, None);
        assert_eq!(reader.packages()[0].romfs.as_deref(), Some("romfs"));
    }

    #[test]
    fn standalone_updates_need_no_base() {
        let mut update = pkg(NupKind::Update, 1, &[("romfs/a", b"a")]);
        update.spec.standalone = true;
        let reader = NupReader::open(write(vec![update])).unwrap();
        assert!(reader.packages()[0].standalone);
    }

    #[test]
    fn create_rejects_bad_package_sets() {
        let spec = |kind, standalone| NupPackageSpec {
            standalone,
            ..pkg(kind, 1, &[]).spec
        };
        for set in [
            vec![],
            vec![spec(NupKind::Base, false), spec(NupKind::Base, false)],
            vec![spec(NupKind::Update, false)],
            vec![spec(NupKind::Base, false), spec(NupKind::Update, true)],
            vec![spec(NupKind::Addon, true)],
        ] {
            assert!(matches!(create(set), Err(NupError::InvalidPackages(_))));
        }
    }

    #[test]
    fn create_rejects_bad_trees() {
        let tree = |paths: &[(&str, Option<u64>)]| {
            let mut spec = pkg(NupKind::Base, 1, &[]).spec;
            spec.tree = paths
                .iter()
                .map(|(path, size)| TreeNode {
                    path: (*path).to_owned(),
                    size: *size,
                })
                .collect();
            create(vec![spec]).err()
        };
        for bad in ["../x", "a//b", "/a", "a/./b", "", "a\\b"] {
            assert!(
                matches!(tree(&[(bad, Some(1))]), Some(NupError::UnsafeName(_))),
                "{bad}"
            );
        }
        for paths in [
            &[("a", Some(1)), ("a", Some(1))][..],
            &[("a", Some(1)), ("a/b", Some(1))],
            &[("a/b", Some(1)), ("a", Some(1))],
            &[("a", None), ("a", Some(1))],
        ] {
            assert!(
                matches!(tree(paths), Some(NupError::DuplicatePath(_))),
                "{paths:?}"
            );
        }
        assert!(tree(&[("a", None), ("a", None), ("a/b", Some(0))]).is_none());
    }

    #[test]
    fn write_checks_size_ids_and_completeness() {
        let base = pkg(NupKind::Base, 1, &[("a", b"abc"), ("b", b"")]);
        let (mut writer, ids) = create(vec![base.spec]).unwrap();
        let a = ids[0][0].1;
        let cancel = CancelToken::new();
        for wrong in [&b"ab"[..], b"abcd"] {
            assert!(matches!(
                writer.write_file(a, &mut &wrong[..], &cancel),
                Err(NupError::SizeMismatch { expected: 3, .. })
            ));
        }
        assert!(matches!(
            writer.write_file(FileId(9), &mut &b""[..], &cancel),
            Err(NupError::UnknownFileId)
        ));
        let digest = writer.write_file(a, &mut &b"abc"[..], &cancel).unwrap();
        assert_eq!(
            digest,
            Digest {
                size: 3,
                sha256: sha256(b"abc")
            }
        );
        assert!(matches!(
            writer.write_file(a, &mut &b"abc"[..], &cancel),
            Err(NupError::AlreadyWritten(_))
        ));
        assert!(matches!(writer.finish(), Err(NupError::Unwritten(path)) if path == "b"));
    }

    #[test]
    fn link_file_reuses_written_bytes_and_checks_the_digest() {
        let files: &[(&str, &[u8])] = &[("a", b"abc"), ("b", b"abc"), ("c", b"xyz"), ("e", b"")];
        let base = pkg(NupKind::Base, 1, files);
        let (mut writer, ids) = create(vec![base.spec]).unwrap();
        let id = |path: &str| ids[0].iter().find(|(p, _)| p == path).unwrap().1;
        let cancel = CancelToken::new();
        let abc = writer
            .write_file(id("a"), &mut &b"abc"[..], &cancel)
            .unwrap();
        let xyz = Digest {
            size: 3,
            sha256: sha256(b"xyz"),
        };
        let empty = Digest {
            size: 0,
            sha256: sha256(b""),
        };

        assert!(matches!(
            writer.link_file(id("c"), xyz),
            Err(NupError::UnknownDigest)
        ));
        assert!(matches!(
            writer.link_file(id("e"), abc),
            Err(NupError::SizeMismatch { expected: 0, .. })
        ));
        writer.link_file(id("b"), abc).unwrap();
        writer.link_file(id("e"), empty).unwrap();
        writer
            .write_file(id("c"), &mut &b"xyz"[..], &cancel)
            .unwrap();
        let reader = NupReader::open(writer.finish().unwrap()).unwrap();
        assert_eq!(read(&reader, file_id(&reader, 0, "b")), b"abc");
        assert_eq!(read(&reader, file_id(&reader, 0, "e")), b"");
    }

    #[test]
    fn cancelled_write_returns_the_marker() {
        let base = pkg(NupKind::Base, 1, &[("a", &compressible(3 << 20))]);
        let (mut writer, ids) = create(vec![base.spec]).unwrap();
        let cancel = CancelToken::new();
        cancel.cancel();
        let err = writer
            .write_file(ids[0][0].1, &mut base.files[0].1.as_slice(), &cancel)
            .unwrap_err();
        assert!(matches!(err, NupError::Cancelled(_)));
        assert!(Cancelled::in_chain(&anyhow::Error::from(err)));
    }

    #[test]
    fn cancel_from_the_source_keeps_the_marker() {
        struct Cancelling;
        impl Read for Cancelling {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other(Cancelled))
            }
        }
        let base = pkg(NupKind::Base, 1, &[("a", b"abc")]);
        let (mut writer, ids) = create(vec![base.spec]).unwrap();
        let err = writer
            .write_file(ids[0][0].1, &mut Cancelling, &CancelToken::new())
            .unwrap_err();
        assert!(matches!(err, NupError::Cancelled(_)));
    }

    #[test]
    fn duplicate_streamed_extent_is_overwritten() {
        let big = noise(3 << 20, 7);
        let file = write(vec![pkg(
            NupKind::Base,
            1,
            &[("a", &big), ("b", &big), ("c", b"tail")],
        )]);
        assert!(file.metadata().unwrap().len() < 2 * big.len() as u64);
        let reader = NupReader::open(file).unwrap();
        let c = &reader.files[file_id(&reader, 0, "c").0 as usize];
        assert_eq!(
            c.extent_offset,
            align16(reader.files[0].extent_offset + big.len() as u64)
        );
        assert_eq!(read(&reader, file_id(&reader, 0, "b")), big);
    }
}
