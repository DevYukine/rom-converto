//! Packs a dump folder into a `.x1z` container.
//!
//! The folder is listed first, then every file is read once. Files are cut
//! into 128 KiB blocks: runs of zeros become sparse extents, a block seen
//! before is referenced again, and the rest is compressed on a worker pool
//! and written in reading order, so the same dump always packs to the same
//! bytes.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::{DirEntry, File, Metadata};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::casefold::{build_index, fold, path_hash};
use super::dump::Dump;
use super::error::{X1zError, X1zResult, at};
use super::format::{
    ATTR_ARCHIVE, ATTR_DIRECTORY, ATTR_READONLY, BLOCK_LOG2, Block, CASEFOLD_ID, COMPAT_FILEHASH,
    Codec, DISPLAY_NAME_LEN, EXECUTABLE_LEN, Extent, ExtentKind, HEADER_SIZE, Header,
    META_ALLOWED_PRODUCT, META_IDENTITY_NAME, META_PACK_OPTIONS, META_PUBLISHER_HASH,
    META_SOURCE_NAME, META_TOOL, NODE_SIZE, Node, NodeKind, PFN_LEN, PackageKind, Section,
    SectionType, VERSION_MAJOR, VERSION_MINOR, check32, hash128, is_valid_name, push_meta,
    to_filetime,
};
use super::reader::{MAX_SECTIONS_TOTAL, Tree, section_limit};
use crate::nintendo::nxar::format::is_zero;
use crate::runner::{FileIdentity, real_layout};
use crate::util::fs::is_os_junk_file;
use crate::util::pread::file_write_all_at;
use crate::util::worker_pool::{
    Admission, Budget, Pool, PoolChannelClosed, PoolOutcome, Worker, parallelism,
    zstd_cctx_estimate,
};
use crate::util::{CancelToken, Cancelled};

const BLOCK_LEN: usize = 1 << BLOCK_LOG2;
/// Sections up to this size are stored uncompressed.
const SMALL_SECTION: usize = 4096;
/// Sections are compressed in one piece on one thread, so they use a level
/// that stays fast on large tables.
const SECTION_LEVEL: i32 = 9;

/// Refuses an `output` that is the `input` folder or lies inside it, however
/// either path is spelled.
///
/// # Errors
///
/// Fails when the output is inside the folder or the folder cannot be read.
pub(crate) fn ensure_output_outside(input: &Path, output: &Path) -> X1zResult<()> {
    let folder = FileIdentity::probe(input).map_err(|err| at(input, err))?;
    // Publishing replaces a link at the output path instead of following it,
    // so only the parent is resolved.
    let target = match (output.parent(), output.file_name()) {
        (Some(parent), Some(name)) => real_layout(&Path::new(".").join(parent)).join(name),
        _ => real_layout(output),
    };
    let inside = target
        .ancestors()
        .any(|path| FileIdentity::probe(path).is_ok_and(|identity| identity == folder));
    if inside {
        return Err(X1zError::OutputInsideInput(output.to_path_buf()));
    }
    Ok(())
}

/// The listed contents of a dump folder.
pub(super) struct Listing {
    tree: Tree,
    /// The path on disk of every node.
    sources: Vec<PathBuf>,
    /// The size of all files together.
    pub(super) total_bytes: u64,
}

/// An entry found on disk. Folders whose names fold equal are one entry with
/// several `paths`.
struct Found {
    name: String,
    node: Node,
    paths: Vec<PathBuf>,
}

