//! Validating NX reader. [`NxReader::open`] performs the spec's mount
//! validation (levels 1 and 2): header slots and generations, tail packing,
//! Catalog, Manifest and index digests, every table bound, sort order,
//! reference and string rule, the native metadata extensions, source
//! resources, media records and snapshot identities. Reads check each block
//! against its CRC-32C slices; whole-file reads also check the SHA-256.

use std::collections::{HashSet, VecDeque};
use std::fs::File;
use std::io::Read;
use std::sync::{Arc, Mutex, PoisonError};

use sha2::{Digest as _, Sha256};

use super::error::{NxarError, NxarResult, format_err};
use super::format::*;
use super::identity::{IdentityNode, IdentityScope, NodeFile, snapshot_identity};
use super::write::new_dctx;
use super::{
    DependencyKind, ExtOwner, MediaRef, NxFileRef, Platform, ProgramKind, SnapshotId,
    SnapshotMetadata, SnapshotType,
};
use crate::nintendo::nup::{Digest, TreeNode};
use crate::nintendo::nx::error::NxResult;
use crate::nintendo::nx::walker::NcaInput;
use crate::util::is_safe_dirent_name;
use crate::util::pread::file_read_exact_at;

/// Largest Manifest this reader loads into memory.
const MANIFEST_BUDGET: u64 = 128 << 20;
/// Largest hot index plus integrity table this reader loads into memory.
const INDEX_BUDGET: u64 = 256 << 20;
/// Snapshot nodes visited across all identity checks; directories may be
/// shared between snapshots, so this bounds the work separately.
pub(crate) const TOTAL_NODES_BUDGET: u64 = 16_000_000;
/// Nodes and full-path bytes of one snapshot materialized for its identity.
pub(crate) const SNAPSHOT_NODES_BUDGET: usize = 1_000_000;
pub(crate) const SNAPSHOT_PATH_BUDGET: u64 = 64 << 20;
/// Full-path bytes across all snapshots, which bounds the identity hashing
/// at open and every later walk ([`NxReader::tree`], file paths) when
/// snapshots share directories.
pub(crate) const TOTAL_PATH_BUDGET: u64 = 256 << 20;
/// Decoded blocks kept for the [`NxReader::file_storage`] views of one
/// archive, which share them.
const CACHE_BLOCKS: usize = 16;

const MASK_ICON: u8 = (1 << MEDIA_PNG) | (1 << MEDIA_JPEG);
const MASK_NPDM: u8 = 1 << MEDIA_NPDM;
const MASK_NACP: u8 = 1 << MEDIA_NACP;
const MASK_OPAQUE: u8 = 1 << MEDIA_OPAQUE;

/// An application and its display metadata.
#[derive(Debug, Clone)]
pub struct NxApp {
    pub platform: Platform,
    pub id: u64,
    pub title: Option<String>,
    pub publisher: Option<String>,
    pub icon: Option<MediaRef>,
    pub nacp: Option<MediaRef>,
    /// Lowercase BCP 47 tag, localized title, localized icon.
    pub localized: Vec<(String, Option<String>, Option<MediaRef>)>,
    /// The snapshot the display metadata comes from.
    pub metadata_snapshot: Option<SnapshotId>,
}

/// One dependency of a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NxDependency {
    pub kind: DependencyKind,
    pub content_id: Option<[u8; 16]>,
    /// Identity of the snapshot depended on; it may be outside the archive.
    pub target: [u8; 32],
}

/// One snapshot, in Catalog order.
#[derive(Debug, Clone)]
pub struct NxSnapshot {
    pub platform: Platform,
    pub app: u64,
    pub program: Option<(u64, ProgramKind)>,
    pub kind: SnapshotType,
    pub version: u32,
    /// Native Content ID; `None` when unknown or for add-on DLC.
    pub content_id: Option<[u8; 16]>,
    pub addon_id: Option<u64>,
    pub build_id: Option<[u8; 32]>,
    pub display_version: Option<String>,
    pub identity: [u8; 32],
    /// Sum of the tree's file sizes.
    pub logical_size: u64,
    pub npdm: Option<MediaRef>,
    /// Display metadata of this exact snapshot: the application row for
    /// the metadata snapshot, the metadata history for any other.
    pub metadata: Option<SnapshotMetadata>,
    pub required_firmware: Option<u32>,
    pub deps: Vec<NxDependency>,
}

/// A source resource: files kept from the source container outside every
/// snapshot (kind 1 is the original system-update `partition.hfs0`).
#[derive(Debug, Clone)]
pub struct NxSourceResource {
    pub app: u64,
    pub kind: u32,
    pub files: Vec<(String, NxFileRef)>,
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    /// Offset into the path pool.
    name: u32,
    name_len: u32,
    target: u32,
    kind: u8,
}

/// The open file and the validated block index, shared with every
/// [`NxReader::file_storage`] view.
pub(crate) struct Store {
    file: File,
    pub(crate) blocks: Vec<BlockRow>,
    checks: Vec<u32>,
    /// Recently decoded blocks by ID, least recently used first.
    cache: Mutex<VecDeque<(u32, Arc<Vec<u8>>)>>,
}

impl Store {
    /// Block `id` decoded, from the shared cache when recently read.
    fn block(&self, id: u32) -> NxarResult<Arc<Vec<u8>>> {
        {
            let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(i) = cache.iter().position(|(b, _)| *b == id)
                && let Some(hit) = cache.remove(i)
            {
                let block = Arc::clone(&hit.1);
                cache.push_back(hit);
                return Ok(block);
            }
        }
        // Decoding runs unlocked so concurrent readers do not queue on it.
        let mut out = Vec::new();
        self.load(id, &mut new_dctx()?, &mut Vec::new(), &mut out)?;
        let out = Arc::new(out);
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        if !cache.iter().any(|(b, _)| *b == id) {
            if cache.len() == CACHE_BLOCKS {
                cache.pop_front();
            }
            cache.push_back((id, Arc::clone(&out)));
        }
        Ok(out)
    }

    /// Reads, decodes and CRC-checks one block into `out`.
    pub(crate) fn load(
        &self,
        id: u32,
        dctx: &mut zstd::bulk::Decompressor<'static>,
        scratch: &mut Vec<u8>,
        out: &mut Vec<u8>,
    ) -> NxarResult<()> {
        let b = self.blocks[id as usize];
        out.resize(b.logical as usize, 0);
        if b.codec == CODEC_RAW {
            file_read_exact_at(&self.file, out, b.offset)?;
        } else {
            scratch.resize(b.stored as usize, 0);
            file_read_exact_at(&self.file, scratch, b.offset)?;
            let one_frame = zstd::zstd_safe::find_frame_compressed_size(scratch)
                == Ok(scratch.len())
                && matches!(zstd::zstd_safe::get_frame_content_size(scratch), Ok(Some(n)) if n == u64::from(b.logical))
                && zstd::zstd_safe::get_dict_id_from_frame(scratch).is_none();
            if !one_frame {
                return Err(NxarError::Integrity(format!(
                    "block {id} is not one zstd frame of its logical size"
                )));
            }
            let n = dctx
                .decompress_to_buffer(scratch.as_slice(), out.as_mut_slice())
                .map_err(|e| NxarError::Integrity(format!("block {id}: zstd {e}")))?;
            if n != out.len() {
                return Err(NxarError::Integrity(format!("block {id} decodes short")));
            }
        }
        let first = b.first_check as usize;
        for (k, slice) in out.chunks(CHECK_SIZE as usize).enumerate() {
            if CRC32C.checksum(slice) != self.checks[first + k] {
                return Err(NxarError::Integrity(format!(
                    "block {id} slice {k} fails its CRC-32C"
                )));
            }
        }
        Ok(())
    }
}

/// A mounted NX archive.
pub struct NxReader {
    pub(crate) store: Arc<Store>,
    catalog: Vec<u8>,
    exts: Vec<ExtensionRow>,
    apps: Vec<NxApp>,
    snapshots: Vec<NxSnapshot>,
    roots: Vec<u32>,
    pool: Vec<u8>,
    dirs: Vec<DirRow>,
    entries: Vec<Entry>,
    pub(crate) files: Vec<FileRow>,
    pub(crate) refs: Vec<u32>,
    media_offset: u64,
    pub(crate) media: Vec<MediaRow>,
    resources: Vec<NxSourceResource>,
}

fn range_ok(off: u64, size: u64, limit: u64) -> bool {
    off.checked_add(size).is_some_and(|end| end <= limit)
}

fn zero_gap(file: &File, at: u64, len: u64) -> NxarResult<()> {
    let mut gap = vec![0u8; len as usize];
    file_read_exact_at(file, &mut gap, at)?;
    if is_zero(&gap) {
        Ok(())
    } else {
        Err(format_err("nonzero alignment padding"))
    }
}

fn read_region(file: &File, at: u64, len: u64) -> NxarResult<Vec<u8>> {
    let mut b = vec![0u8; len as usize];
    file_read_exact_at(file, &mut b, at)?;
    Ok(b)
}

