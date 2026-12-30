//! Reading of `.x1z` containers.
//!
//! [`Container`] picks the header copy and reads single sections of any
//! package kind. [`Package`] loads the tree and block tables of a base game
//! or DLC, checks every field against the table it points into, and decodes
//! the files on a worker pool. All input is untrusted: nothing is allocated
//! from a declared size before that size is checked.

use std::fs::File;
use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::casefold::{fold, utf16_bytes};
use super::error::{X1zError, X1zResult, corrupt};
use super::format::{
    BLOCK_SIZE, Block, CASEFOLD_ID, Codec, EXTENT_SIZE, Extent, ExtentKind, HEADER_SIZE, Header,
    NODE_SIZE, Node, NodeKind, PackageKind, Section, SectionType, array, check32, hash128,
    is_valid_name,
};
use crate::util::pread::file_read_exact_at;
use crate::util::worker_pool::{
    Admission, Budget, Pool, Worker, drive, parallelism, zstd_dctx_estimate,
};
use crate::util::{CancelToken, Cancelled, extent_end};

const MIB: u64 = 1024 * 1024;
/// Limit for the sections of one package together. They stay in memory while
/// files are read. A 128 KiB block takes 24 bytes there, so a 200 GB game
/// needs 35 MiB for its blocks.
pub(super) const MAX_SECTIONS_TOTAL: u64 = 256 * MIB;
/// Longest folded path, in UTF-16 units.
const MAX_PATH_UNITS: usize = 32_767;
/// Limit for all folded paths together. Names can share pool bytes and nest,
/// so the section sizes alone do not bound the work paths cost.
const MAX_TOTAL_PATH_UNITS: usize = 1 << 27;

/// Largest plain or stored size this implementation reads or writes for a
/// section.
pub(super) fn section_limit(ty: u32) -> u64 {
    const MANIFEST: u32 = SectionType::Manifest as u32;
    const META: u32 = SectionType::Meta as u32;
    match ty {
        MANIFEST => 16 * MIB,
        META => MIB,
        _ => MAX_SECTIONS_TOTAL,
    }
}

/// An open container of any package kind.
pub(crate) struct Container {
    pub(crate) header: Header,
    file: Arc<File>,
    /// What is wrong with the header copies when the file still reads whole.
    pub(super) header_note: Option<&'static str>,
}

impl Container {
    /// Reads and checks the header.
    ///
    /// The copy at the end replaces a start copy whose magic or checksum is
    /// wrong. An in-place edit that was cut short leaves either a new end
    /// copy or bytes after the old end; both read as a whole file.
    ///
    /// # Errors
    ///
    /// Fails when no copy is intact, when the size does not match the file,
    /// and when the version or a feature is not supported.
    pub(crate) fn open(file: File) -> X1zResult<Self> {
        const HEADER_LEN: u64 = HEADER_SIZE as u64;
        let actual = file.metadata()?.len();
        let mut first = [0u8; HEADER_SIZE];
        file_read_exact_at(&file, &mut first[..actual.min(HEADER_LEN) as usize], 0)?;
        if actual < 2 * HEADER_LEN {
            return Err(if Header::has_magic(&first) {
                corrupt("the file is truncated")
            } else {
                X1zError::BadMagic
            });
        }
        let mut last = [0u8; HEADER_SIZE];
        file_read_exact_at(&file, &mut last, actual - HEADER_LEN)?;

        let first_intact = Header::is_intact(&first);
        if !first_intact && !Header::is_intact(&last) {
            return Err(if Header::has_magic(&first) {
                X1zError::BadHeader
            } else {
                X1zError::BadMagic
            });
        }
        let mut header = Header::decode(if first_intact { &first } else { &last })?;
        let mut header_note = None;
        if !first_intact {
            header_note =
                Some("the header at the start of the file is damaged; the copy at its end is used");
        }
        if header.file_size != actual {
            let mismatch = X1zError::SizeMismatch {
                declared: header.file_size,
                actual,
            };
            if !first_intact {
                return Err(mismatch);
            }
            let edited = Header::is_intact(&last)
                .then(|| Header::decode(&last).ok())
                .flatten()
                .filter(|edited| edited.file_size == actual);
            if let Some(edited) = edited {
                header = edited;
            } else {
                if !(2 * HEADER_LEN..actual).contains(&header.file_size) {
                    return Err(mismatch);
                }
                let mut old_footer = [0u8; HEADER_SIZE];
                file_read_exact_at(&file, &mut old_footer, header.file_size - HEADER_LEN)?;
                if old_footer != first {
                    return Err(mismatch);
                }
            }
            header_note = Some("an edit of this file was interrupted; its contents are intact");
        } else if first_intact && first != last {
            header_note = Some(if Header::is_intact(&last) {
                "the header copy at the end of the file differs from the one at its start, which is used"
            } else {
                "the header copy at the end of the file is damaged"
            });
        }
        Ok(Self {
            header,
            file: Arc::new(file),
            header_note,
        })
    }

    /// Reads a section and checks its hash. `None` when the file has none of
    /// this type.
    ///
    /// # Errors
    ///
    /// Fails when the section is too large, out of bounds, or damaged.
    pub(crate) fn section(&self, ty: SectionType) -> X1zResult<Option<Vec<u8>>> {
        self.find(ty)
            .map(|section| self.read_section(section))
            .transpose()
    }