/// Lists everything under `input` except OS junk files.
///
/// # Errors
///
/// Fails on anything the container cannot hold (links, special files, names
/// that are not allowed or not Unicode, files that differ only in case),
/// because a caller may delete the folder once it is packed.
pub(super) fn list(input: &Path, cancel: &CancelToken) -> X1zResult<Listing> {
    let root = std::fs::metadata(input).map_err(|err| at(input, err))?;
    let mut nodes = vec![new_node(&root)];
    let mut strings = Vec::new();
    let mut sources = vec![input.to_path_buf()];
    let mut total_bytes = 0;
    let mut pending = VecDeque::from([(0usize, vec![input.to_path_buf()])]);
    while let Some((parent, folders)) = pending.pop_front() {
        let mut children: BTreeMap<Vec<u16>, Found> = BTreeMap::new();
        for folder in &folders {
            let mut entries = std::fs::read_dir(folder)
                .and_then(|entries| entries.collect::<Result<Vec<_>, _>>())
                .map_err(|err| at(folder, err))?;
            entries.sort_by_key(DirEntry::file_name);
            for entry in entries {
                if cancel.is_cancelled() {
                    return Err(Cancelled.into());
                }
                let Some(mut found) = read_entry(&entry)? else {
                    continue;
                };
                match children.entry(fold(&found.name)) {
                    Entry::Vacant(slot) => {
                        slot.insert(found);
                    }
                    Entry::Occupied(mut slot) => {
                        let kept = slot.get_mut();
                        if kept.node.kind == NodeKind::File || found.node.kind == NodeKind::File {
                            return Err(X1zError::NameCollision {
                                first: kept.paths.swap_remove(0),
                                second: found.paths.swap_remove(0),
                            });
                        }
                        kept.paths.append(&mut found.paths);
                        if found.name < kept.name {
                            kept.name = found.name;
                            kept.node = found.node;
                        }
                    }
                }
            }
        }
        nodes[parent].first = nodes.len() as u64;
        nodes[parent].count = children.len() as u32;
        for (_, found) in children {
            let index = nodes.len();
            nodes.push(Node {
                parent: parent as u32,
                name_off: strings.len() as u32,
                name_len: found.name.len() as u16,
                ..found.node
            });
            strings.extend_from_slice(found.name.as_bytes());
            total_bytes += found.node.size;
            sources.push(found.paths[0].clone());
            if found.node.kind == NodeKind::Dir {
                pending.push_back((index, found.paths));
            }
        }
    }
    // The names are valid and sorted by now, so only the size limits are left
    // to fail.
    let tree = Tree::new(nodes, strings).map_err(|_| X1zError::DumpTooLarge)?;
    if least_sections_total(&tree) > MAX_SECTIONS_TOTAL {
        return Err(X1zError::DumpTooLarge);
    }
    Ok(Listing {
        tree,
        sources,
        total_bytes,
    })
}

/// The size of the sections that depend only on the entries, not on the data in
/// them. [`write_sections`] checks the real total, but only once every file is
/// packed.
fn least_sections_total(tree: &Tree) -> u64 {
    // A node, a hash, and two index buckets.
    const PER_NODE: usize = NODE_SIZE + 32 + 2 * 8;
    (tree.nodes.len() * PER_NODE + tree.strings.len()) as u64
}

/// Describes one folder entry, or returns `None` for an OS junk file.
fn read_entry(entry: &DirEntry) -> X1zResult<Option<Found>> {
    let path = entry.path();
    let refuse = |reason| X1zError::UnsupportedEntry {
        path: entry.path(),
        reason,
    };
    let kind = entry.file_type().map_err(|err| at(&path, err))?;
    let name = entry
        .file_name()
        .into_string()
        .map_err(|_| refuse("its name is not valid Unicode"))?;
    if kind.is_file() && is_os_junk_file(&name) {
        return Ok(None);
    }
    if kind.is_symlink() {
        return Err(refuse("it is a symbolic link"));
    }
    if !kind.is_file() && !kind.is_dir() {
        return Err(refuse("it is neither a file nor a folder"));
    }
    if !is_valid_name(&name) {
        return Err(refuse("its name is not allowed in an .x1z file"));
    }
    // On Windows a folder entry can hold an outdated size and time.
    let meta = std::fs::symlink_metadata(&path).map_err(|err| at(&path, err))?;
    Ok(Some(Found {
        name,
        node: new_node(&meta),
        paths: vec![path],
    }))
}

fn new_node(meta: &Metadata) -> Node {
    let (kind, attr, size) = if meta.is_dir() {
        (NodeKind::Dir, ATTR_DIRECTORY, 0)
    } else {
        (NodeKind::File, ATTR_ARCHIVE, meta.len())
    };
    let readonly = if meta.permissions().readonly() {
        ATTR_READONLY
    } else {
        0
    };
    Node {
        parent: 0,
        name_off: 0,
        name_len: 0,
        kind,
        attrs: attr | readonly,
        mtime: modified(meta),
        size,
        first: 0,
        count: 0,
    }
}