impl NxReader {
    /// Opens and validates an archive (spec levels 1 and 2). When the newest
    /// header generation is damaged, the older valid one is used.
    ///
    /// # Errors
    ///
    /// Fails with [`NxarError::Unsupported`] for a non-NX file, an unknown
    /// version, feature bit or required extension, [`NxarError::Limit`] for
    /// a count or size above the spec or this reader's budget,
    /// [`NxarError::Integrity`] for a digest mismatch, and
    /// [`NxarError::Format`] for any other rule violation.
    pub fn open(file: File) -> NxarResult<Self> {
        let physical = file.metadata()?.len();
        if physical < DATA_OFFSET {
            return Err(format_err("file is shorter than the header area"));
        }
        if physical > i64::MAX as u64 {
            return Err(NxarError::Limit("file exceeds INT64_MAX".into()));
        }
        let area = read_region(&file, 0, DATA_OFFSET)?;
        let mut any_magic = false;
        let mut slots: Vec<&[u8]> = Vec::with_capacity(2);
        for page in area.chunks(PAGE_SIZE as usize) {
            if &page[..4] != MAGIC {
                continue;
            }
            any_magic = true;
            if CRC32C.checksum(&page[..252]) == rd32(page, 252) && is_zero(&page[HEADER_SIZE..]) {
                slots.push(page);
            }
        }
        slots.sort_by_key(|p| std::cmp::Reverse(rd64(p, 216)));
        let (newer, older) = match slots.as_slice() {
            [] if any_magic => {
                return Err(NxarError::Integrity(
                    "no header slot has a valid CRC and zero padding".into(),
                ));
            }
            [] => return Err(NxarError::Unsupported("not an NX archive".into())),
            [one] => (*one, None),
            [a, b, ..] if rd64(a, 216) == rd64(b, 216) => {
                if a[..HEADER_SIZE] != b[..HEADER_SIZE] {
                    return Err(format_err(
                        "both header slots have the same generation but differ",
                    ));
                }
                (*a, None)
            }
            [a, b, ..] => (*a, Some(*b)),
        };
        let Some(older) = older else {
            return Self::mount(file, newer, physical);
        };
        match Self::mount(file.try_clone()?, newer, physical) {
            Err(e @ (NxarError::Format(_) | NxarError::Integrity(_))) => {
                Self::mount(file, older, physical).map_err(|_| e)
            }
            other => other,
        }
    }