    /// [`Self::section`] for a section every base game and DLC must have.
    pub(super) fn required(&self, ty: SectionType) -> X1zResult<Vec<u8>> {
        self.section(ty)?
            .ok_or_else(|| corrupt(format!("section {} is missing", ty as u32)))
    }

    pub(super) fn find(&self, ty: SectionType) -> Option<&Section> {
        self.header
            .sections
            .iter()
            .find(|section| section.ty == ty as u32)
    }

    pub(super) fn read_section(&self, section: &Section) -> X1zResult<Vec<u8>> {
        let ty = section.ty;
        if section.size.max(section.stored_size) > section_limit(ty) {
            return Err(X1zError::UnsupportedFeature(format!(
                "a section of type {ty} with {} bytes",
                section.size
            )));
        }
        if !self.holds(section.offset, section.stored_size) {
            return Err(corrupt(format!("section {ty} is out of bounds")));
        }
        let mut stored = vec![0u8; section.stored_size as usize];
        file_read_exact_at(&self.file, &mut stored, section.offset)?;
        let data = match section.codec {
            0 => stored,
            1 => {
                // The output grows with the data actually decoded, so a
                // false size costs nothing.
                let mut data = Vec::new();
                zstd::stream::read::Decoder::with_buffer(&stored[..])?
                    .single_frame()
                    .take(section.size + 1)
                    .read_to_end(&mut data)
                    .map_err(|err| corrupt(format!("section {ty} does not decompress: {err}")))?;
                data
            }
            codec => {
                return Err(X1zError::UnsupportedFeature(format!(
                    "section codec {codec}"
                )));
            }
        };
        if data.len() as u64 != section.size || hash128(&data) != section.hash {
            return Err(corrupt(format!("section {ty} does not match its hash")));
        }
        Ok(data)
    }

    /// True when the range lies between the two header copies.
    fn holds(&self, offset: u64, size: u64) -> bool {
        let end = self.header.file_size.saturating_sub(HEADER_SIZE as u64);
        offset >= HEADER_SIZE as u64 && extent_end(offset, size, end).is_some()
    }

    /// Refuses the package kinds whose files cannot be read on their own.
    fn require_package(&self) -> X1zResult<()> {
        match self.header.kind {
            PackageKind::Base | PackageKind::Dlc => Ok(()),
            PackageKind::Update => Err(X1zError::Update),
            PackageKind::Bundle => Err(X1zError::Bundle),
        }
    }
}

/// The number of files in a base game or DLC and their total size.
///
/// # Errors
///
/// Fails for updates and bundles, and when the node table is damaged.
pub(crate) fn node_totals(container: &Container) -> X1zResult<(u64, u64)> {
    container.require_package()?;
    let nodes = container.required(SectionType::Nodes)?;
    let (nodes, []) = nodes.as_chunks::<NODE_SIZE>() else {
        return Err(partial_record());
    };
    let mut files = 0;
    let mut bytes = 0u64;
    for node in nodes {
        let node = Node::decode(node)?;
        if node.kind == NodeKind::File {
            files += 1;
            bytes = bytes
                .checked_add(node.size)
                .ok_or_else(|| corrupt("the file sizes overflow"))?;
        }
    }
    Ok((files, bytes))
}

/// Decodes a table. Takes the raw bytes, so that they are freed before the
/// next table is read.
fn records<T>(
    data: Vec<u8>,
    size: usize,
    decode: impl Fn(&[u8]) -> X1zResult<T>,
) -> X1zResult<Vec<T>> {
    if !data.len().is_multiple_of(size) {
        return Err(partial_record());
    }
    let mut records = Vec::with_capacity(data.len() / size);
    for record in data.chunks_exact(size) {
        records.push(decode(record)?);
    }
    Ok(records)
}

fn partial_record() -> X1zError {
    corrupt("a table does not hold whole records")
}

/// The checked node tree of a package.
pub(super) struct Tree {
    pub(super) nodes: Vec<Node>,
    pub(super) strings: Vec<u8>,
    /// Every file, ordered by its full folded path.
    pub(super) files: Vec<u32>,
    /// Every folder except the root, parents first.
    pub(super) folders: Vec<u32>,
}