fn modified(meta: &Metadata) -> u64 {
    meta.modified().map_or(0, to_filetime)
}

/// Returns the path of the first entry of `input` that `packed` does not hold
/// with the same size and time.
pub(super) fn first_unpacked(
    input: &Path,
    packed: &Tree,
    cancel: &CancelToken,
) -> X1zResult<Option<String>> {
    let entries = |tree: &Tree| -> Vec<(String, NodeKind, u64, u64)> {
        (1..tree.nodes.len() as u32)
            .map(|index| {
                let node = &tree.nodes[index as usize];
                // The time of a folder also changes with an OS junk file.
                let mtime = match node.kind {
                    NodeKind::File => node.mtime,
                    NodeKind::Dir => 0,
                };
                (tree.path(index), node.kind, node.size, mtime)
            })
            .collect()
    };
    let packed: HashSet<_> = entries(packed).into_iter().collect();
    let listing = list(input, cancel)?;
    Ok(entries(&listing.tree)
        .into_iter()
        .find(|entry| !packed.contains(entry))
        .map(|(path, ..)| path))
}

/// Packs a listed dump into the open, empty output file. Returns true when
/// the executable path was left out of the header because it does not fit.
pub(super) fn pack_blocking(
    dump: &Dump,
    listing: Listing,
    source_name: &str,
    out: File,
    level: i32,
    bytes_done: &AtomicU64,
    cancel: &CancelToken,
) -> X1zResult<bool> {
    let Listing {
        mut tree, sources, ..
    } = listing;
    let mut hashes = vec![[0u8; 32]; tree.nodes.len()];
    let mut extents: Vec<Extent> = Vec::new();
    let mut writer = BlockWriter::new(out, level)?;
    for &index in &tree.files {
        let node = &tree.nodes[index as usize];
        let path = &sources[index as usize];
        let first = extents.len() as u64;
        hashes[index as usize] =
            pack_file(path, node, &mut extents, &mut writer, bytes_done, cancel)?;
        let node = &mut tree.nodes[index as usize];
        node.first = first;
        node.count = (extents.len() as u64 - first) as u32;
    }
    let (mut out, pos, blocks) = writer.finish()?;

    let path_hashes: Vec<u64> = (1..tree.nodes.len() as u32)
        .map(|index| path_hash(&fold(&tree.path(index))))
        .collect();
    let mut sections = vec![
        (SectionType::Nodes, encode_all(&tree.nodes, Node::encode)),
        (SectionType::Index, build_index(&path_hashes)),
        (SectionType::Extents, encode_all(&extents, Extent::encode)),
        (SectionType::Blocks, encode_all(&blocks, Block::encode)),
        (SectionType::Meta, meta(dump, source_name, level)),
        (SectionType::FileHash, hashes.concat()),
        (SectionType::RawCheck, Vec::new()),
        (SectionType::Manifest, dump.manifest_bytes.clone()),
    ];
    if let Some(icon) = &dump.icon {
        sections.push((SectionType::Icon, icon.clone()));
    }
    let content_id = tree.content_id(&hashes);
    sections.push((SectionType::Strings, tree.strings));

    let executable_fits = dump.executable.len() <= EXECUTABLE_LEN;
    let header = Header {
        version_major: VERSION_MAJOR,
        version_minor: VERSION_MINOR,
        kind: dump.kind,
        platform: dump.platform,
        casefold_id: CASEFOLD_ID,
        feat_compat: COMPAT_FILEHASH,
        feat_incompat: 0,
        file_size: 0,
        content_id,
        scid: dump.manifest.scid.unwrap_or_default(),
        pkg_version: dump.manifest.version,
        pfn: cut(&dump.package_full_name, PFN_LEN).to_string(),
        display_name: cut(&dump.display_name, DISPLAY_NAME_LEN).to_string(),
        executable: if executable_fits {
            dump.executable.clone()
        } else {
            String::new()
        },
        block_log2: BLOCK_LOG2,
        sections: Vec::new(),
    };
    let header = write_sections(&mut out, pos, header, sections)?;
    let out = out.into_inner().map_err(|err| err.into_error())?;
    file_write_all_at(&out, &header, 0)?;
    Ok(!executable_fits)
}