    fn mount(file: File, slot: &[u8], physical: u64) -> NxarResult<Self> {
        let h = Header::decode(slot)?;
        if h.archive_size > physical {
            return Err(format_err("archive size exceeds the file"));
        }
        let size = h.archive_size;
        if !(CATALOG_HEADER..=MAX_CATALOG).contains(&h.catalog_size)
            || !range_ok(h.catalog_offset, h.catalog_size, size)
        {
            return Err(format_err("Catalog range or size is invalid"));
        }
        if !(MANIFEST_HEADER..=MAX_MANIFEST).contains(&h.manifest_size)
            || !range_ok(h.manifest_offset, h.manifest_size, size)
        {
            return Err(format_err("Manifest range or size is invalid"));
        }
        if h.block_count > MAX_BLOCKS || h.integrity_size % 4 != 0 {
            return Err(format_err("block count and integrity size disagree"));
        }
        if h.block_count == 0 {
            if h.index_offset != 0
                || h.integrity_offset != 0
                || h.integrity_size != 0
                || h.data_offset != 0
                || h.data_size != 0
            {
                return Err(format_err("empty block index has data fields"));
            }
        } else if h.data_offset != DATA_OFFSET
            || h.index_offset == 0
            || h.integrity_offset == 0
            || h.data_size == 0
            || h.integrity_size == 0
            || !range_ok(h.data_offset, h.data_size, size)
        {
            return Err(format_err("block index without its regions"));
        }
        if h.media_size != 0 && !(MEDIA_HEADER..=MAX_MEDIA_REGION).contains(&h.media_size) {
            return Err(format_err("Media region size is invalid"));
        }
        if h.media_size == 0 && h.media_offset != 0 {
            return Err(format_err("absent Media region has an offset"));
        }

        let mut tail = Vec::with_capacity(5);
        if h.media_size != 0 {
            tail.push((h.media_offset, h.media_size));
        }
        tail.push((h.catalog_offset, h.catalog_size));
        tail.push((h.manifest_offset, h.manifest_size));
        if h.block_count != 0 {
            tail.push((h.index_offset, h.block_count * BLOCK_ROW));
            tail.push((h.integrity_offset, h.integrity_size));
        }
        let data_end = if h.block_count != 0 {
            h.data_offset + h.data_size
        } else {
            DATA_OFFSET
        };
        let tail_start = align_up(data_end, 16).ok_or_else(|| format_err("data end overflows"))?;
        if tail[0].0 % 16 != 0 || tail[0].0 < tail_start {
            return Err(format_err("tail does not start after the data region"));
        }
        let mut cursor = tail[0].0;
        for &(off, len) in &tail {
            let packed = align_up(cursor, 16).ok_or_else(|| format_err("tail overflows"))?;
            if off != packed || !range_ok(off, len, size) {
                return Err(format_err("tail regions are not packed in order"));
            }
            zero_gap(&file, cursor, off - cursor)?;
            cursor = off + len;
        }
        if cursor != size {
            return Err(format_err("archive size is not the end of the tail"));
        }

        let media_header = if h.media_size != 0 {
            let mh = MediaHeader::decode(&read_region(&file, h.media_offset, MEDIA_HEADER)?)?;
            let expected = (MEDIA_HEADER + u64::from(mh.count) * MEDIA_ROW).next_multiple_of(16);
            if mh.total_size != h.media_size
                || mh.count == 0
                || mh.count > MAX_MEDIA
                || u64::from(mh.payload_offset) != expected
                || expected > h.media_size
            {
                return Err(format_err("Media region header is invalid"));
            }
            Some(mh)
        } else {
            None
        };
        let media_count = media_header.as_ref().map_or(0, |m| m.count);

        let catalog = read_region(&file, h.catalog_offset, h.catalog_size)?;
        if <[u8; 32]>::from(Sha256::digest(&catalog)) != h.catalog_sha256 {
            return Err(NxarError::Integrity("Catalog SHA-256 mismatch".into()));
        }
        let cat = parse_catalog(&catalog, h.minor, media_count)?;

        if h.manifest_size > MANIFEST_BUDGET {
            return Err(NxarError::Limit(
                "Manifest exceeds the reader budget".into(),
            ));
        }
        let index_len = h.block_count * BLOCK_ROW + h.integrity_size;
        if index_len > INDEX_BUDGET {
            return Err(NxarError::Limit(
                "block index exceeds the reader budget".into(),
            ));
        }
        let manifest = read_region(&file, h.manifest_offset, h.manifest_size)?;
        if <[u8; 32]>::from(Sha256::digest(&manifest)) != h.manifest_sha256 {
            return Err(NxarError::Integrity("Manifest SHA-256 mismatch".into()));
        }
        let index = read_region(&file, h.index_offset, h.block_count * BLOCK_ROW)?;
        let integrity = read_region(&file, h.integrity_offset, h.integrity_size)?;
        let mut hasher = Sha256::new();
        hasher.update(&index);
        hasher.update(&integrity);
        if <[u8; 32]>::from(hasher.finalize()) != h.index_sha256 {
            return Err(NxarError::Integrity("index SHA-256 mismatch".into()));
        }

        let m = parse_manifest(&manifest, h.manifest_size)?;
        drop(manifest);
        let mut blocks = Vec::with_capacity(h.block_count as usize);
        let mut prev_end = DATA_OFFSET;
        let mut next_check = 0u64;
        for row in index.chunks(BLOCK_ROW as usize) {
            let b = BlockRow::decode(row)?;
            let start =
                align_up(prev_end, 16).ok_or_else(|| format_err("block offset overflows"))?;
            if b.codec > CODEC_ZSTD
                || b.logical == 0
                || b.logical > MAX_BLOCK_LOGICAL
                || b.stored == 0
                || b.stored > MAX_BLOCK_STORED
                || (b.codec == CODEC_RAW && b.stored != b.logical)
                || b.offset % 16 != 0
                || b.offset < start
                || !range_ok(b.offset, u64::from(b.stored), data_end)
            {
                return Err(format_err("block descriptor is invalid or out of order"));
            }
            if u64::from(b.first_check) != next_check {
                return Err(format_err(
                    "block first_check is not the running slice count",
                ));
            }
            next_check += b.checks();
            prev_end = b.offset + u64::from(b.stored);
            blocks.push(b);
        }
        drop(index);
        if h.block_count != 0 && prev_end != data_end {
            return Err(format_err("data region does not end at the last block"));
        }
        if next_check * 4 != h.integrity_size {
            return Err(format_err("integrity table size disagrees with the blocks"));
        }
        for f in &m.files {
            let chunk = 1u64 << f.chunk_log2;
            for j in 0..f.block_count {
                let id = m.refs[(f.first_ref + j) as usize];
                if id as usize >= blocks.len() {
                    return Err(format_err("block reference names a missing block"));
                }
                let want = chunk.min(f.size - u64::from(j) * chunk);
                if u64::from(blocks[id as usize].logical) != want {
                    return Err(format_err("referenced block has the wrong chunk length"));
                }
            }
        }
        let checks = integrity
            .chunks(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();

        let media = match &media_header {
            Some(mh) => validate_media(&file, h.media_offset, h.media_size, mh, &cat)?,
            None => Vec::new(),
        };

        let mut reader = Self {
            store: Arc::new(Store {
                file,
                blocks,
                checks,
                cache: Mutex::new(VecDeque::with_capacity(CACHE_BLOCKS)),
            }),
            catalog: Vec::new(),
            exts: Vec::new(),
            apps: Vec::new(),
            snapshots: Vec::new(),
            roots: cat.snaps.iter().map(|s| s.root_dir).collect(),
            pool: m.pool,
            dirs: m.dirs,
            entries: m.entries,
            files: m.files,
            refs: m.refs,
            media_offset: h.media_offset,
            media,
            resources: Vec::new(),
        };
        reader.check_resources(&cat)?;
        reader.check_identities(&cat)?;
        reader.publish(cat, catalog);
        Ok(reader)
    }

    fn check_resources(&mut self, cat: &Catalog) -> NxarResult<()> {
        let mut roots = HashSet::new();
        for &(app, kind, root) in &cat.resources {
            let dir = *self
                .dirs
                .get(root as usize)
                .ok_or_else(|| format_err("source resource root out of range"))?;
            if dir.count == 0 || (kind == 1 && dir.count != 1) || !roots.insert(root) {
                return Err(format_err("invalid source resource root"));
            }
            let mut files = Vec::with_capacity(dir.count as usize);
            let mut used = HashSet::new();
            for e in &self.entries[dir.first as usize..(dir.first + dir.count) as usize] {
                let name = self.name(e);
                if e.kind != KIND_FILE
                    || !used.insert(e.target)
                    || (kind == 1 && name != "partition.hfs0")
                {
                    return Err(format_err("source resource is not a flat unique file set"));
                }
                files.push((name.to_owned(), NxFileRef(e.target)));
            }
            self.resources.push(NxSourceResource {
                app: cat.apps[app as usize].id,
                kind,
                files,
            });
        }
        if self.roots.iter().any(|r| roots.contains(r))
            || self
                .entries
                .iter()
                .any(|e| e.kind == KIND_DIR && roots.contains(&e.target))
        {
            return Err(format_err("source resource root is part of another tree"));
        }
        Ok(())
    }

    /// Walks every snapshot: no directory or file twice in one tree, depth
    /// and size limits, the logical size, and the identity.
    fn check_identities(&self, cat: &Catalog) -> NxarResult<()> {
        let mut seen_dirs = vec![u32::MAX; self.dirs.len()];
        let mut seen_files = vec![u32::MAX; self.files.len()];
        let mut total_nodes = 0u64;
        let mut total_path_bytes = 0u64;
        let mut identities = HashSet::with_capacity(cat.snaps.len());
        for (si, s) in cat.snaps.iter().enumerate() {
            let stamp = si as u32;
            let mut nodes: Vec<(Vec<u8>, NodeFile)> = Vec::new();
            let mut path_bytes = 0u64;
            let mut logical = 0u64;
            let root = s.root_dir;
            if root as usize >= self.dirs.len() {
                return Err(format_err("snapshot root out of range"));
            }
            seen_dirs[root as usize] = stamp;
            let mut stack: Vec<(u32, u32, Vec<u8>)> = vec![(root, 0, Vec::new())];
            while let Some((dir, depth, prefix)) = stack.pop() {
                let d = self.dirs[dir as usize];
                for e in &self.entries[d.first as usize..(d.first + d.count) as usize] {
                    let mut path = prefix.clone();
                    if !path.is_empty() {
                        path.push(b'/');
                    }
                    path.extend_from_slice(self.name(e).as_bytes());
                    total_nodes += 1;
                    path_bytes += path.len() as u64;
                    total_path_bytes += path.len() as u64;
                    if total_nodes > TOTAL_NODES_BUDGET
                        || nodes.len() >= SNAPSHOT_NODES_BUDGET
                        || path_bytes > SNAPSHOT_PATH_BUDGET
                        || total_path_bytes > TOTAL_PATH_BUDGET
                    {
                        return Err(NxarError::Limit(
                            "snapshot trees exceed the reader budget".into(),
                        ));
                    }
                    if e.kind == KIND_DIR {
                        let t = e.target as usize;
                        if seen_dirs[t] == stamp {
                            return Err(format_err("directory repeated or cyclic in a snapshot"));
                        }
                        if depth as usize >= MAX_DEPTH {
                            return Err(NxarError::Limit("directory depth exceeds 256".into()));
                        }
                        seen_dirs[t] = stamp;
                        stack.push((e.target, depth + 1, path.clone()));
                        nodes.push((path, None));
                    } else {
                        let t = e.target as usize;
                        if seen_files[t] == stamp {
                            return Err(format_err("file record repeated in a snapshot"));
                        }
                        seen_files[t] = stamp;
                        let f = self.files[t];
                        logical = logical
                            .checked_add(f.size)
                            .ok_or_else(|| format_err("snapshot size overflows"))?;
                        nodes.push((path, Some((f.size, f.sha256))));
                    }
                }
            }
            if logical != s.logical_size {
                return Err(format_err("snapshot logical size mismatch"));
            }
            let app = &cat.apps[cat.owner[si] as usize];
            let program = match s.program_index {
                NO_INDEX => u64::MAX,
                p => cat.programs[p as usize].id,
            };
            let mut ident: Vec<IdentityNode<'_>> =
                nodes.iter().map(|(p, f)| (p.as_slice(), *f)).collect();
            let id = snapshot_identity(
                &IdentityScope {
                    platform: app.platform,
                    app: app.id,
                    program,
                    kind: s.kind,
                    version: s.version,
                    content_id: s.content_id,
                },
                &mut ident,
            );
            if id != s.identity {
                return Err(NxarError::Integrity(format!(
                    "snapshot {si} identity mismatch"
                )));
            }
            if !identities.insert(id) {
                return Err(format_err("duplicate snapshot identity"));
            }
        }
        Ok(())
    }

    /// Turns validated Catalog rows into the public views.
    fn publish(&mut self, cat: Catalog, catalog: Vec<u8>) {
        let text = |r: StrRef| -> Option<String> {
            (r.off != NO_INDEX).then(|| {
                let at = cat.string_offset as usize + r.off as usize;
                String::from_utf8_lossy(&catalog[at..at + r.len as usize]).into_owned()
            })
        };
        let media = |i: u32| (i != NO_INDEX).then_some(MediaRef(i));
        let platform = |p: u8| Platform::from_u8(p).unwrap_or(Platform::Unknown);
        let localized = |rows: &[LocalizedRow]| {
            rows.iter()
                .map(|l| {
                    (
                        text(l.language).unwrap_or_default(),
                        text(l.title),
                        media(l.icon),
                    )
                })
                .collect()
        };
        let apps: Vec<NxApp> = cat
            .apps
            .iter()
            .map(|a| NxApp {
                platform: platform(a.platform),
                id: a.id,
                title: text(a.title),
                publisher: text(a.publisher),
                icon: media(a.icon),
                nacp: media(a.nacp),
                localized: localized(
                    &cat.localized[a.first_localized as usize
                        ..(a.first_localized + a.localized_count) as usize],
                ),
                metadata_snapshot: (a.metadata_snapshot != NO_INDEX)
                    .then_some(SnapshotId(a.metadata_snapshot)),
            })
            .collect();
        self.snapshots = cat
            .snaps
            .iter()
            .enumerate()
            .map(|(si, s)| {
                let app = &apps[cat.owner[si] as usize];
                let addon = s.flags & SNAP_ADDON != 0;
                let metadata = if app.metadata_snapshot == Some(SnapshotId(si as u32)) {
                    Some(SnapshotMetadata {
                        title: app.title.clone(),
                        publisher: app.publisher.clone(),
                        icon: app.icon,
                        nacp: app.nacp,
                        localized: app.localized.clone(),
                    })
                } else {
                    cat.history[si].as_ref().map(|h| SnapshotMetadata {
                        title: text(h.title),
                        publisher: text(h.publisher),
                        icon: media(h.icon),
                        nacp: media(h.nacp),
                        localized: localized(&h.localized),
                    })
                };
                NxSnapshot {
                    platform: app.platform,
                    app: app.id,
                    program: (s.program_index != NO_INDEX).then(|| {
                        let p = &cat.programs[s.program_index as usize];
                        (
                            p.id,
                            ProgramKind::from_u8(p.kind).unwrap_or(ProgramKind::Unknown),
                        )
                    }),
                    kind: SnapshotType::from_u8(s.kind).unwrap_or(SnapshotType::Unknown),
                    version: s.version,
                    content_id: (!addon && s.content_id != [0; 16]).then_some(s.content_id),
                    addon_id: addon.then(|| rd64(&s.content_id, 0)),
                    build_id: (s.build_id != [0; 32]).then_some(s.build_id),
                    display_version: text(s.display_version),
                    identity: s.identity,
                    logical_size: s.logical_size,
                    npdm: media(cat.snap_npdm[si]),
                    metadata,
                    required_firmware: cat.snap_firmware[si],
                    deps: cat.deps[s.first_dependency as usize
                        ..(s.first_dependency + s.dependency_count) as usize]
                        .iter()
                        .map(|d| NxDependency {
                            kind: DependencyKind::from_u8(d.kind)
                                .unwrap_or(DependencyKind::Requires),
                            content_id: d.content_id,
                            target: d.target,
                        })
                        .collect(),
                }
            })
            .collect();
        self.apps = apps;
        self.exts = cat.exts;
        self.catalog = catalog;
    }

    fn name(&self, e: &Entry) -> &str {
        let at = e.name as usize;
        std::str::from_utf8(&self.pool[at..at + e.name_len as usize])
            .expect("entry names are checked as UTF-8 at open")
    }

    /// Applications in Catalog order.
    pub fn apps(&self) -> &[NxApp] {
        &self.apps
    }

    /// Snapshots in Catalog order; [`SnapshotId`] values index this slice.
    pub fn snapshots(&self) -> &[NxSnapshot] {
        &self.snapshots
    }

    /// Source resources in Catalog order.
    pub fn source_resources(&self) -> &[NxSourceResource] {
        &self.resources
    }

    /// Every node of snapshot `snap` except the root, parents before
    /// children, siblings in name order.
    ///
    /// # Panics
    ///
    /// Panics when `snap` is not a snapshot index of this archive.
    pub fn tree(&self, snap: usize) -> Vec<(TreeNode, Option<NxFileRef>)> {
        let mut out = Vec::new();
        let mut stack = vec![(self.roots[snap], String::new())];
        while let Some((dir, prefix)) = stack.pop() {
            let d = self.dirs[dir as usize];
            let children = &self.entries[d.first as usize..(d.first + d.count) as usize];
            let mut subdirs = Vec::new();
            for e in children {
                let path = if prefix.is_empty() {
                    self.name(e).to_owned()
                } else {
                    format!("{prefix}/{}", self.name(e))
                };
                if e.kind == KIND_DIR {
                    out.push((
                        TreeNode {
                            path: path.clone(),
                            size: None,
                        },
                        None,
                    ));
                    subdirs.push((e.target, path));
                } else {
                    let size = self.files[e.target as usize].size;
                    out.push((
                        TreeNode {
                            path,
                            size: Some(size),
                        },
                        Some(NxFileRef(e.target)),
                    ));
                }
            }
            stack.extend(subdirs.into_iter().rev());
        }
        out
    }

    /// Size and SHA-256 of a file record.
    ///
    /// # Panics
    ///
    /// Panics when `f` does not come from this archive.
    pub fn file_info(&self, f: NxFileRef) -> Digest {
        let r = &self.files[f.0 as usize];
        Digest {
            size: r.size,
            sha256: r.sha256,
        }
    }

    /// Reads a media payload and checks its SHA-256.
    ///
    /// # Errors
    ///
    /// Fails for an unknown media index, on I/O errors, and with
    /// [`NxarError::Integrity`] when the payload does not match its digest.
    pub fn media(&self, m: MediaRef) -> NxarResult<Vec<u8>> {
        let rec = self
            .media
            .get(m.0 as usize)
            .ok_or_else(|| format_err("unknown media index"))?;
        let bytes = read_region(&self.store.file, self.media_offset + rec.offset, rec.size)?;
        if <[u8; 32]>::from(Sha256::digest(&bytes)) != rec.sha256 {
            return Err(NxarError::Integrity(format!(
                "media {} SHA-256 mismatch",
                m.0
            )));
        }
        Ok(bytes)
    }

    /// The payload of the extension `ty` owned by `owner`, if present. An
    /// [`ExtOwner::App`] ID matches the first application with that ID.
    pub fn extension(&self, ty: u32, owner: ExtOwner) -> Option<&[u8]> {
        let (kind, index) = match owner {
            ExtOwner::Archive => (0, NO_INDEX),
            ExtOwner::App(id) => (1, self.apps.iter().position(|a| a.id == id)? as u32),
            ExtOwner::Snapshot(SnapshotId(i)) => (3, i),
        };
        let e = self
            .exts
            .iter()
            .find(|e| e.ty == ty && e.owner_kind == kind && e.owner_index == index)?;
        Some(&self.catalog[e.data_offset as usize..(e.data_offset + e.data_size) as usize])
    }

    /// Opens a file for sequential reading. Every block is checked against
    /// its CRC-32C slices and the file's SHA-256 is checked before its last
    /// bytes are returned.
    ///
    /// # Errors
    ///
    /// Fails when a zstd decompression context cannot be created. Read
    /// errors carry an [`NxarError`] inside the `io::Error`.
    ///
    /// # Panics
    ///
    /// Panics when `f` does not come from this archive.
    pub fn open_file(&self, f: NxFileRef) -> NxarResult<Box<dyn Read + Send + '_>> {
        let rec = self.files[f.0 as usize];
        Ok(Box::new(FileReader {
            store: &self.store,
            ids: &self.refs[rec.first_ref as usize..(rec.first_ref + rec.block_count) as usize],
            next: 0,
            buf: Vec::new(),
            pos: 0,
            scratch: Vec::new(),
            hasher: Some(Sha256::new()),
            expected: rec.sha256,
            dctx: new_dctx()?,
        }))
    }