impl Tree {
    /// Checks that `nodes` form one tree with valid, sorted, unique names.
    ///
    /// # Errors
    ///
    /// Fails when a node is unreachable or reached twice, a name breaks the
    /// name rules, or the paths are too long.
    pub(super) fn new(nodes: Vec<Node>, strings: Vec<u8>) -> X1zResult<Self> {
        if !nodes
            .first()
            .is_some_and(|root| root.kind == NodeKind::Dir && root.parent == 0)
        {
            return Err(corrupt("the tree has no root folder"));
        }
        let mut seen = vec![false; nodes.len()];
        seen[0] = true;
        let mut files = Vec::new();
        let mut folders = Vec::new();
        let mut total_units = 0;
        let mut stack = vec![(0u32, 0usize)];
        while let Some((index, path_units)) = stack.pop() {
            let node = &nodes[index as usize];
            if node.kind == NodeKind::File {
                files.push(index);
                continue;
            }
            if index != 0 {
                folders.push(index);
            }
            if node.count == 0 {
                continue;
            }
            let end =
                extent_end(node.first, node.count.into(), nodes.len() as u64).ok_or_else(|| {
                    corrupt(format!("the children of node {index} are out of bounds"))
                })?;
            let mut children: Vec<(Vec<u16>, u32, usize)> = Vec::new();
            for child in node.first as usize..end as usize {
                if std::mem::replace(&mut seen[child], true) {
                    return Err(corrupt(format!("node {child} is in the tree twice")));
                }
                if nodes[child].parent != index {
                    return Err(corrupt(format!("node {child} names another parent")));
                }
                let name = node_name(&nodes[child], &strings)
                    .ok_or_else(|| corrupt(format!("node {child} has an invalid name")))?;
                let folded = fold(name);
                if children.last().is_some_and(|(last, ..)| *last >= folded) {
                    return Err(corrupt(format!(
                        "the names in the folder of node {child} are not sorted and unique"
                    )));
                }
                let units = path_units + usize::from(index != 0) + folded.len();
                total_units += units;
                if units > MAX_PATH_UNITS || total_units > MAX_TOTAL_PATH_UNITS {
                    return Err(X1zError::UnsupportedFeature("paths of this length".into()));
                }
                children.push((folded, child as u32, units));
            }
            // Whole paths sort differently from names: `a.txt` comes before
            // `a/x`. A separator after folder names gives that order.
            for (folded, child, _) in &mut children {
                if nodes[*child as usize].kind == NodeKind::Dir {
                    folded.push(u16::from(b'/'));
                }
            }
            children.sort_unstable();
            stack.extend(
                children
                    .into_iter()
                    .rev()
                    .map(|(_, child, units)| (child, units)),
            );
        }
        if seen.contains(&false) {
            return Err(corrupt("a node is not in the tree"));
        }
        Ok(Self {
            nodes,
            strings,
            files,
            folders,
        })
    }

    /// The `/`-joined path of a node from the root, in its stored spelling.
    pub(super) fn path(&self, mut index: u32) -> String {
        let mut names = Vec::new();
        while index != 0 {
            let node = &self.nodes[index as usize];
            names.push(node_name(node, &self.strings).expect("Tree::new checked every name"));
            index = node.parent;
        }
        names.reverse();
        names.join("/")
    }

    /// The hash over every file's folded path, size, and content hash.
    pub(super) fn content_id(&self, hashes: &[[u8; 32]]) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new();
        for &file in &self.files {
            hasher.update(&utf16_bytes(&fold(&self.path(file))));
            hasher.update(&[0, 0]);
            hasher.update(&self.nodes[file as usize].size.to_le_bytes());
            hasher.update(&hashes[file as usize]);
        }
        *hasher.finalize().as_bytes()
    }
}

fn node_name<'a>(node: &Node, strings: &'a [u8]) -> Option<&'a str> {
    let start = node.name_off as usize;
    let bytes = strings.get(start..start + usize::from(node.name_len))?;
    std::str::from_utf8(bytes)
        .ok()
        .filter(|name| is_valid_name(name))
}

/// At most one block of a file's data. A chunk of raw data reads like an
/// uncompressed block.
enum Piece {
    Stored(Block),
    Zero(u32),
}

/// A base game or DLC with its tables loaded and checked.
pub(super) struct Package {
    pub(super) container: Container,
    pub(super) tree: Tree,
    pub(super) blocks: Vec<Block>,
    /// The content hash of every node, zero for folders.
    pub(super) hashes: Vec<[u8; 32]>,
    /// The size of all files together.
    pub(super) logical_bytes: u64,
    pub(super) extents: Vec<Extent>,
    raw_checks: Vec<u32>,
    pieces: u64,
}