/// Reads one file, adds its extents, and returns the hash of its contents.
fn pack_file(
    path: &Path,
    node: &Node,
    extents: &mut Vec<Extent>,
    writer: &mut BlockWriter,
    bytes_done: &AtomicU64,
    cancel: &CancelToken,
) -> X1zResult<[u8; 32]> {
    let mut file = File::open(path).map_err(|err| at(path, err))?;
    let first = extents.len();
    let mut hasher = blake3::Hasher::new();
    let mut left = node.size;
    while left > 0 {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        let len = left.min(BLOCK_LEN as u64);
        let mut data = vec![0u8; len as usize];
        file.read_exact(&mut data).map_err(|err| match err.kind() {
            std::io::ErrorKind::UnexpectedEof => X1zError::InputChanged(path.to_path_buf()),
            _ => at(path, err),
        })?;
        hasher.update(&data);
        let last = extents[first..].last_mut();
        if is_zero(&data) {
            match last {
                Some(last) if last.kind == ExtentKind::Zero => last.length += len,
                _ => extents.push(Extent {
                    kind: ExtentKind::Zero,
                    a: 0,
                    length: len,
                    b: 0,
                    c: 0,
                }),
            }
        } else {
            let block = writer.add(data)?;
            match last {
                // Only the last block of a file can be short, so every block
                // already in the extent is a full one.
                Some(last)
                    if last.kind == ExtentKind::Blocks && last.b + u64::from(last.a) == block =>
                {
                    last.a += 1;
                    last.length += len;
                }
                _ => extents.push(Extent {
                    kind: ExtentKind::Blocks,
                    a: 1,
                    length: len,
                    b: block,
                    c: 0,
                }),
            }
        }
        left -= len;
        bytes_done.fetch_add(len, Ordering::Relaxed);
    }
    let grown = file.read(&mut [0]).map_err(|err| at(path, err))? != 0;
    let meta = file.metadata().map_err(|err| at(path, err))?;
    if grown || modified(&meta) != node.mtime {
        return Err(X1zError::InputChanged(path.to_path_buf()));
    }
    Ok(*hasher.finalize().as_bytes())
}

/// Appends the metadata sections and the end copy of the header at `pos`, and
/// returns the header for offset 0.
///
/// # Errors
///
/// Fails when the sections are larger than [`super::reader`] accepts.
pub(super) fn write_sections(
    out: &mut impl Write,
    mut pos: u64,
    mut header: Header,
    sections: Vec<(SectionType, Vec<u8>)>,
) -> X1zResult<[u8; HEADER_SIZE]> {
    let total: usize = sections.iter().map(|(_, data)| data.len()).sum();
    if total as u64 > MAX_SECTIONS_TOTAL {
        return Err(X1zError::DumpTooLarge);
    }
    for (ty, data) in sections {
        if data.len() as u64 > section_limit(ty as u32) {
            return Err(X1zError::DumpTooLarge);
        }
        let size = data.len() as u64;
        let hash = hash128(&data);
        let mut stored = data;
        let mut codec = Codec::Stored;
        if stored.len() > SMALL_SECTION {
            let packed = zstd::bulk::compress(&stored, SECTION_LEVEL)?;
            if packed.len() < stored.len() {
                stored = packed;
                codec = Codec::Zstd;
            }
        }
        let offset = pos.next_multiple_of(8);
        out.write_all(&[0; 8][..(offset - pos) as usize])?;
        out.write_all(&stored)?;
        pos = offset + stored.len() as u64;
        header.sections.push(Section {
            ty: ty as u32,
            codec: codec as u8,
            offset,
            stored_size: stored.len() as u64,
            size,
            hash,
        });
    }
    header.file_size = pos + HEADER_SIZE as u64;
    let raw = header.encode();
    out.write_all(&raw)?;
    Ok(raw)
}

fn encode_all<T>(items: &[T], encode: impl Fn(&T, &mut Vec<u8>)) -> Vec<u8> {
    let mut out = Vec::new();
    for item in items {
        encode(item, &mut out);
    }
    out
}