    /// A random-access view of a file for the NCA readers. Each read decodes
    /// and CRC-checks the blocks it touches and keeps the last few decoded.
    ///
    /// # Errors
    ///
    /// Infallible today; the `Result` keeps room for lazily mapped stores.
    ///
    /// # Panics
    ///
    /// Panics when `f` does not come from this archive.
    pub fn file_storage(&self, f: NxFileRef) -> NxarResult<Arc<dyn NcaInput>> {
        let rec = self.files[f.0 as usize];
        Ok(Arc::new(FileStorage {
            store: Arc::clone(&self.store),
            ids: self.refs[rec.first_ref as usize..(rec.first_ref + rec.block_count) as usize]
                .to_vec(),
            size: rec.size,
            chunk_log2: rec.chunk_log2,
        }))
    }

    /// First path of each file record in snapshot and resource trees, for
    /// reports.
    pub(crate) fn file_paths(&self) -> Vec<Option<String>> {
        let mut paths = vec![None; self.files.len()];
        for (si, s) in self.snapshots.iter().enumerate() {
            for (node, f) in self.tree(si) {
                if let Some(f) = f {
                    paths[f.0 as usize].get_or_insert_with(|| {
                        format!("{:016x}/v{}/{}", s.app, s.version, node.path)
                    });
                }
            }
        }
        for r in &self.resources {
            for (name, f) in &r.files {
                paths[f.0 as usize]
                    .get_or_insert_with(|| format!("{:016x}/resource/{name}", r.app));
            }
        }
        paths
    }
}

struct FileReader<'a> {
    store: &'a Store,
    ids: &'a [u32],
    next: usize,
    buf: Vec<u8>,
    pos: usize,
    scratch: Vec<u8>,
    hasher: Option<Sha256>,
    expected: [u8; 32],
    dctx: zstd::bulk::Decompressor<'static>,
}

impl FileReader<'_> {
    fn check_digest(&mut self) -> std::io::Result<()> {
        if let Some(h) = self.hasher.take()
            && <[u8; 32]>::from(h.finalize()) != self.expected
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                NxarError::Integrity("file SHA-256 mismatch".into()),
            ));
        }
        Ok(())
    }
}

impl Read for FileReader<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        while self.pos == self.buf.len() {
            if self.next == self.ids.len() {
                self.check_digest()?;
                return Ok(0);
            }
            self.store
                .load(
                    self.ids[self.next],
                    &mut self.dctx,
                    &mut self.scratch,
                    &mut self.buf,
                )
                .map_err(|e| match e {
                    NxarError::Io(e) => e,
                    other => std::io::Error::new(std::io::ErrorKind::InvalidData, other),
                })?;
            if let Some(h) = self.hasher.as_mut() {
                h.update(&self.buf);
            }
            self.next += 1;
            self.pos = 0;
            if self.next == self.ids.len() {
                self.check_digest()?;
            }
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

struct FileStorage {
    store: Arc<Store>,
    ids: Vec<u32>,
    size: u64,
    chunk_log2: u8,
}

impl NcaInput for FileStorage {
    fn read_exact_at(&self, mut buf: &mut [u8], offset: u64) -> NxResult<()> {
        if !range_ok(offset, buf.len() as u64, self.size) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "read past the end of an NX file",
            )
            .into());
        }
        let mut pos = offset;
        while !buf.is_empty() {
            let index = (pos >> self.chunk_log2) as usize;
            let within = (pos & ((1u64 << self.chunk_log2) - 1)) as usize;
            let block = self.store.block(self.ids[index])?;
            let n = buf.len().min(block.len() - within);
            buf[..n].copy_from_slice(&block[within..within + n]);
            buf = &mut buf[n..];
            pos += n as u64;
        }
        Ok(())
    }
}

/// Validated Catalog rows plus the per-snapshot values the extensions add.
struct Catalog {
    string_offset: u64,
    apps: Vec<AppRow>,
    programs: Vec<ProgramRow>,
    snaps: Vec<SnapshotRow>,
    localized: Vec<LocalizedRow>,
    deps: Vec<DependencyRow>,
    exts: Vec<ExtensionRow>,
    /// Application index per snapshot.
    owner: Vec<u32>,
    snap_npdm: Vec<u32>,
    /// Metadata history row per snapshot.
    history: Vec<Option<HistoryRow>>,
    snap_firmware: Vec<Option<u32>>,
    /// (application index, kind, root directory).
    resources: Vec<(u32, u32, u32)>,
    media_mask: Vec<u8>,
    media_uses: Vec<u32>,
}

/// Display metadata references of one snapshot's metadata history row.
struct HistoryRow {
    title: StrRef,
    publisher: StrRef,
    icon: u32,
    nacp: u32,
    localized: Vec<LocalizedRow>,
}

struct CatalogParser<'a> {
    c: &'a [u8],
    string_offset: u64,
    string_size: u64,
    media_mask: Vec<u8>,
    media_uses: Vec<u32>,
}

impl<'a> CatalogParser<'a> {
    fn str_ok(&self, r: StrRef, max: u32, required: bool) -> bool {
        if r.off == NO_INDEX {
            return r.len == 0 && !required;
        }
        if r.len == 0
            || r.len > max
            || !range_ok(u64::from(r.off), u64::from(r.len), self.string_size)
        {
            return false;
        }
        valid_text(self.text(r))
    }