impl Package {
    /// Opens a base game or DLC and checks its tables. File data is only
    /// checked when it is read.
    ///
    /// # Errors
    ///
    /// Fails for other package kinds, for unsupported features, and when a
    /// table is damaged or points outside its bounds.
    pub(super) fn open(file: File) -> X1zResult<Self> {
        let container = Container::open(file)?;
        container.require_package()?;
        if container.header.casefold_id != CASEFOLD_ID {
            return Err(X1zError::UnsupportedFeature(format!(
                "case folding table {}",
                container.header.casefold_id
            )));
        }
        check_section_sizes(&container)?;

        let nodes = container.required(SectionType::Nodes)?;
        let tree = Tree::new(
            records(nodes, NODE_SIZE, Node::decode)?,
            container.required(SectionType::Strings)?,
        )?;
        let hashes = container.required(SectionType::FileHash)?;
        let hashes = records(hashes, 32, |hash| Ok(array(hash)))?;
        let raw_checks = container.required(SectionType::RawCheck)?;
        let raw_checks = records(raw_checks, 4, |check| Ok(u32::from_le_bytes(array(check))))?;
        let block_size = 1u64 << container.header.block_log2;

        let blocks = container.required(SectionType::Blocks)?;
        let blocks = records(blocks, BLOCK_SIZE, Block::decode)?;
        for (i, block) in blocks.iter().enumerate() {
            let size = u64::from(block.size);
            let stored_size = u64::from(block.stored_size);
            // No codec grows a block to twice its size.
            if !(1..=block_size).contains(&size)
                || !(1..=2 * block_size).contains(&stored_size)
                || (block.codec == Codec::Stored && stored_size != size)
                || !container.holds(block.offset, stored_size)
            {
                return Err(corrupt(format!("block {i} has a wrong size or offset")));
            }
        }

        let extents = container.required(SectionType::Extents)?;
        let extents = records(extents, EXTENT_SIZE, Extent::decode)?;
        // Bytes and pieces before each extent, so that files sharing extents
        // cost no more to check than others.
        let mut before = Vec::with_capacity(extents.len() + 1);
        before.push((0u64, 0u64));
        let mut bytes = 0u64;
        let mut pieces = 0;
        for (i, extent) in extents.iter().enumerate() {
            let count = extent.length.div_ceil(block_size);
            let valid = extent.length > 0
                && match extent.kind {
                    ExtentKind::Blocks => {
                        u64::from(extent.a) == count
                            && extent_end(extent.b, count, blocks.len() as u64).is_some()
                    }
                    ExtentKind::Raw => {
                        container.holds(extent.b, extent.length)
                            && extent_end(extent.c, count, raw_checks.len() as u64).is_some()
                    }
                    ExtentKind::Zero => true,
                };
            bytes = bytes
                .checked_add(extent.length)
                .filter(|_| valid)
                .ok_or_else(|| corrupt(format!("extent {i} has a wrong length or range")))?;
            pieces += count;
            before.push((bytes, pieces));
        }

        let mut logical_bytes = 0u64;
        let mut pieces = 0u64;
        for &file in &tree.files {
            let node = &tree.nodes[file as usize];
            let (first, end) = if node.count == 0 {
                (0, 0)
            } else {
                extent_end(node.first, node.count.into(), extents.len() as u64)
                    .map(|end| (node.first as usize, end as usize))
                    .ok_or_else(|| {
                        corrupt(format!("the extents of node {file} are out of bounds"))
                    })?
            };
            if before[end].0 - before[first].0 != node.size {
                return Err(corrupt(format!(
                    "the extents of node {file} do not add up to its size"
                )));
            }
            let overflow = || corrupt("the file sizes overflow");
            logical_bytes = logical_bytes.checked_add(node.size).ok_or_else(overflow)?;
            pieces += before[end].1 - before[first].1;
        }
        Ok(Self {
            container,
            tree,
            blocks,
            hashes,
            logical_bytes,
            extents,
            raw_checks,
            pieces,
        })
    }

    /// The data of a file in order. Block sizes are only checked here.
    fn pieces(&self, file: u32) -> impl Iterator<Item = X1zResult<Piece>> {
        let node = &self.tree.nodes[file as usize];
        let extents = match node.count {
            0 => &[],
            count => &self.extents[node.first as usize..][..count as usize],
        };
        let block_size = 1u64 << self.container.header.block_log2;
        extents.iter().flat_map(move |extent| {
            (0..extent.length.div_ceil(block_size)).map(move |i| {
                let start = i * block_size;
                let size = block_size.min(extent.length - start) as u32;
                match extent.kind {
                    ExtentKind::Blocks => {
                        let block = self.blocks[(extent.b + i) as usize];
                        if block.size != size {
                            return Err(corrupt("a block has the wrong size for its place"));
                        }
                        Ok(Piece::Stored(block))
                    }
                    ExtentKind::Raw => Ok(Piece::Stored(Block {
                        offset: extent.b + start,
                        stored_size: size,
                        size,
                        check: self.raw_checks[(extent.c + i) as usize],
                        codec: Codec::Stored,
                    })),
                    ExtentKind::Zero => Ok(Piece::Zero(size)),
                }
            })
        })
    }