fn meta(dump: &Dump, source_name: &str, level: i32) -> Vec<u8> {
    let tool = concat!("rom-converto ", env!("CARGO_PKG_VERSION"));
    let options = format!("zstd{level} block=128K");
    let mut out = Vec::new();
    push_meta(&mut out, META_TOOL, tool.as_bytes());
    push_meta(&mut out, META_SOURCE_NAME, source_name.as_bytes());
    push_meta(
        &mut out,
        META_IDENTITY_NAME,
        dump.manifest.identity_name.as_bytes(),
    );
    push_meta(&mut out, META_PUBLISHER_HASH, dump.publisher_id.as_bytes());
    push_meta(&mut out, META_PACK_OPTIONS, options.as_bytes());
    if dump.kind == PackageKind::Dlc {
        for product in &dump.manifest.allowed_products {
            push_meta(&mut out, META_ALLOWED_PRODUCT, product);
        }
    }
    out
}

/// The longest start of `text` that fits in `max` bytes.
fn cut(text: &str, max: usize) -> &str {
    &text[..text.floor_char_boundary(max)]
}

struct PackedBlock {
    stored: Vec<u8>,
    size: u32,
    check: u32,
    codec: Codec,
}

struct BlockCompressor {
    zstd: zstd::bulk::Compressor<'static>,
    scratch: Vec<u8>,
}

impl Worker<Vec<u8>, PackedBlock, X1zError> for BlockCompressor {
    fn process(&mut self, data: Vec<u8>) -> X1zResult<PackedBlock> {
        let size = data.len() as u32;
        let check = check32(&data);
        let len = self
            .zstd
            .compress_to_buffer(&data, self.scratch.as_mut_slice())?;
        let (stored, codec) = if len < data.len() {
            (self.scratch[..len].to_vec(), Codec::Zstd)
        } else {
            (data, Codec::Stored)
        };
        Ok(PackedBlock {
            stored,
            size,
            check,
            codec,
        })
    }
}

/// Stores each distinct block once, compressed on a pool and written in the
/// order the blocks were added.
struct BlockWriter {
    out: BufWriter<File>,
    pos: u64,
    pool: Pool<Vec<u8>, PackedBlock, X1zError>,
    max_in_flight: usize,
    in_flight: usize,
    /// Compressed blocks waiting for an earlier one.
    waiting: HashMap<u64, PackedBlock>,
    /// The blocks written so far.
    blocks: Vec<Block>,
    /// Every added block by the hash of its contents.
    known: HashMap<[u8; 32], u64>,
}

impl BlockWriter {
    fn new(out: File, level: i32) -> X1zResult<Self> {
        let bound = zstd::zstd_safe::compress_bound(BLOCK_LEN);
        let admission = Budget {
            codec_per_worker: zstd_cctx_estimate(level, BLOCK_LEN) + bound,
            per_job: 2 * BLOCK_LEN,
            writer_slot: 0,
            fixed: BLOCK_LEN,
        }
        .admit(parallelism(), u64::MAX)
        .unwrap_or(Admission::DEGRADED);
        let workers = (0..admission.workers)
            .map(|_| {
                Ok(BlockCompressor {
                    zstd: zstd::bulk::Compressor::new(level)?,
                    scratch: vec![0; bound],
                })
            })
            .collect::<X1zResult<Vec<_>>>()?;
        let mut out = BufWriter::with_capacity(1 << 20, out);
        // The header goes here last, once its fields are known.
        out.write_all(&[0; HEADER_SIZE])?;
        Ok(Self {
            out,
            pos: HEADER_SIZE as u64,
            pool: Pool::spawn(workers),
            max_in_flight: admission.max_in_flight,
            in_flight: 0,
            waiting: HashMap::new(),
            blocks: Vec::new(),
            known: HashMap::new(),
        })
    }

    /// Returns the index of the block with this content, adding it when it
    /// is new.
    fn add(&mut self, data: Vec<u8>) -> X1zResult<u64> {
        let next = self.known.len() as u64;
        match self.known.entry(*blake3::hash(&data).as_bytes()) {
            std::collections::hash_map::Entry::Occupied(known) => return Ok(*known.get()),
            std::collections::hash_map::Entry::Vacant(slot) => slot.insert(next),
        };
        self.pool.submit(next, data)?;
        self.in_flight += 1;
        while self.in_flight + self.waiting.len() >= self.max_in_flight {
            self.write_next()?;
        }
        Ok(next)
    }