    fn text(&self, r: StrRef) -> &'a [u8] {
        let at = (self.string_offset + u64::from(r.off)) as usize;
        &self.c[at..at + r.len as usize]
    }

    /// Counts one reference to a media record; every owner must accept the
    /// record's actual type, so the allowed set narrows with each use.
    fn media_use(&mut self, index: u32, mask: u8) -> NxarResult<()> {
        if index == NO_INDEX {
            return Ok(());
        }
        let i = index as usize;
        if i >= self.media_mask.len() {
            return Err(format_err("media reference out of range"));
        }
        let allowed = if self.media_uses[i] > 0 {
            self.media_mask[i] & mask
        } else {
            mask
        };
        if allowed == 0 {
            return Err(format_err("media record referenced with conflicting types"));
        }
        self.media_mask[i] = allowed;
        self.media_uses[i] += 1;
        Ok(())
    }

    fn localized(&mut self, l: &LocalizedRow) -> NxarResult<()> {
        if !self.str_ok(l.language, MAX_LANGUAGE, true)
            || !valid_language(self.text(l.language))
            || !self.str_ok(l.title, MAX_STRING, false)
            || (l.title.off == NO_INDEX && l.icon == NO_INDEX)
        {
            return Err(format_err("invalid localized entry"));
        }
        self.media_use(l.icon, MASK_ICON)
    }
}