    /// Decodes every file, in [`Tree::files`] order, into the writer `open`
    /// returns for it, and passes the writer to `finish` once the contents
    /// match the stored hash.
    ///
    /// # Errors
    ///
    /// Stops at the first failure or cancellation. An error about the data
    /// names the file.
    pub(super) fn read_files<W: Write>(
        &self,
        bytes_done: &AtomicU64,
        cancel: &CancelToken,
        mut open: impl FnMut(u32) -> X1zResult<W>,
        mut finish: impl FnMut(u32, W) -> X1zResult<()>,
    ) -> X1zResult<()> {
        let mut finish = |file: u32, out: W, hash: blake3::Hash| {
            if *hash.as_bytes() != self.hashes[file as usize] {
                return Err(self.in_file(file, corrupt("its contents do not match their hash")));
            }
            finish(file, out)
        };
        let mut files = self.tree.files.iter().copied();
        // Empty files have no piece to wait for, so they finish right here.
        let mut next =
            |finish: &mut dyn FnMut(u32, W, blake3::Hash) -> X1zResult<()>| -> X1zResult<_> {
                for file in files.by_ref() {
                    if cancel.is_cancelled() {
                        return Err(Cancelled.into());
                    }
                    let out = open(file)?;
                    let size = self.tree.nodes[file as usize].size;
                    if size > 0 {
                        return Ok(Some((file, out, blake3::Hasher::new(), size)));
                    }
                    finish(file, out, blake3::hash(&[]))?;
                }
                Ok(None)
            };
        let mut current = next(&mut finish)?;

        let block_size = 1usize << self.container.header.block_log2;
        let admission = Budget {
            codec_per_worker: zstd_dctx_estimate(),
            // Up to twice the block size stored, and the plain block.
            per_job: 3 * block_size,
            writer_slot: 0,
            fixed: 0,
        }
        .admit(parallelism(), self.pieces)
        .unwrap_or(Admission::DEGRADED);
        let workers = (0..admission.workers)
            .map(|_| {
                Ok(PieceDecoder {
                    file: self.container.file.clone(),
                    zstd: zstd::bulk::Decompressor::new()?,
                })
            })
            .collect::<X1zResult<Vec<_>>>()?;
        let pool = Pool::spawn(workers);
        let mut pieces = self
            .tree
            .files
            .iter()
            .flat_map(|&file| self.pieces(file).map(move |piece| (file, piece)));
        let result = drive(
            &pool,
            self.pieces,
            admission.max_in_flight,
            |_| {
                if cancel.is_cancelled() {
                    return Err(Cancelled.into());
                }
                let (file, piece) = pieces.next().expect("open counted the pieces");
                piece.map_err(|err| self.in_file(file, err))
            },
            |_, data| {
                if cancel.is_cancelled() {
                    return Err(Cancelled.into());
                }
                let (file, mut out, mut hasher, left) =
                    current.take().expect("every piece belongs to a file");
                let data = data.map_err(|err| self.in_file(file, err))?;
                hasher.update(&data);
                out.write_all(&data)
                    .map_err(|err| self.in_file(file, err.into()))?;
                bytes_done.fetch_add(data.len() as u64, Ordering::Relaxed);
                let left = left - data.len() as u64;
                current = if left > 0 {
                    Some((file, out, hasher, left))
                } else {
                    finish(file, out, hasher.finalize())?;
                    next(&mut finish)?
                };
                Ok(())
            },
        );
        pool.shutdown();
        result
    }

    /// Adds the path of `file` to an error about its data.
    pub(super) fn in_file(&self, file: u32, err: X1zError) -> X1zError {
        let path = self.tree.path(file);
        match err {
            X1zError::Corrupt(reason) => X1zError::DamagedFile { path, reason },
            X1zError::Io(err) => std::io::Error::new(err.kind(), format!("{path:?}: {err}")).into(),
            other => other,
        }
    }
}

/// Checks the declared section sizes against each other and the memory limit
/// before any of them is read.
fn check_section_sizes(container: &Container) -> X1zResult<()> {
    let size = |ty: SectionType| {
        container
            .find(ty)
            .map(|section| section.size)
            .ok_or_else(|| corrupt(format!("section {} is missing", ty as u32)))
    };
    for ty in [
        SectionType::Strings,
        SectionType::Extents,
        SectionType::Blocks,
        SectionType::Meta,
        SectionType::RawCheck,
    ] {
        size(ty)?;
    }
    let total = container
        .header
        .sections
        .iter()
        .map(|section| section.size.max(section.stored_size))
        .fold(0u64, u64::saturating_add);
    if total > MAX_SECTIONS_TOTAL {
        return Err(X1zError::UnsupportedFeature(format!(
            "sections of {total} bytes"
        )));
    }
    let nodes = size(SectionType::Nodes)? / NODE_SIZE as u64;
    let buckets = size(SectionType::Index)?.saturating_sub(8) / 8;
    if size(SectionType::FileHash)? != nodes * 32
        || size(SectionType::Index)? != 8 + buckets * 8
        || !buckets.is_power_of_two()
        || buckets < 2 * nodes.saturating_sub(1)
    {
        return Err(corrupt("the metadata tables do not match in size"));
    }
    Ok(())
}

struct PieceDecoder {
    file: Arc<File>,
    zstd: zstd::bulk::Decompressor<'static>,
}

/// The inner result carries decode errors to the consumer, which knows the
/// file they belong to and sees them in file order.
impl Worker<Piece, X1zResult<Vec<u8>>, X1zError> for PieceDecoder {
    fn process(&mut self, piece: Piece) -> X1zResult<X1zResult<Vec<u8>>> {
        Ok(match piece {
            Piece::Stored(block) => self.decode(&block),
            Piece::Zero(size) => Ok(vec![0; size as usize]),
        })
    }
}