    /// Takes one result from the pool and writes every block whose turn has
    /// come.
    fn write_next(&mut self) -> X1zResult<()> {
        let (index, outcome) = self.pool.recv();
        self.in_flight -= 1;
        let packed = match outcome {
            PoolOutcome::Done(packed) => packed?,
            PoolOutcome::Panicked => return Err(PoolChannelClosed.into()),
        };
        self.waiting.insert(index, packed);
        while let Some(packed) = self.waiting.remove(&(self.blocks.len() as u64)) {
            self.out.write_all(&packed.stored)?;
            self.blocks.push(Block {
                offset: self.pos,
                stored_size: packed.stored.len() as u32,
                size: packed.size,
                check: packed.check,
                codec: packed.codec,
            });
            self.pos += packed.stored.len() as u64;
        }
        Ok(())
    }

    fn finish(mut self) -> X1zResult<(BufWriter<File>, u64, Vec<Block>)> {
        while self.in_flight > 0 {
            self.write_next()?;
        }
        self.pool.shutdown();
        Ok((self.out, self.pos, self.blocks))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::microsoft::x1z::dump::MAX_ICON_BYTES;
    use crate::microsoft::x1z::reader::Package;
    use crate::microsoft::x1z::test_fixtures::{
        BASE_MANIFEST, base_dump, extract_bytes, file_of, noise, packed, text, tree_of,
        verify_bytes, write_files,
    };
    use std::io::Seek;

    /// Packs `files` next to a manifest and opens the result.
    fn package_of(files: &[(&str, Vec<u8>)]) -> Package {
        let dir = tempfile::tempdir().unwrap();
        write_files(dir.path(), &[("AppxManifest.xml", BASE_MANIFEST.into())]);
        write_files(dir.path(), files);
        let bytes = packed(dir.path()).unwrap();
        verify_bytes(&bytes).unwrap();
        Package::open(file_of(&bytes)).unwrap()
    }

    /// Kind, length, and first block of every extent of the file at `path`.
    fn extents_of(package: &Package, path: &str) -> Vec<(ExtentKind, u64, u64)> {
        let tree = &package.tree;
        let file = *tree
            .files
            .iter()
            .find(|&&file| tree.path(file) == path)
            .unwrap();
        let node = &tree.nodes[file as usize];
        package.extents[node.first as usize..][..node.count as usize]
            .iter()
            .map(|extent| (extent.kind, extent.length, extent.b))
            .collect()
    }

    #[test]
    fn zeros_are_sparse_and_repeated_blocks_are_stored_once() {
        const LEN: u64 = BLOCK_LEN as u64;
        let (a, b) = (noise(BLOCK_LEN, 1), noise(BLOCK_LEN, 2));
        let tail = text(7);
        let mut sparse = vec![0; BLOCK_LEN];
        sparse.extend(&a);
        sparse.extend(vec![0; 2 * BLOCK_LEN + 3]);
        let package = package_of(&[
            ("1.bin", [&a[..], &b, &tail].concat()),
            ("2.bin", [&a[..], &b, &tail].concat()),
            ("3.bin", [&b[..], &a].concat()),
            ("4.bin", sparse),
            ("5.bin", Vec::new()),
            ("6.bin", vec![0; 9]),
        ]);

        use ExtentKind::{Blocks, Zero};
        assert_eq!(extents_of(&package, "1.bin"), [(Blocks, 2 * LEN + 7, 0)]);
        assert_eq!(extents_of(&package, "2.bin"), [(Blocks, 2 * LEN + 7, 0)]);
        assert_eq!(
            extents_of(&package, "3.bin"),
            [(Blocks, LEN, 1), (Blocks, LEN, 0)]
        );
        assert_eq!(
            extents_of(&package, "4.bin"),
            [(Zero, LEN, 0), (Blocks, LEN, 0), (Zero, 2 * LEN + 3, 0)]
        );
        assert_eq!(extents_of(&package, "5.bin"), []);
        assert_eq!(extents_of(&package, "6.bin"), [(Zero, 9, 0)]);
        // The two noise blocks, the tail, and the manifest.
        assert_eq!(package.blocks.len(), 4);
        assert_eq!(package.blocks[0].codec, Codec::Stored);
        assert_eq!(package.blocks[3].codec, Codec::Zstd);
    }

    #[test]
    fn the_same_dump_packs_to_the_same_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let dump = base_dump(dir.path());
        assert!(packed(&dump).unwrap() == packed(&dump).unwrap());
    }