fn parse_catalog(c: &[u8], minor: u16, media_count: u32) -> NxarResult<Catalog> {
    let size = c.len() as u64;
    let h = CatalogHeader::decode(c)?;
    if h.total_size != size {
        return Err(format_err("Catalog total size disagrees with the header"));
    }
    let [na, np, ns, nl, nd, ne] = h.counts;
    if na == 0
        || na > MAX_APPS
        || np > MAX_PROGRAMS
        || ns == 0
        || ns > MAX_SNAPSHOTS
        || nl > MAX_LOCALIZED
        || nd > MAX_DEPENDENCIES
        || ne > MAX_EXTENSIONS
    {
        return Err(NxarError::Limit(
            "Catalog count outside the spec limits".into(),
        ));
    }
    let mut cursor = CATALOG_HEADER;
    for i in 0..6 {
        let count = u64::from(h.counts[i]);
        if count == 0 {
            if h.offsets[i] != 0 {
                return Err(format_err("empty Catalog table has an offset"));
            }
            continue;
        }
        let at = cursor.next_multiple_of(8);
        if at > size || !is_zero(&c[cursor as usize..at as usize]) {
            return Err(format_err("Catalog table padding is invalid"));
        }
        if h.offsets[i] != at || count > (size - at) / CATALOG_WIDTHS[i] {
            return Err(format_err("Catalog table offset or size is invalid"));
        }
        cursor = at + count * CATALOG_WIDTHS[i];
    }
    let at = cursor.next_multiple_of(8);
    if at > size || !is_zero(&c[cursor as usize..at as usize]) {
        return Err(format_err("string pool padding is invalid"));
    }
    if h.string_offset != at || !range_ok(h.string_offset, h.string_size, size) {
        return Err(format_err("string pool range is invalid"));
    }
    let mut p = CatalogParser {
        c,
        string_offset: h.string_offset,
        string_size: h.string_size,
        media_mask: vec![0; media_count as usize],
        media_uses: vec![0; media_count as usize],
    };
    let row = |table: usize, i: u32| {
        let at = (h.offsets[table] + u64::from(i) * CATALOG_WIDTHS[table]) as usize;
        &c[at..at + CATALOG_WIDTHS[table] as usize]
    };

    let mut apps = Vec::with_capacity(na as usize);
    let mut owner = vec![NO_INDEX; ns as usize];
    let mut localized_owner = vec![NO_INDEX; nl as usize];
    let (mut prog_cursor, mut snap_cursor, mut local_cursor) = (0u32, 0u32, 0u32);
    for i in 0..na {
        let a = AppRow::decode(row(0, i))?;
        if a.id == 0 || a.platform > 2 || a.flags & !3 != 0 {
            return Err(format_err("invalid application fields"));
        }
        if let Some(prev) = apps.last().map(|p: &AppRow| (p.platform, p.id))
            && prev >= (a.platform, a.id)
        {
            return Err(format_err("applications are not sorted and unique"));
        }
        if a.program_count != 0 {
            if a.first_program != prog_cursor || a.program_count > np - prog_cursor {
                return Err(format_err("application program range is invalid"));
            }
            prog_cursor += a.program_count;
        } else if a.first_program != NO_INDEX {
            return Err(format_err("empty program range must use the absent index"));
        }
        if a.first_snapshot != snap_cursor
            || a.snapshot_count == 0
            || a.snapshot_count > ns - snap_cursor
        {
            return Err(format_err("application snapshot range is invalid"));
        }
        owner[a.first_snapshot as usize..(a.first_snapshot + a.snapshot_count) as usize].fill(i);
        snap_cursor += a.snapshot_count;
        if a.first_localized != local_cursor || a.localized_count > nl - local_cursor {
            return Err(format_err("application localized range is invalid"));
        }
        localized_owner
            [a.first_localized as usize..(a.first_localized + a.localized_count) as usize]
            .fill(i);
        local_cursor += a.localized_count;
        if !p.str_ok(a.title, MAX_STRING, false) || !p.str_ok(a.publisher, MAX_STRING, false) {
            return Err(format_err("invalid application display string"));
        }
        p.media_use(a.icon, MASK_ICON)?;
        p.media_use(a.nacp, MASK_NACP)?;
        if a.opaque_count != 0 {
            if a.first_opaque == NO_INDEX
                || a.first_opaque > media_count
                || a.opaque_count > media_count - a.first_opaque
            {
                return Err(format_err("opaque media range is invalid"));
            }
            for j in a.first_opaque..a.first_opaque + a.opaque_count {
                p.media_use(j, MASK_OPAQUE)?;
            }
        } else if a.first_opaque != 0 && a.first_opaque != NO_INDEX {
            return Err(format_err("empty opaque range has an invalid start"));
        }
        apps.push(a);
    }
    if prog_cursor != np || snap_cursor != ns || local_cursor != nl {
        return Err(format_err("application ranges do not cover their tables"));
    }

    let mut programs: Vec<ProgramRow> = Vec::with_capacity(np as usize);
    for i in 0..np {
        let pr = ProgramRow::decode(row(1, i))?;
        if pr.id == 0 || pr.app_index >= na || pr.kind > 2 || pr.flags & !1 != 0 {
            return Err(format_err("invalid program fields"));
        }
        if (pr.flags & 1 != 0) == (pr.content_id == [0; 16]) {
            return Err(format_err(
                "program content ID flag disagrees with its value",
            ));
        }
        if let Some(prev) = programs.last()
            && (prev.app_index, prev.id) >= (pr.app_index, pr.id)
        {
            return Err(format_err("programs are not sorted"));
        }
        p.media_use(pr.npdm, MASK_NPDM)?;
        if pr.npdm != NO_INDEX && pr.snapshot_count != 1 {
            return Err(format_err("a program NPDM needs exactly one snapshot"));
        }
        programs.push(pr);
    }

    let mut snaps: Vec<SnapshotRow> = Vec::with_capacity(ns as usize);
    let mut snap_npdm = Vec::with_capacity(ns as usize);
    let mut dep_cursor = 0u32;
    let mut prev_key = None;
    for i in 0..ns {
        let s = SnapshotRow::decode(row(2, i))?;
        if s.kind > 4 || s.flags & !3 != 0 {
            return Err(format_err("invalid snapshot fields"));
        }
        if (s.program_index == NO_INDEX && s.kind != SnapshotType::Dlc as u8)
            || (s.program_index != NO_INDEX && s.program_index >= np)
            || (s.flags & SNAP_BUILD_ID != 0) == (s.build_id == [0; 32])
        {
            return Err(format_err("snapshot program or build ID flag is invalid"));
        }
        if s.flags & SNAP_ADDON != 0
            && (s.kind != SnapshotType::Dlc as u8
                || s.program_index != NO_INDEX
                || is_zero(&s.content_id[..8])
                || !is_zero(&s.content_id[8..]))
        {
            return Err(format_err("add-on title ID needs an unassociated DLC"));
        }
        if !p.str_ok(s.display_version, MAX_DISPLAY_VERSION, false) {
            return Err(format_err("invalid display version"));
        }
        if s.first_dependency != dep_cursor || s.dependency_count > nd - dep_cursor {
            return Err(format_err("snapshot dependency range is invalid"));
        }
        dep_cursor += s.dependency_count;
        let order_program = if s.program_index == NO_INDEX {
            np
        } else {
            s.program_index
        };
        let key = (
            owner[i as usize],
            order_program,
            s.kind,
            s.version,
            s.content_id,
            s.build_id,
        );
        if prev_key.is_some_and(|prev| prev >= key) {
            return Err(format_err("snapshots are not sorted"));
        }
        prev_key = Some(key);
        if s.identity == [0; 32] {
            return Err(format_err("zero snapshot identity"));
        }
        snap_npdm.push(if s.program_index == NO_INDEX {
            NO_INDEX
        } else {
            programs[s.program_index as usize].npdm
        });
        snaps.push(s);
    }
    if dep_cursor != nd {
        return Err(format_err("snapshot ranges do not cover the dependencies"));
    }

    for (ai, a) in apps.iter().enumerate() {
        let ai = ai as u32;
        if a.program_count != 0
            && programs[a.first_program as usize..(a.first_program + a.program_count) as usize]
                .iter()
                .any(|pr| pr.app_index != ai)
        {
            return Err(format_err("program outside its application range"));
        }
        let (mut has_base, mut has_dlc, mut saw_unassociated) = (false, false, false);
        let mut prev_program = None;
        for s in &snaps[a.first_snapshot as usize..(a.first_snapshot + a.snapshot_count) as usize] {
            has_base |= s.kind == SnapshotType::Base as u8;
            has_dlc |= s.kind == SnapshotType::Dlc as u8;
            if s.program_index == NO_INDEX {
                saw_unassociated = true;
                continue;
            }
            if saw_unassociated
                || s.program_index < a.first_program
                || s.program_index >= a.first_program.wrapping_add(a.program_count)
                || prev_program.is_some_and(|prev| s.program_index < prev)
            {
                return Err(format_err("snapshot, program and application disagree"));
            }
            prev_program = Some(s.program_index);
        }
        if (a.flags & APP_HAS_BASE != 0) != has_base || (a.flags & APP_HAS_DLC != 0) != has_dlc {
            return Err(format_err("application flags disagree with its snapshots"));
        }
        let has_metadata = a.title.off != NO_INDEX
            || a.publisher.off != NO_INDEX
            || a.icon != NO_INDEX
            || a.nacp != NO_INDEX
            || a.localized_count != 0
            || a.opaque_count != 0;
        if a.metadata_snapshot != NO_INDEX {
            let ms = a.metadata_snapshot;
            if ms < a.first_snapshot
                || ms >= a.first_snapshot + a.snapshot_count
                || snaps[ms as usize].kind == SnapshotType::Dlc as u8
                || !has_metadata
            {
                return Err(format_err("metadata snapshot is not eligible"));
            }
        } else if has_metadata {
            return Err(format_err("display metadata without a metadata snapshot"));
        }
    }
    let mut seen = vec![false; ns as usize];
    for (pi, pr) in programs.iter().enumerate() {
        if pr.first_snapshot >= ns
            || pr.snapshot_count == 0
            || pr.snapshot_count > ns - pr.first_snapshot
        {
            return Err(format_err("program snapshot range is invalid"));
        }
        for si in pr.first_snapshot..pr.first_snapshot + pr.snapshot_count {
            if snaps[si as usize].program_index != pi as u32 || seen[si as usize] {
                return Err(format_err("program snapshot range is not exact"));
            }
            seen[si as usize] = true;
        }
    }
    if snaps
        .iter()
        .zip(&seen)
        .any(|(s, &seen)| (s.program_index != NO_INDEX) != seen)
    {
        return Err(format_err("snapshot outside its program range"));
    }

    let mut localized = Vec::with_capacity(nl as usize);
    let mut prev: Option<(u32, &[u8])> = None;
    for i in 0..nl {
        let l = LocalizedRow::decode(row(3, i))?;
        p.localized(&l)?;
        let lang = p.text(l.language);
        let o = localized_owner[i as usize];
        if prev.is_some_and(|(po, pl)| po == o && pl >= lang) {
            return Err(format_err("localized languages are duplicate or unsorted"));
        }
        prev = Some((o, lang));
        localized.push(l);
    }

    let mut deps = Vec::with_capacity(nd as usize);
    for i in 0..nd {
        let d = DependencyRow::decode(row(4, i))?;
        if !(1..=3).contains(&d.kind) || d.target == [0; 32] {
            return Err(format_err("invalid dependency"));
        }
        deps.push(d);
    }

    let mut exts: Vec<ExtensionRow> = Vec::with_capacity(ne as usize);
    let mut snap_firmware = vec![None; ns as usize];
    let mut history = Vec::new();
    history.resize_with(ns as usize, || None);
    let mut resources = Vec::new();
    let mut ext_cursor = h.string_offset + h.string_size;
    for i in 0..ne {
        let e = ExtensionRow::decode(row(5, i))?;
        let owner_ok = match e.owner_kind {
            0 => e.owner_index == NO_INDEX,
            1 => e.owner_index < na,
            2 => e.owner_index < np,
            3 => e.owner_index < ns,
            _ => false,
        };
        if e.flags & !1 != 0 || !owner_ok {
            return Err(format_err("invalid extension descriptor"));
        }
        if let Some(prev) = exts.last()
            && (prev.ty, prev.owner_kind, prev.owner_index) >= (e.ty, e.owner_kind, e.owner_index)
        {
            return Err(format_err("extensions are duplicate or unsorted"));
        }
        let at = ext_cursor.next_multiple_of(8);
        if at > size || !is_zero(&c[ext_cursor as usize..at as usize]) {
            return Err(format_err("extension padding is invalid"));
        }
        if e.data_offset != at || !range_ok(e.data_offset, e.data_size, size) {
            return Err(format_err("extension payload range is invalid"));
        }
        let payload = &c[at as usize..(at + e.data_size) as usize];
        match e.ty {
            EXT_NATIVE_METADATA => {
                let app = check_app_ext(&e, payload, b"NXNM", 16)?;
                let a = &apps[app as usize];
                let count = rd32(payload, 8);
                if count == 0
                    || count > a.snapshot_count
                    || e.data_size != 16 + u64::from(count) * 16
                {
                    return Err(format_err("invalid native metadata header"));
                }
                let mut prev = None;
                for r in payload[16..].chunks(16) {
                    let (si, npdm, fw, flags) = (rd32(r, 0), rd32(r, 4), rd32(r, 8), rd32(r, 12));
                    if si >= ns
                        || owner[si as usize] != app
                        || prev.is_some_and(|prev| si <= prev)
                        || flags & !1 != 0
                        || (flags & 1 == 0 && fw != 0)
                        || (npdm == NO_INDEX && flags & 1 == 0)
                    {
                        return Err(format_err("invalid native metadata row"));
                    }
                    let s = &snaps[si as usize];
                    if npdm != NO_INDEX
                        && (s.program_index == NO_INDEX
                            || programs[s.program_index as usize].npdm != NO_INDEX)
                    {
                        return Err(format_err("ambiguous or unassociated snapshot NPDM"));
                    }
                    p.media_use(npdm, MASK_NPDM)?;
                    if npdm != NO_INDEX {
                        snap_npdm[si as usize] = npdm;
                    }
                    if flags & 1 != 0 {
                        snap_firmware[si as usize] = Some(fw);
                    }
                    prev = Some(si);
                }
            }
            EXT_HISTORY => {
                let app = check_app_ext(&e, payload, b"NXSM", 24)?;
                parse_history(&mut p, payload, &apps[app as usize], &mut history)?;
            }
            EXT_SOURCE_RESOURCES => {
                let app = check_app_ext(&e, payload, b"NXSR", 16)?;
                let count = rd32(payload, 8);
                if count == 0
                    || count as usize > MAX_SOURCE_RESOURCES
                    || e.data_size != 16 + u64::from(count) * 8
                    || resources.len() + count as usize > MAX_SOURCE_RESOURCES
                {
                    return Err(format_err("invalid source resource table"));
                }
                let mut prev = None;
                for r in payload[16..].chunks(8) {
                    let key = (rd32(r, 0), rd32(r, 4));
                    if key.0 > 1 || prev.is_some_and(|prev| prev >= key) {
                        return Err(format_err("invalid or unsorted source resource"));
                    }
                    resources.push((app, key.0, key.1));
                    prev = Some(key);
                }
            }
            0x0001_0001..=0x0001_0003 | EXT_RECIPES | EXT_EXTRA_FILES => {}
            _ if e.flags & 1 != 0 => {
                return Err(NxarError::Unsupported(format!(
                    "unknown required extension {:#010x}",
                    e.ty
                )));
            }
            _ => {}
        }
        if e.ty == EXT_RECIPES && e.flags != 0 {
            return Err(format_err("rebuild recipes must be an optional extension"));
        }
        if e.ty == EXT_EXTRA_FILES && e.flags != 0 {
            return Err(format_err("extra files must be an optional extension"));
        }
        ext_cursor = e.data_offset + e.data_size;
        exts.push(e);
    }
    if (minor == 3) == resources.is_empty() {
        return Err(format_err(
            "header version disagrees with the source resources",
        ));
    }
    if ext_cursor != size {
        return Err(format_err("Catalog has trailing bytes"));
    }
    Ok(Catalog {
        string_offset: h.string_offset,
        apps,
        programs,
        snaps,
        localized,
        deps,
        exts,
        owner,
        snap_npdm,
        history,
        snap_firmware,
        resources,
        media_mask: p.media_mask,
        media_uses: p.media_uses,
    })
}

/// Checks the common shape of a required application-owned extension and
/// returns its application index.
fn check_app_ext(
    e: &ExtensionRow,
    payload: &[u8],
    magic: &[u8; 4],
    header: u16,
) -> NxarResult<u32> {
    if e.owner_kind != 1
        || e.flags != 1
        || payload.len() < usize::from(header)
        || &payload[..4] != magic
        || rd16(payload, 4) != 1
        || rd16(payload, 6) != header
        || rd32(payload, usize::from(header) - 4) != 0
    {
        return Err(format_err(format!(
            "invalid {} extension header",
            String::from_utf8_lossy(magic)
        )));
    }
    Ok(e.owner_index)
}