impl PieceDecoder {
    fn decode(&mut self, block: &Block) -> X1zResult<Vec<u8>> {
        let mut stored = vec![0u8; block.stored_size as usize];
        file_read_exact_at(&self.file, &mut stored, block.offset)?;
        let broken = |err: std::io::Error| corrupt(format!("a block does not decompress: {err}"));
        let data = match block.codec {
            Codec::Stored => stored,
            Codec::Zstd => self
                .zstd
                .decompress(&stored, block.size as usize)
                .map_err(broken)?,
            Codec::Lz4 => {
                lz4::block::decompress(&stored, Some(block.size as i32)).map_err(broken)?
            }
        };
        if data.len() != block.size as usize || check32(&data) != block.check {
            return Err(corrupt("a block does not match its checksum"));
        }
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::microsoft::x1z::test_fixtures::{
        Parts, file_of, patch_headers, renew_checksum, verify_bytes,
    };

    fn open(bytes: &[u8]) -> X1zResult<Package> {
        Package::open(file_of(bytes))
    }

    fn refusal(bytes: &[u8]) -> X1zError {
        open(bytes).err().expect("the container is refused")
    }

    /// Asserts that the sample is refused as damaged once `edit` changed it.
    fn assert_corrupt(what: &str, edit: impl Fn(&mut Parts)) {
        let mut parts = Parts::sample();
        edit(&mut parts);
        let err = refusal(&parts.build());
        assert!(matches!(err, X1zError::Corrupt(_)), "{what}: {err}");
    }

    #[test]
    fn every_codec_and_extent_type_reads_back() {
        let package = open(&Parts::sample().build()).unwrap();
        let mut read = Vec::new();
        package
            .read_files(
                &AtomicU64::new(0),
                &CancelToken::new(),
                |_| Ok(Vec::new()),
                |file, data| {
                    read.push((package.tree.path(file), data));
                    Ok(())
                },
            )
            .unwrap();
        let expected: Vec<_> = Parts::sample_files()
            .into_iter()
            .map(|(name, data)| (name.to_string(), data))
            .collect();
        assert!(read == expected);
        assert_eq!(package.container.header_note, None);
        assert_eq!(node_totals(&package.container).unwrap(), (4, 18_788));
    }

    #[test]
    fn a_damaged_header_copy_is_replaced_by_the_other() {
        let good = Parts::sample().build();
        let end = good.len() - 1;
        for at in [0, 200, end] {
            let mut damaged = good.clone();
            damaged[at] ^= 1;
            let container = Container::open(file_of(&damaged)).unwrap();
            assert!(container.header_note.is_some(), "{at}");
            verify_bytes(&damaged).unwrap();
        }

        let mut both = good.clone();
        both[200] ^= 1;
        both[end] ^= 1;
        assert!(matches!(refusal(&both), X1zError::BadHeader));
        both[0] ^= 1;
        assert!(matches!(refusal(&both), X1zError::BadMagic));
    }

    #[test]
    fn truncated_and_foreign_files_are_refused() {
        let good = Parts::sample().build();
        assert!(matches!(
            refusal(&good[..good.len() - 100]),
            X1zError::SizeMismatch { .. }
        ));
        assert!(matches!(refusal(&good[..5000]), X1zError::Corrupt(_)));
        assert!(matches!(refusal(&good[..100]), X1zError::Corrupt(_)));
        assert!(matches!(refusal(b""), X1zError::BadMagic));
        assert!(matches!(refusal(&[1; 20_000]), X1zError::BadMagic));
        // The start copy of a cut file still decodes, and nothing at the old
        // end repeats it.
        let mut longer = good.clone();
        let end = longer.len() - 1;
        longer[end] ^= 1;
        longer.extend([0; 100]);
        assert!(matches!(refusal(&longer), X1zError::SizeMismatch { .. }));
    }

    #[test]
    fn a_refused_start_copy_is_not_replaced_by_the_end_copy() {
        let mut container = Parts::sample().build();
        container[8] = 2;
        renew_checksum(&mut container[..HEADER_SIZE]);
        assert!(matches!(
            refusal(&container),
            X1zError::UnsupportedVersion { .. }
        ));
    }

    #[test]
    fn unsupported_kinds_and_features_are_refused_by_name() {
        let patched = |at: usize, value: u8| {
            let mut container = Parts::sample().build();
            patch_headers(&mut container, |header| header[at] = value);
            container
        };
        assert!(matches!(
            refusal(&patched(8, 2)),
            X1zError::UnsupportedVersion { .. }
        ));
        for (at, value) in [(28, 0b0100), (29, 1), (16, 9), (18, 2)] {
            assert!(
                matches!(
                    refusal(&patched(at, value)),
                    X1zError::UnsupportedFeature(_)
                ),
                "{at}"
            );
        }

        let mut update = patched(16, 2);
        patch_headers(&mut update, |header| header[28] = 0b1001);
        // A bundle has none of the sections of a plain package.
        let mut bundle = patched(16, 4);
        patch_headers(&mut bundle, |header| header[580] = 0);
        for (container, kind) in [(update, PackageKind::Update), (bundle, PackageKind::Bundle)] {
            let opened = Container::open(file_of(&container)).unwrap();
            assert_eq!(opened.header.kind, kind);
            let refused = |err: X1zError| match kind {
                PackageKind::Update => matches!(err, X1zError::Update),
                _ => matches!(err, X1zError::Bundle),
            };
            assert!(refused(node_totals(&opened).unwrap_err()));
            assert!(refused(refusal(&container)));
        }

        let mut container = Parts::sample().build();
        let blocks = open(&container)
            .unwrap()
            .container
            .find(SectionType::Blocks)
            .unwrap()
            .clone();
        container[blocks.offset as usize + 20] = 16;
        let start = blocks.offset as usize;
        let hash = hash128(&container[start..start + blocks.size as usize]);
        patch_headers(&mut container, |header| {
            header[584 + 4 * 48 + 32..][..16].copy_from_slice(&hash)
        });
        assert!(matches!(
            refusal(&container),
            X1zError::UnsupportedFeature(_)
        ));
    }

    #[test]
    fn sections_are_bounded_before_they_are_read() {
        // Row 0 is NODES: its offset is at 592, its sizes at 600 and 608.
        for (what, at, value) in [
            ("offset past the end", 592, 1 << 40),
            ("offset in the header", 592, 0),
            ("offset overflow", 592, u64::MAX),
            ("wrong size", 608, 48),
        ] {
            let mut container = Parts::sample().build();
            patch_headers(&mut container, |header| {
                header[at..at + 8].copy_from_slice(&u64::to_le_bytes(value))
            });
            let err = refusal(&container);
            assert!(matches!(err, X1zError::Corrupt(_)), "{what}: {err}");
            let container = Container::open(file_of(&container)).unwrap();
            assert!(container.section(SectionType::Nodes).is_err(), "{what}");
        }

        // The format allows larger sections, so these files are not damaged.
        for (what, at) in [
            ("stored size over the cap", 600),
            ("size over the cap", 608),
        ] {
            let mut container = Parts::sample().build();
            patch_headers(&mut container, |header| {
                header[at..at + 8].copy_from_slice(&u64::to_le_bytes(MAX_SECTIONS_TOTAL + 1))
            });
            let err = refusal(&container);
            assert!(
                matches!(err, X1zError::UnsupportedFeature(_)),
                "{what}: {err}"
            );
        }

        // Sections that only `verify` reads count too.
        let mut container = Container::open(file_of(&Parts::sample().build())).unwrap();
        check_section_sizes(&container).unwrap();
        for (size, stored_size) in [(MAX_SECTIONS_TOTAL, 1), (1, MAX_SECTIONS_TOTAL)] {
            container.header.sections.push(Section {
                ty: 0x7FFF,
                size,
                stored_size,
                ..container.header.sections[0].clone()
            });
            assert!(matches!(
                check_section_sizes(&container),
                Err(X1zError::UnsupportedFeature(_))
            ));
            container.header.sections.pop();
        }

        let mut container = Parts::sample().build();
        patch_headers(&mut container, |header| header[584] = 99);
        assert!(matches!(refusal(&container), X1zError::Corrupt(_)));

        let mut container = Parts::sample().build();
        patch_headers(&mut container, |header| header[588] = 2);
        assert!(matches!(
            refusal(&container),
            X1zError::UnsupportedFeature(_)
        ));
    }

    #[test]
    fn a_compressed_section_stops_at_its_declared_size() {
        // Enough names to pass the 4 KiB limit for stored sections.
        let mut parts = Parts::sample();
        parts.strings.extend([b'x'; 100_000]);
        let container = parts.build();
        let strings = |container: &[u8]| {
            Container::open(file_of(container))
                .unwrap()
                .section(SectionType::Strings)
        };
        assert_eq!(strings(&container).unwrap().unwrap(), parts.strings);
        let mut short = container.clone();
        patch_headers(&mut short, |header| {
            header[584 + 48 + 24..][..8].copy_from_slice(&50_000u64.to_le_bytes())
        });
        assert!(matches!(strings(&short), Err(X1zError::Corrupt(_))));
    }

    #[test]
    fn table_sizes_must_match() {
        assert_corrupt("hash missing", |parts| {
            parts.hashes.pop();
        });
        assert_corrupt("no nodes but the root in the index", |parts| {
            parts.nodes.push(parts.nodes[5].clone());
        });
    }

    #[test]
    fn a_tree_that_is_no_tree_is_refused() {
        assert_corrupt("root is a file", |p| p.nodes[0].kind = NodeKind::File);
        assert_corrupt("children past the end", |p| p.nodes[0].count = 6);
        assert_corrupt("children overflow", |p| p.nodes[0].first = u64::MAX);
        assert_corrupt("unreachable node", |p| p.nodes[4].count = 0);
        assert_corrupt("wrong parent", |p| p.nodes[5].parent = 0);
        assert_corrupt("folder is its own child", |p| {
            p.nodes[4].first = 4;
            p.nodes[4].parent = 4;
        });
        assert_corrupt("root is a child", |p| p.nodes[4].first = 0);
        assert_corrupt("node reached twice", |p| p.nodes[4].first = 3);
    }

    #[test]
    fn names_that_break_the_rules_are_refused() {
        for name in ["", ".", "..", "a/b", "a\\b", "a\0"] {
            assert_corrupt(name, |parts| parts.rename(1, name));
        }
        assert_corrupt("equal when folded", |parts| parts.rename(2, "A.BIN"));
        assert_corrupt("not sorted", |parts| parts.rename(1, "c.aaa"));
        assert_corrupt("outside the pool", |parts| parts.nodes[1].name_off = 9999);
        assert_corrupt("not UTF-8", |parts| {
            let at = parts.nodes[1].name_off as usize;
            parts.strings[at] = 0xFF;
        });
    }

    #[test]
    fn a_path_longer_than_the_limit_is_refused() {
        let nested = |depth: u32| {
            // Every folder shares one pool entry, so only the paths grow.
            let node = |index: u32| Node {
                parent: index.saturating_sub(1),
                name_off: 0,
                name_len: 255,
                kind: NodeKind::Dir,
                attrs: 0,
                mtime: 0,
                size: 0,
                first: u64::from(index) + 1,
                count: u32::from(index < depth),
            };
            Tree::new((0..=depth).map(node).collect(), vec![b'n'; 255])
        };
        assert_eq!(nested(128).unwrap().folders.len(), 128);
        assert!(matches!(nested(129), Err(X1zError::UnsupportedFeature(_))));
    }

    #[test]
    fn files_sort_by_their_whole_path() {
        let mut parts = Parts::sample();
        parts.rename(3, "c");
        parts.nodes.swap(3, 4);
        parts.hashes.swap(3, 4);
        parts.nodes[5].parent = 3;
        parts.rename(3, "c");
        parts.rename(4, "c.txt");
        let package = open(&parts.build()).unwrap();
        let paths: Vec<_> = package
            .tree
            .files
            .iter()
            .map(|&file| package.tree.path(file))
            .collect();
        assert_eq!(paths, ["a.bin", "b.bin", "c.txt", "c/e.txt"]);
    }

    #[test]
    fn extents_and_blocks_stay_in_bounds() {
        assert_corrupt("zero-length extent", |p| p.extents[2].length = 0);
        assert_corrupt("extents past the end", |p| p.nodes[3].count = 9);
        assert_corrupt("extents do not cover the file", |p| p.nodes[3].count = 1);
        assert_corrupt("empty file with a size", |p| p.nodes[5].size = 1);
        assert_corrupt("blocks past the end", |p| p.extents[3].b = 3);
        assert_corrupt("block index overflow", |p| p.extents[3].b = u64::MAX);
        assert_corrupt("too few blocks for the length", |p| p.extents[0].a = 1);
        assert_corrupt("raw data past the end", |p| p.extents[1].b = 1 << 40);
        assert_corrupt("raw data in the header", |p| p.extents[1].b = 0);
        assert_corrupt("raw checks past the end", |p| p.extents[1].c = 1);
        assert_corrupt("lengths overflow", |p| {
            p.extents[2].length = u64::MAX;
        });
        assert_corrupt("block past the end", |p| p.blocks[0].offset = 1 << 40);
        assert_corrupt("empty block", |p| p.blocks[0].size = 0);
        assert_corrupt("block over the block size", |p| p.blocks[0].size = 4097);
        assert_corrupt("stored block with two sizes", |p| p.blocks[1].size = 999);
        assert_corrupt("huge stored size", |p| p.blocks[0].stored_size = 1 << 30);
    }

    #[test]
    fn a_block_of_the_wrong_size_is_refused_when_it_is_read() {
        let mut parts = Parts::sample();
        // A short block before the last one of its extent.
        parts.blocks[0].size = 100;
        let err = verify_bytes(&parts.build()).unwrap_err();
        assert!(
            matches!(&err, X1zError::DamagedFile { path, .. } if path == "a.bin"),
            "{err}"
        );
    }

    /// Appends the tail an in-place META edit writes and returns the new
    /// header.
    fn append_edit(container: &mut Vec<u8>, meta: &[u8]) -> [u8; HEADER_SIZE] {
        let first: [u8; HEADER_SIZE] = array(&container[..HEADER_SIZE]);
        let mut header = Header::decode(&first).unwrap();
        container.resize(container.len().next_multiple_of(8), 0);
        let section = header
            .sections
            .iter_mut()
            .find(|section| section.ty == SectionType::Meta as u32)
            .unwrap();
        section.offset = container.len() as u64;
        section.size = meta.len() as u64;
        section.stored_size = section.size;
        section.hash = hash128(meta);
        container.extend_from_slice(meta);
        header.file_size = (container.len() + HEADER_SIZE) as u64;
        let raw = header.encode();
        container.extend_from_slice(&raw);
        raw
    }

    #[test]
    fn an_interrupted_edit_reads_as_a_whole_file() {
        let old = Parts::sample().build();
        let meta_of = |container: &[u8]| {
            verify_bytes(container).unwrap();
            let container = Container::open(file_of(container)).unwrap();
            let meta = container.section(SectionType::Meta).unwrap().unwrap();
            (meta, container.header_note.is_some())
        };
        let old_meta = meta_of(&old).0;
        let new_meta = [1, 0, 0, 0, 4, 0, 0, 0, b'e', b'd', b'i', b't'];

        let mut complete = old.clone();
        let new_header = append_edit(&mut complete, &new_meta);
        // Only the end was written: the end copy counts.
        assert_eq!(meta_of(&complete), (new_meta.to_vec(), true));

        // The end is not complete: the file reads as it was before.
        for cut in [1, HEADER_SIZE, HEADER_SIZE + 5] {
            let partial = &complete[..complete.len() - cut];
            assert_eq!(meta_of(partial), (old_meta.clone(), true), "{cut}");
        }

        complete[..HEADER_SIZE].copy_from_slice(&new_header);
        assert_eq!(meta_of(&complete), (new_meta.to_vec(), false));
    }
}