    #[test]
    fn os_junk_files_are_left_out_but_junk_folders_are_kept() {
        let package = package_of(&[
            (".DS_Store", text(10)),
            ("sub/Thumbs.db", text(10)),
            ("@eaDir/kept.bin", text(10)),
        ]);
        let paths: Vec<_> = (1..package.tree.nodes.len() as u32)
            .map(|node| package.tree.path(node))
            .collect();
        assert_eq!(
            paths,
            ["@eaDir", "AppxManifest.xml", "sub", "@eaDir/kept.bin"]
        );
    }

    #[test]
    fn names_that_differ_in_case_collide_or_merge() {
        let dir = tempfile::tempdir().unwrap();
        write_files(
            dir.path(),
            &[
                ("AppxManifest.xml", BASE_MANIFEST.into()),
                ("Data/One.bin", text(10)),
            ],
        );
        if dir.path().join("DATA").exists() {
            return;
        }
        write_files(dir.path(), &[("DATA/two.bin", text(20))]);
        let out = tempfile::tempdir().unwrap();
        extract_bytes(&packed(dir.path()).unwrap(), out.path()).unwrap();
        let names: Vec<_> = tree_of(out.path()).into_keys().collect();
        assert_eq!(
            names,
            ["AppxManifest.xml", "DATA", "DATA/One.bin", "DATA/two.bin"]
        );

        for second in ["DATA/one.BIN", "data"] {
            write_files(dir.path(), &[(second, text(30))]);
            let err = packed(dir.path()).unwrap_err();
            assert!(
                matches!(&err, X1zError::NameCollision { second: path, .. }
                    if path == &dir.path().join("Data/One.bin") || path == &dir.path().join(second)),
                "{err}"
            );
            std::fs::remove_file(dir.path().join(second)).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn entries_the_format_cannot_hold_are_refused() {
        use std::os::unix::ffi::OsStrExt;

        let refused = |add: &dyn Fn(&Path) -> std::io::Result<()>| {
            let dir = tempfile::tempdir().unwrap();
            write_files(dir.path(), &[("AppxManifest.xml", BASE_MANIFEST.into())]);
            if add(dir.path()).is_err() {
                // The volume cannot hold the entry either.
                return;
            }
            let err = packed(dir.path()).unwrap_err();
            assert!(matches!(err, X1zError::UnsupportedEntry { .. }), "{err}");
        };
        refused(&|dir| std::os::unix::fs::symlink("AppxManifest.xml", dir.join("link.xml")));
        refused(&|dir| std::os::unix::fs::symlink(dir, dir.join("loop")));
        refused(&|dir| std::fs::write(dir.join("a\\b"), b"x"));
        refused(&|dir| std::fs::write(dir.join(std::ffi::OsStr::from_bytes(b"\xFF")), b"x"));
        refused(&|dir| std::os::unix::net::UnixListener::bind(dir.join("socket")).map(|_| ()));
    }

    #[test]
    fn an_output_inside_the_input_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let dump = dir.path().join("Dump");
        std::fs::create_dir_all(dump.join("sub")).unwrap();
        for inside in [
            "Dump",
            "Dump/a.x1z",
            "Dump/sub/a.x1z",
            "Dump/new/deep/a.x1z",
            "new/../Dump/a.x1z",
            "Dump/sub/../a.x1z",
        ] {
            let err = ensure_output_outside(&dump, &dir.path().join(inside));
            assert!(
                matches!(err, Err(X1zError::OutputInsideInput(_))),
                "{inside}"
            );
        }
        for outside in ["Dump.x1z", "Dump/../a.x1z", "new/a.x1z", "Dump2/a.x1z"] {
            ensure_output_outside(&dump, &dir.path().join(outside)).unwrap();
        }
        #[cfg(unix)]
        {
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&dump, &link).unwrap();
            assert!(ensure_output_outside(&dump, &link.join("a.x1z")).is_err());
            assert!(ensure_output_outside(&link, &dump.join("a.x1z")).is_err());
        }
    }