/// Snapshot Metadata History (`NXSM`): display metadata of snapshots other
/// than the application's metadata snapshot.
fn parse_history(
    p: &mut CatalogParser<'_>,
    payload: &[u8],
    app: &AppRow,
    history: &mut [Option<HistoryRow>],
) -> NxarResult<()> {
    let (records, locales, opaque) = (rd32(payload, 8), rd32(payload, 12), rd32(payload, 16));
    let expected = 24 + u64::from(records) * 48 + u64::from(locales) * 24 + u64::from(opaque) * 4;
    if records == 0
        || app.metadata_snapshot == NO_INDEX
        || app.snapshot_count < 2
        || records > app.snapshot_count - 1
        || locales > MAX_LOCALIZED
        || expected != payload.len() as u64
    {
        return Err(format_err("metadata history counts or size are invalid"));
    }
    let locale_base = 24 + records as usize * 48;
    let opaque_base = locale_base + locales as usize * 24;
    let (mut locale_cursor, mut opaque_cursor) = (0u32, 0u32);
    let mut prev = None;
    for r in payload[24..locale_base].chunks(48) {
        let si = rd32(r, 0);
        let title = StrRef {
            off: rd32(r, 4),
            len: rd32(r, 8),
        };
        let publisher = StrRef {
            off: rd32(r, 12),
            len: rd32(r, 16),
        };
        let (icon, nacp) = (rd32(r, 20), rd32(r, 24));
        let (first_local, local_count) = (rd32(r, 28), rd32(r, 32));
        let (first_opaque, opaque_count) = (rd32(r, 36), rd32(r, 40));
        if rd32(r, 44) != 0
            || si < app.first_snapshot
            || si >= app.first_snapshot + app.snapshot_count
            || si == app.metadata_snapshot
            || prev.is_some_and(|prev| si <= prev)
            || !p.str_ok(title, MAX_STRING, false)
            || !p.str_ok(publisher, MAX_STRING, false)
            || first_local != locale_cursor
            || local_count > locales - locale_cursor
            || first_opaque != opaque_cursor
            || opaque_count > opaque - opaque_cursor
            || (title.off == NO_INDEX
                && publisher.off == NO_INDEX
                && icon == NO_INDEX
                && nacp == NO_INDEX
                && local_count == 0
                && opaque_count == 0)
        {
            return Err(format_err("invalid metadata history row"));
        }
        prev = Some(si);
        locale_cursor += local_count;
        opaque_cursor += opaque_count;
        p.media_use(icon, MASK_ICON)?;
        p.media_use(nacp, MASK_NACP)?;
        let mut localized: Vec<LocalizedRow> = Vec::with_capacity(local_count as usize);
        for li in first_local..first_local + local_count {
            let at = locale_base + li as usize * 24;
            let l = LocalizedRow::decode(&payload[at..at + 24])?;
            p.localized(&l)?;
            if localized
                .last()
                .is_some_and(|prev| p.text(prev.language) >= p.text(l.language))
            {
                return Err(format_err("history languages are duplicate or unsorted"));
            }
            localized.push(l);
        }
        for oi in first_opaque..first_opaque + opaque_count {
            p.media_use(rd32(payload, opaque_base + oi as usize * 4), MASK_OPAQUE)?;
        }
        history[si as usize] = Some(HistoryRow {
            title,
            publisher,
            icon,
            nacp,
            localized,
        });
    }
    if locale_cursor != locales || opaque_cursor != opaque {
        return Err(format_err(
            "metadata history ranges do not cover their arrays",
        ));
    }
    Ok(())
}

struct Manifest {
    pool: Vec<u8>,
    dirs: Vec<DirRow>,
    entries: Vec<Entry>,
    files: Vec<FileRow>,
    refs: Vec<u32>,
}

fn parse_manifest(m: &[u8], size: u64) -> NxarResult<Manifest> {
    let h = ManifestHeader::decode(m)?;
    if h.total_size != size {
        return Err(format_err("Manifest total size disagrees with the header"));
    }
    let [nd, nf, ne, nr] = h.counts;
    if nd == 0
        || nd > MAX_DIRECTORIES
        || nf > MAX_FILES
        || ne > MAX_ENTRIES
        || h.pool_size > MAX_PATH_POOL
    {
        return Err(NxarError::Limit(
            "Manifest count outside the spec limits".into(),
        ));
    }
    let mut cursor = MANIFEST_HEADER;
    for (i, (width, align)) in MANIFEST_TABLES.iter().enumerate() {
        let count = u64::from(h.counts[i]);
        if count == 0 {
            if h.offsets[i] != 0 {
                return Err(format_err("empty Manifest table has an offset"));
            }
            continue;
        }
        let at = cursor.next_multiple_of(*align);
        if at > size || !is_zero(&m[cursor as usize..at as usize]) {
            return Err(format_err("Manifest table padding is invalid"));
        }
        if h.offsets[i] != at || count > (size - at) / width {
            return Err(format_err("Manifest table offset or size is invalid"));
        }
        cursor = at + count * width;
    }
    let at = cursor.next_multiple_of(8);
    if at > size || !is_zero(&m[cursor as usize..at as usize]) {
        return Err(format_err("path pool padding is invalid"));
    }
    if h.pool_offset != at || h.pool_offset.checked_add(h.pool_size) != Some(size) {
        return Err(format_err("path pool must end the Manifest"));
    }
    let pool = &m[at as usize..];
    let row = |table: usize, i: u32| {
        let at = (h.offsets[table] + u64::from(i) * MANIFEST_TABLES[table].0) as usize;
        &m[at..at + MANIFEST_TABLES[table].0 as usize]
    };

    let mut dirs = Vec::with_capacity(nd as usize);
    let mut entries = Vec::with_capacity(ne as usize);
    for i in 0..nd {
        let d = DirRow::decode(row(0, i))?;
        if d.first != entries.len() as u32 || d.count > ne - d.first {
            return Err(format_err("directory entry range is invalid"));
        }
        let mut prev: Option<&[u8]> = None;
        for j in d.first..d.first + d.count {
            let e = EntryRow::decode(row(2, j))?;
            if !(KIND_DIR..=KIND_FILE).contains(&e.kind) || e.name_len == 0 || e.name_len > MAX_NAME
            {
                return Err(format_err("invalid directory entry"));
            }
            let start = e
                .name_offset
                .checked_sub(h.pool_offset)
                .filter(|&s| range_ok(s, u64::from(e.name_len), h.pool_size))
                .ok_or_else(|| format_err("entry name outside the path pool"))?;
            let name = &pool[start as usize..start as usize + e.name_len as usize];
            if !std::str::from_utf8(name).is_ok_and(is_safe_dirent_name) {
                return Err(format_err("unsafe or invalid path component"));
            }
            if prev.is_some_and(|p| p >= name) {
                return Err(format_err("directory entries are duplicate or unsorted"));
            }
            prev = Some(name);
            if (e.kind == KIND_DIR && e.target >= nd) || (e.kind == KIND_FILE && e.target >= nf) {
                return Err(format_err("directory entry target out of range"));
            }
            entries.push(Entry {
                name: start as u32,
                name_len: e.name_len,
                target: e.target,
                kind: e.kind,
            });
        }
        dirs.push(d);
    }
    if entries.len() as u32 != ne {
        return Err(format_err("directories do not cover the entry table"));
    }

    let mut files = Vec::with_capacity(nf as usize);
    let mut ref_cursor = 0u32;
    for i in 0..nf {
        let f = FileRow::decode(row(1, i))?;
        if f.size > i64::MAX as u64 || !(16..=20).contains(&f.chunk_log2) {
            return Err(format_err("invalid file record"));
        }
        if u64::from(f.block_count) != f.size.div_ceil(1 << f.chunk_log2)
            || f.first_ref != ref_cursor
            || f.block_count > nr - ref_cursor
        {
            return Err(format_err("file block-reference range is invalid"));
        }
        ref_cursor += f.block_count;
        files.push(f);
    }
    if ref_cursor != nr {
        return Err(format_err("files do not cover the block-reference table"));
    }
    let refs = (0..nr).map(|i| rd32(row(3, i), 0)).collect();
    Ok(Manifest {
        pool: pool.to_vec(),
        dirs,
        entries,
        files,
        refs,
    })
}