    #[test]
    fn a_file_that_changes_after_it_was_listed_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        write_files(
            dir.path(),
            &[
                ("AppxManifest.xml", BASE_MANIFEST.into()),
                ("game.bin", text(100)),
            ],
        );
        let cancel = CancelToken::new();
        let dump = crate::microsoft::x1z::dump::inspect(dir.path()).unwrap();
        for len in [99, 101] {
            write_files(dir.path(), &[("game.bin", text(100))]);
            let listing = list(dir.path(), &cancel).unwrap();
            write_files(dir.path(), &[("game.bin", text(len))]);
            let out = tempfile::tempfile().unwrap();
            let done = AtomicU64::new(0);
            let result = pack_blocking(&dump, listing, "dump", out, 1, &done, &cancel);
            assert!(matches!(result, Err(X1zError::InputChanged(_))), "{len}");
        }

        let listing = list(dir.path(), &cancel).unwrap();
        let game = File::options()
            .write(true)
            .open(dir.path().join("game.bin"))
            .unwrap();
        game.set_modified(std::time::UNIX_EPOCH).unwrap();
        let out = tempfile::tempfile().unwrap();
        let result = pack_blocking(&dump, listing, "dump", out, 1, &AtomicU64::new(0), &cancel);
        assert!(matches!(result, Err(X1zError::InputChanged(_))));
    }

    #[test]
    fn sections_a_reader_would_refuse_are_not_written() {
        const HALF: usize = MAX_SECTIONS_TOTAL as usize / 2;
        let header = || super::super::test_fixtures::Parts::sample().header;
        let write = |sections| write_sections(&mut std::io::sink(), 4096, header(), sections);
        for sections in [
            vec![
                (SectionType::Nodes, vec![0; HALF]),
                (SectionType::Blocks, vec![0; HALF + 1]),
            ],
            vec![(SectionType::Meta, vec![0; (1 << 20) + 1])],
        ] {
            assert!(matches!(write(sections), Err(X1zError::DumpTooLarge)));
        }
    }

    #[test]
    fn the_size_known_from_the_listing_covers_the_tables_and_never_exceeds_the_real_one() {
        let files: Vec<_> = (0..300).map(|i| (format!("{i}"), Vec::new())).collect();
        let files: Vec<_> = files
            .iter()
            .map(|(name, data)| (name.as_str(), data.clone()))
            .collect();
        for files in [&files[..], &files[..1], &[]] {
            let package = package_of(files);
            let sections = &package.container.header.sections;
            let real: u64 = sections.iter().map(|section| section.size).sum();
            let known: u64 = [
                SectionType::Nodes,
                SectionType::Strings,
                SectionType::FileHash,
            ]
            .map(|ty| package.container.find(ty).unwrap().size)
            .iter()
            .sum();
            assert!((known..=real).contains(&least_sections_total(&package.tree)));
        }
    }

    #[test]
    fn an_icon_over_the_display_limit_still_verifies() {
        let dir = tempfile::tempdir().unwrap();
        write_files(dir.path(), &[("AppxManifest.xml", BASE_MANIFEST.into())]);
        let cancel = CancelToken::new();
        let mut dump = crate::microsoft::x1z::dump::inspect(dir.path()).unwrap();
        dump.icon = Some(noise(MAX_ICON_BYTES as usize + 1, 9));
        let listing = list(dir.path(), &cancel).unwrap();
        let mut out = tempfile::tempfile().unwrap();
        let file = out.try_clone().unwrap();
        pack_blocking(&dump, listing, "dump", file, 1, &AtomicU64::new(0), &cancel).unwrap();
        let mut bytes = Vec::new();
        out.rewind().unwrap();
        out.read_to_end(&mut bytes).unwrap();
        verify_bytes(&bytes).unwrap();
    }

    #[test]
    fn header_strings_are_cut_at_a_character() {
        assert_eq!(cut("Größe", 4), "Grö");
        assert_eq!(cut("Größe", 3), "Gr");
        assert_eq!(cut("Größe", 100), "Größe");
    }
}