fn validate_media(
    file: &File,
    offset: u64,
    size: u64,
    h: &MediaHeader,
    cat: &Catalog,
) -> NxarResult<Vec<MediaRow>> {
    let table = read_region(file, offset + MEDIA_HEADER, u64::from(h.count) * MEDIA_ROW)?;
    let mut rows = Vec::with_capacity(h.count as usize);
    let mut cursor = u64::from(h.payload_offset);
    for (i, r) in table.chunks(MEDIA_ROW as usize).enumerate() {
        let m = MediaRow::decode(r)?;
        let at = cursor.next_multiple_of(16);
        if at > size {
            return Err(format_err("media payload alignment exceeds the region"));
        }
        zero_gap(file, offset + cursor, at - cursor)?;
        if !(MEDIA_PNG..=MEDIA_OPAQUE).contains(&m.kind)
            || m.size == 0
            || m.size > MAX_MEDIA_PAYLOAD
            || m.offset != at
            || !range_ok(m.offset, m.size, size)
        {
            return Err(format_err("invalid media record"));
        }
        let uses = cat.media_uses[i];
        if uses == 0 || cat.media_mask[i] & (1 << m.kind) == 0 {
            return Err(format_err(
                "media record is unreferenced or has the wrong type",
            ));
        }
        if m.kind > MEDIA_JPEG && uses != 1 {
            return Err(format_err(
                "a non-icon media record needs exactly one owner",
            ));
        }
        cursor = m.offset + m.size;
        rows.push(m);
    }
    if cursor != size {
        return Err(format_err("Media region has trailing bytes"));
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use std::io::{Seek, SeekFrom, Write};

    use super::*;
    use crate::nintendo::nxar::write::tests::sample;

    fn sample_bytes() -> Vec<u8> {
        let (mut f, _) = sample();
        let mut b = Vec::new();
        f.seek(SeekFrom::Start(0)).unwrap();
        f.read_to_end(&mut b).unwrap();
        b
    }

    fn open_bytes(b: &[u8]) -> NxarResult<NxReader> {
        let mut f = tempfile::tempfile().unwrap();
        f.write_all(b).unwrap();
        NxReader::open(f)
    }

    fn header(b: &[u8]) -> Header {
        Header::decode(&b[..HEADER_SIZE]).unwrap()
    }

    /// Applies `edit` to the archive bytes, then recomputes the Catalog and
    /// Manifest digests and rewrites both header slots, so only the edited
    /// rule can fail.
    fn reseal(b: &mut [u8], edit: impl FnOnce(&mut Header, &mut [u8])) {
        let mut h = header(b);
        edit(&mut h, b);
        let range = |off: u64, len: u64| off as usize..(off + len) as usize;
        h.catalog_sha256 = Sha256::digest(&b[range(h.catalog_offset, h.catalog_size)]).into();
        h.manifest_sha256 = Sha256::digest(&b[range(h.manifest_offset, h.manifest_size)]).into();
        let slot = h.encode();
        b[..HEADER_SIZE].copy_from_slice(&slot);
        b[PAGE_SIZE as usize..PAGE_SIZE as usize + HEADER_SIZE].copy_from_slice(&slot);
    }

    fn manifest_at(b: &[u8]) -> (usize, ManifestHeader) {
        let at = header(b).manifest_offset as usize;
        (at, ManifestHeader::decode(&b[at..]).unwrap())
    }

    #[test]
    fn falls_back_to_the_other_slot_and_rejects_two_bad_slots() {
        let mut b = sample_bytes();
        b[100] ^= 1;
        assert!(open_bytes(&b).is_ok());
        b[PAGE_SIZE as usize + 100] ^= 1;
        assert!(matches!(open_bytes(&b), Err(NxarError::Integrity(_))));
    }

    #[test]
    fn ignores_bytes_past_the_archive_size() {
        let mut b = sample_bytes();
        b.extend_from_slice(&[0xee; 100]);
        assert!(open_bytes(&b).is_ok());
    }

    #[test]
    fn rejects_a_flipped_catalog_byte() {
        let mut b = sample_bytes();
        let h = header(&b);
        b[(h.catalog_offset + 200) as usize] ^= 1;
        assert!(matches!(open_bytes(&b), Err(NxarError::Integrity(_))));
    }

    #[test]
    fn rejects_unsorted_entries() {
        let mut b = sample_bytes();
        reseal(&mut b, |_, b| {
            let (at, m) = manifest_at(b);
            // The first snapshot root is directory 0: `exefs` then `romfs`.
            let e = at + m.offsets[2] as usize;
            let (first, second) = b[e..e + 48].split_at_mut(24);
            first.swap_with_slice(second);
        });
        let err = open_bytes(&b).err().unwrap();
        assert!(err.to_string().contains("unsorted"), "{err}");
    }

    #[test]
    fn rejects_nonzero_reserved_bytes() {
        let mut b = sample_bytes();
        reseal(&mut b, |_, b| {
            let (at, m) = manifest_at(b);
            b[at + m.offsets[1] as usize + 60] = 1;
        });
        assert!(matches!(open_bytes(&b), Err(NxarError::Format(_))));
    }

    #[test]
    fn rejects_oversized_counts_before_allocating() {
        let mut b = sample_bytes();
        reseal(&mut b, |h, b| {
            wr32(b, h.catalog_offset as usize + 28, u32::MAX)
        });
        assert!(matches!(open_bytes(&b), Err(NxarError::Limit(_))));

        let mut b = sample_bytes();
        reseal(&mut b, |_, b| {
            let (at, _) = manifest_at(b);
            wr32(b, at + 16, u32::MAX);
        });
        assert!(matches!(open_bytes(&b), Err(NxarError::Limit(_))));

        let mut b = sample_bytes();
        reseal(&mut b, |h, _| h.block_count = u64::MAX);
        assert!(matches!(open_bytes(&b), Err(NxarError::Format(_))));
    }

    #[test]
    fn rejects_a_version_that_disagrees_with_source_resources() {
        let mut b = sample_bytes();
        reseal(&mut b, |h, _| h.minor = 3);
        assert!(matches!(open_bytes(&b), Err(NxarError::Format(_))));
    }

    /// Absolute offset of the sample's metadata history payload: base row
    /// 0, DLC row 2, then the base's one localized row.
    fn history_at(b: &[u8]) -> usize {
        let at = header(b).catalog_offset as usize;
        let c = CatalogHeader::decode(&b[at..]).unwrap();
        (0..u64::from(c.counts[5]))
            .map(|i| {
                ExtensionRow::decode(&b[at + (c.offsets[5] + i * CATALOG_WIDTHS[5]) as usize..])
                    .unwrap()
            })
            .find(|e| e.ty == EXT_HISTORY)
            .map(|e| at + e.data_offset as usize)
            .unwrap()
    }

    #[test]
    fn rejects_a_malformed_metadata_history() {
        const ROW: usize = 24;
        type Edit = fn(&mut [u8], usize);
        let cases: [(&str, Edit); 6] = [
            // Row for the metadata snapshot itself.
            ("metadata history row", |b, h| wr32(b, h + ROW, 1)),
            ("metadata history row", |b, h| wr32(b, h + ROW + 44, 1)),
            // Rows out of order.
            ("metadata history row", |b, h| wr32(b, h + ROW + 48, 0)),
            ("counts or size", |b, h| wr32(b, h + 8, 3)),
            // The base row takes the application row's NACP: two owners.
            ("exactly one owner", |b, h| {
                let at = header(b).catalog_offset as usize;
                let c = CatalogHeader::decode(&b[at..]).unwrap();
                let app = AppRow::decode(&b[at + c.offsets[0] as usize..]).unwrap();
                wr32(b, h + ROW + 24, app.nacp);
            }),
            ("NXSM extension header", |b, h| b[h] = b'X'),
        ];
        for (want, edit) in cases {
            let mut b = sample_bytes();
            reseal(&mut b, |_, b| {
                let h = history_at(b);
                edit(b, h);
            });
            let err = open_bytes(&b).err().unwrap();
            assert!(matches!(err, NxarError::Format(_)), "{err}");
            assert!(err.to_string().contains(want), "{want}: {err}");
        }
        assert!(open_bytes(&sample_bytes()).is_ok());
    }

    #[test]
    fn rejects_snapshots_over_the_total_path_budget() {
        use crate::nintendo::nxar::write::tests::{ADDON, APP, dir, snapshot};
        use crate::nintendo::nxar::write::{AppSpec, NxWriter};

        // A 180-deep chain of 4096-byte names is just under the
        // per-snapshot budget; five copies exceed the total.
        let name = "x".repeat(MAX_NAME as usize);
        let deep = vec![name.as_str(); 180].join("/");
        let mut w = NxWriter::create(tempfile::tempfile().unwrap(), 3).unwrap();
        w.set_app(AppSpec {
            platform: Platform::Switch1,
            id: APP,
        })
        .unwrap();
        for i in 0..5 {
            let mut dlc = snapshot(None, SnapshotType::Dlc, 0, vec![dir(&deep)]);
            dlc.addon_id = Some(ADDON + i);
            w.add_snapshot(dlc).unwrap();
        }
        let f = w.finish().unwrap();
        assert!(matches!(NxReader::open(f), Err(NxarError::Limit(_))));
    }

    #[test]
    fn file_views_share_one_bounded_block_cache() {
        use crate::nintendo::nxar::write::tests::{APP, add, file, noise, snapshot};
        use crate::nintendo::nxar::write::{AppSpec, NxWriter};

        const BLOCK: usize = 1 << 18;
        let pool: Vec<Vec<u8>> = (0..23).map(|i| noise(BLOCK, i + 1)).collect();
        let mut w = NxWriter::create(tempfile::tempfile().unwrap(), 3).unwrap();
        w.set_app(AppSpec {
            platform: Platform::Switch1,
            id: APP,
        })
        .unwrap();
        // Record r holds pool blocks r..r + 20, so neighbors share 19.
        let entries = (0..4)
            .map(|r| {
                let bytes = pool[r..r + 20].concat();
                file(&format!("f{r}"), add(&mut w, &bytes), bytes.len())
            })
            .collect();
        w.add_snapshot(snapshot(Some(APP), SnapshotType::Base, 0, entries))
            .unwrap();
        let reader = NxReader::open(w.finish().unwrap()).unwrap();
        let refs: Vec<NxFileRef> = reader.tree(0).into_iter().filter_map(|(_, f)| f).collect();
        let views: Vec<_> = (0..64)
            .map(|i| reader.file_storage(refs[i % 4]).unwrap())
            .collect();

        let mut buf = vec![0u8; BLOCK];
        for b in 0..20 {
            for (i, view) in views.iter().enumerate() {
                view.read_exact_at(&mut buf, (b * BLOCK) as u64).unwrap();
                assert!(buf == pool[i % 4 + b], "view {i} block {b}");
            }
        }

        assert_eq!(reader.store.blocks.len(), 23);
        assert!(reader.store.cache.lock().unwrap().len() <= 16);
    }

    #[test]
    fn rejects_a_non_nx_file() {
        assert!(matches!(
            open_bytes(&[0u8; 9000]),
            Err(NxarError::Unsupported(_))
        ));
    }
}
