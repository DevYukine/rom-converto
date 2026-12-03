//! Streaming NX writer. File data is split into chunks, deduplicated by the
//! SHA-256 of each logical chunk (confirmed byte for byte), compressed on
//! the worker pool, and written to the data region in block-ID order while
//! the caller keeps reading its source. [`NxWriter::finish`] lays out the
//! Catalog, Manifest, block index and integrity table after the data and
//! writes both header pages.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::Read;

use sha2::{Digest as _, Sha256};
use zstd::zstd_safe::{CParameter, DParameter};

use super::error::{NxarError, NxarResult, input_err};
use super::format::*;
use super::identity::{IdentityNode, IdentityScope, NodeFile, snapshot_identity};
use super::{
    DependencyKind, ExtOwner, MediaKind, MediaRef, NxFileRef, Platform, ProgramKind, SnapshotId,
    SnapshotMetadata, SnapshotType,
};
use crate::nintendo::nup::{Digest, TreeNode};
use crate::util::pread::{file_read_exact_at, file_write_all_at};
use crate::util::worker_pool::{
    Admission, Budget, Pool, PoolChannelClosed, PoolOutcome, Worker, parallelism,
    zstd_cctx_estimate,
};
use crate::util::{CancelToken, Cancelled, is_safe_dirent_name};

/// Default chunk size (256 KiB), kept for files that do not compress.
const BASE_CHUNK_LOG2: u8 = 18;
/// Chunk size (64 KiB) for files whose first chunk keeps zstd, so a random
/// read decodes less.
const SMALL_CHUNK_LOG2: u8 = 16;

/// Platform and ID of one application. Its display metadata comes from
/// its snapshots: the writer selects the non-DLC snapshot with metadata
/// and the highest version (the later Catalog index on a tie) for the
/// application row and keeps every other snapshot's metadata in the
/// Snapshot Metadata History.
#[derive(Debug, Clone)]
pub struct AppSpec {
    pub platform: Platform,
    pub id: u64,
}

/// One complete snapshot tree and its Catalog fields.
#[derive(Debug, Clone)]
pub struct SnapshotSpec {
    pub app: u64,
    /// Program ID and kind; `None` only for DLC.
    pub program: Option<(u64, ProgramKind)>,
    pub kind: SnapshotType,
    pub version: u32,
    /// Native Content ID, all zero for materialized trees.
    pub content_id: [u8; 16],
    /// Add-on title ID of a DLC without a program or Content ID.
    pub addon_id: Option<u64>,
    /// All zero when unknown.
    pub build_id: [u8; 32],
    pub display_version: Option<String>,
    pub npdm: Option<MediaRef>,
    pub required_firmware: Option<u32>,
    /// Display metadata of this exact snapshot. DLC metadata is kept only
    /// when a non-DLC snapshot of the application has metadata too.
    pub metadata: Option<SnapshotMetadata>,
    pub deps: Vec<(DependencyKind, SnapshotId)>,
    /// Every node except the root; parent directories are implied by paths.
    pub entries: Vec<(TreeNode, Option<NxFileRef>)>,
}

#[derive(Debug, Clone, Copy)]
struct FileRec {
    size: u64,
    chunk_log2: u8,
    sha256: [u8; 32],
    first_ref: usize,
    count: usize,
}

#[derive(Debug)]
enum Node {
    Dir(Dir),
    File(NxFileRef),
}

/// A directory's children, ordered by name bytes.
#[derive(Debug, Default)]
struct Dir(BTreeMap<String, Node>);

struct Snapshot {
    spec: SnapshotSpec,
    root: Dir,
}

struct Resource {
    app: u64,
    kind: u32,
    files: BTreeMap<String, NxFileRef>,
}

struct Media {
    kind: u16,
    bytes: Vec<u8>,
    sha256: [u8; 32],
}

struct BlockJob {
    bytes: Vec<u8>,
    window_log: u32,
    /// Already known not to compress well enough (the first-chunk probe).
    raw: bool,
}

struct Encoded {
    stored: Vec<u8>,
    codec: u8,
    crcs: Vec<u32>,
}

struct Encoder {
    cctx: zstd::bulk::Compressor<'static>,
    scratch: Vec<u8>,
}

impl Worker<BlockJob, Encoded, NxarError> for Encoder {
    fn process(&mut self, job: BlockJob) -> NxarResult<Encoded> {
        let crcs = job
            .bytes
            .chunks(CHECK_SIZE as usize)
            .map(|s| CRC32C.checksum(s))
            .collect();
        if !job.raw {
            self.cctx
                .set_parameter(CParameter::WindowLog(job.window_log))?;
            let n = self
                .cctx
                .compress_to_buffer(&job.bytes, self.scratch.as_mut_slice())?;
            if keeps_frame(n, job.bytes.len()) {
                return Ok(Encoded {
                    stored: self.scratch[..n].to_vec(),
                    codec: CODEC_ZSTD,
                    crcs,
                });
            }
        }
        Ok(Encoded {
            stored: job.bytes,
            codec: CODEC_RAW,
            crcs,
        })
    }
}

/// A frame is kept only when it saves at least 25 % of the block.
fn keeps_frame(frame: usize, logical: usize) -> bool {
    frame < logical && (logical - frame) * 4 >= logical
}

/// The compression pool and the blocks it still owes. Dropping it joins
/// the worker threads, also on error and cancel.
struct Pipeline {
    pool: Option<Pool<BlockJob, Encoded, NxarError>>,
    max_in_flight: usize,
    in_flight: usize,
    ready: HashMap<u64, Encoded>,
}

impl Pipeline {
    fn pool(&self) -> &Pool<BlockJob, Encoded, NxarError> {
        self.pool
            .as_ref()
            .expect("the pool is only taken when the pipeline drops")
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        if let Some(pool) = self.pool.take() {
            pool.shutdown();
        }
    }
}

/// Writes an NX archive into a file opened for reading and writing (blocks
/// are read back to confirm deduplication matches).
///
/// Declare data with [`add_file`](Self::add_file) and
/// [`add_media`](Self::add_media), then describe applications, snapshots,
/// source resources and extensions with the returned references, then call
/// [`finish`](Self::finish). After any error the writer must be dropped.
pub struct NxWriter {
    out: File,
    pipeline: Pipeline,
    blocks: Vec<BlockRow>,
    /// Blocks `0..written` are on disk.
    written: usize,
    data_end: u64,
    checks: Vec<u32>,
    next_check: u64,
    block_map: HashMap<[u8; 32], u32>,
    files: Vec<FileRec>,
    refs: Vec<u32>,
    media: Vec<Media>,
    icon_map: HashMap<(u16, [u8; 32]), u32>,
    apps: BTreeMap<u64, AppSpec>,
    snapshots: Vec<Snapshot>,
    resources: Vec<Resource>,
    extensions: Vec<(u32, ExtOwner, Vec<u8>)>,
    probe: zstd::bulk::Compressor<'static>,
    probe_buf: Vec<u8>,
    dctx: zstd::bulk::Decompressor<'static>,
    readback: Vec<u8>,
    decoded: Vec<u8>,
}

impl NxWriter {
    /// Starts an archive in `out` with zstd at `level`; data begins at
    /// offset 8192.
    ///
    /// # Errors
    ///
    /// Fails when a zstd context cannot be created.
    pub fn create(out: File, level: i32) -> NxarResult<Self> {
        let chunk = 1usize << BASE_CHUNK_LOG2;
        let bound = zstd::zstd_safe::compress_bound(chunk);
        let admission = Budget {
            codec_per_worker: zstd_cctx_estimate(level, chunk) + bound,
            per_job: chunk * 2,
            writer_slot: 0,
            fixed: 0,
        }
        .admit(parallelism(), u64::MAX)
        .unwrap_or(Admission::DEGRADED);
        let mut workers = Vec::with_capacity(admission.workers);
        for _ in 0..admission.workers {
            workers.push(Encoder {
                cctx: zstd::bulk::Compressor::new(level)?,
                scratch: vec![0; bound],
            });
        }
        let mut probe = zstd::bulk::Compressor::new(level)?;
        probe.set_parameter(CParameter::WindowLog(u32::from(BASE_CHUNK_LOG2)))?;
        Ok(Self {
            out,
            pipeline: Pipeline {
                pool: Some(Pool::spawn(workers)),
                max_in_flight: admission.max_in_flight,
                in_flight: 0,
                ready: HashMap::new(),
            },
            blocks: Vec::new(),
            written: 0,
            data_end: DATA_OFFSET,
            checks: Vec::new(),
            next_check: 0,
            block_map: HashMap::new(),
            files: Vec::new(),
            refs: Vec::new(),
            media: Vec::new(),
            icon_map: HashMap::new(),
            apps: BTreeMap::new(),
            snapshots: Vec::new(),
            resources: Vec::new(),
            extensions: Vec::new(),
            probe,
            probe_buf: vec![0; bound],
            dctx: new_dctx()?,
            readback: Vec::new(),
            decoded: Vec::new(),
        })
    }

    /// Stores `size` bytes read from `src` as one file record and returns
    /// it with its digest. The source is read once, front to back.
    ///
    /// # Errors
    ///
    /// Fails on a short or failing read, a compression error, an I/O error
    /// on the output, or with [`NxarError::Cancelled`] once `cancel` fires.
    pub fn add_file(
        &mut self,
        src: &mut dyn Read,
        size: u64,
        cancel: &CancelToken,
    ) -> NxarResult<(NxFileRef, Digest)> {
        let index = u32::try_from(self.files.len())
            .map_err(|_| NxarError::Limit("too many file records".into()))?;
        let first_ref = self.refs.len();
        let mut hasher = Sha256::new();
        let mut chunk_log2 = BASE_CHUNK_LOG2;
        let mut probe = size > 1 << SMALL_CHUNK_LOG2;
        let mut remaining = size;
        while remaining > 0 {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            let n = remaining.min(1 << chunk_log2) as usize;
            let mut buf = vec![0u8; n];
            src.read_exact(&mut buf)?;
            hasher.update(&buf);
            remaining -= n as u64;
            if std::mem::take(&mut probe) {
                let frame = self
                    .probe
                    .compress_to_buffer(&buf, self.probe_buf.as_mut_slice())?;
                if keeps_frame(frame, n) {
                    chunk_log2 = SMALL_CHUNK_LOG2;
                    for piece in buf.chunks(1 << SMALL_CHUNK_LOG2) {
                        let id = self.add_block(piece.to_vec(), chunk_log2, false)?;
                        self.refs.push(id);
                    }
                } else {
                    let id = self.add_block(buf, chunk_log2, true)?;
                    self.refs.push(id);
                }
                continue;
            }
            let id = self.add_block(buf, chunk_log2, false)?;
            self.refs.push(id);
        }
        let sha256: [u8; 32] = hasher.finalize().into();
        self.files.push(FileRec {
            size,
            chunk_log2,
            sha256,
            first_ref,
            count: self.refs.len() - first_ref,
        });
        Ok((NxFileRef(index), Digest { size, sha256 }))
    }

    /// Stores a media payload. Icons must be PNG or JPEG; identical icons
    /// share one record. Records nothing references are dropped in
    /// [`finish`](Self::finish).
    ///
    /// # Errors
    ///
    /// Fails for an empty or over-64-MiB payload or an icon that is neither
    /// PNG nor JPEG.
    pub fn add_media(&mut self, kind: MediaKind, bytes: Vec<u8>) -> NxarResult<MediaRef> {
        if bytes.is_empty() || bytes.len() as u64 > MAX_MEDIA_PAYLOAD {
            return Err(input_err("media payload must be 1 byte to 64 MiB"));
        }
        let kind = match kind {
            MediaKind::Icon if bytes.starts_with(b"\x89PNG\r\n\x1a\n") => MEDIA_PNG,
            MediaKind::Icon if bytes.starts_with(&[0xff, 0xd8, 0xff]) => MEDIA_JPEG,
            MediaKind::Icon => return Err(input_err("icon is neither PNG nor JPEG")),
            MediaKind::Nacp => MEDIA_NACP,
            MediaKind::Npdm => MEDIA_NPDM,
        };
        let sha256: [u8; 32] = Sha256::digest(&bytes).into();
        let index = u32::try_from(self.media.len())
            .map_err(|_| NxarError::Limit("too many media records".into()))?;
        if kind <= MEDIA_JPEG {
            if let Some(&existing) = self.icon_map.get(&(kind, sha256)) {
                return Ok(MediaRef(existing));
            }
            self.icon_map.insert((kind, sha256), index);
        }
        self.media.push(Media {
            kind,
            bytes,
            sha256,
        });
        Ok(MediaRef(index))
    }

    /// Sets (or replaces) the application with `app.id`.
    ///
    /// # Errors
    ///
    /// Fails for application ID zero.
    pub fn set_app(&mut self, app: AppSpec) -> NxarResult<()> {
        if app.id == 0 {
            return Err(input_err("application ID 0 is reserved"));
        }
        self.apps.insert(app.id, app);
        Ok(())
    }

    /// Adds one complete snapshot tree.
    ///
    /// # Errors
    ///
    /// Fails for an inconsistent program/DLC association, an unsafe or
    /// duplicate path, a path through a file, or a file node whose size or
    /// reference does not match its file record.
    pub fn add_snapshot(&mut self, mut s: SnapshotSpec) -> NxarResult<SnapshotId> {
        let id = u32::try_from(self.snapshots.len())
            .ok()
            .filter(|&n| n < MAX_SNAPSHOTS)
            .ok_or_else(|| NxarError::Limit("too many snapshots".into()))?;
        match (s.program, s.kind) {
            (None, SnapshotType::Dlc) => {}
            (None, _) => return Err(input_err("only DLC may omit its program")),
            (Some((0, _)), _) => return Err(input_err("program ID 0 is reserved")),
            (Some(_), _) => {}
        }
        if let Some(addon) = s.addon_id
            && (addon == 0 || s.program.is_some() || s.content_id != [0; 16])
        {
            return Err(input_err(
                "an add-on ID needs a DLC without program or Content ID",
            ));
        }
        if s.npdm.is_some() && s.program.is_none() {
            return Err(input_err("an NPDM needs a program"));
        }
        check_snapshot_strings(s.display_version.as_deref(), s.metadata.as_ref())?;
        let mut root = Dir::default();
        for (node, file) in std::mem::take(&mut s.entries) {
            let leaf = match (node.size, file) {
                (None, None) => None,
                (Some(size), Some(f)) => {
                    let rec = self
                        .files
                        .get(f.0 as usize)
                        .ok_or_else(|| input_err("unknown file reference"))?;
                    if rec.size != size {
                        return Err(input_err(format!(
                            "{}: size {size} differs from its file record",
                            node.path
                        )));
                    }
                    Some(f)
                }
                _ => {
                    return Err(input_err(format!(
                        "{}: a file needs a file reference and a directory none",
                        node.path
                    )));
                }
            };
            insert(&mut root, &node.path, leaf)?;
        }
        self.snapshots.push(Snapshot { spec: s, root });
        Ok(SnapshotId(id))
    }

    /// Adds a source resource of `kind` (0 opaque file set, 1 original
    /// system-update HFS0 as `partition.hfs0`) for application `app`; any
    /// resource makes the archive version 0.3.
    ///
    /// # Errors
    ///
    /// Fails for an unknown kind, an empty set, a directory or nested path,
    /// duplicate names, or a kind 1 set that is not exactly `partition.hfs0`.
    pub fn add_source_resource(
        &mut self,
        app: u64,
        kind: u32,
        entries: Vec<(TreeNode, Option<NxFileRef>)>,
    ) -> NxarResult<()> {
        if kind > 1 || entries.is_empty() || self.resources.len() >= MAX_SOURCE_RESOURCES {
            return Err(input_err(
                "a source resource needs kind 0 or 1 and at least one file",
            ));
        }
        let mut files = BTreeMap::new();
        for (node, file) in entries {
            let (Some(size), Some(f)) = (node.size, file) else {
                return Err(input_err("source resources hold files only"));
            };
            if !valid_name(&node.path)
                || self.files.get(f.0 as usize).map(|r| r.size) != Some(size)
                || files.insert(node.path, f).is_some()
            {
                return Err(input_err(
                    "source resource files need unique flat names and matching records",
                ));
            }
        }
        if kind == 1 && (files.len() != 1 || !files.contains_key("partition.hfs0")) {
            return Err(input_err(
                "a system-update resource is exactly one partition.hfs0",
            ));
        }
        self.resources.push(Resource { app, kind, files });
        Ok(())
    }

    /// Adds an optional (flags 0) Catalog extension such as rebuild recipes
    /// (`0x00010006`). The required extensions this writer derives itself
    /// cannot be added here.
    ///
    /// # Errors
    ///
    /// Fails for an extension type the writer owns.
    pub fn add_extension(&mut self, ty: u32, owner: ExtOwner, payload: Vec<u8>) -> NxarResult<()> {
        if matches!(
            ty,
            EXT_HISTORY | EXT_NATIVE_METADATA | EXT_SOURCE_RESOURCES | EXT_EXTRA_FILES
        ) {
            return Err(input_err(format!(
                "extension {ty:#010x} is derived by the writer"
            )));
        }
        self.extensions.push((ty, owner, payload));
        Ok(())
    }

    /// Waits for every block, then writes the Media, Catalog, Manifest,
    /// block index and integrity table after the data, both header pages,
    /// and trims the file to the archive size. Returns the output file.
    ///
    /// # Errors
    ///
    /// Fails when an application, snapshot, media reference or extension is
    /// inconsistent (unknown application, duplicate snapshot key or
    /// identity, unresolved dependency, invalid localized entry, wrong or
    /// shared NACP media), when a spec limit is exceeded, or on I/O errors.
    pub fn finish(mut self) -> NxarResult<File> {
        while self.written < self.blocks.len() {
            self.receive()?;
        }
        let NxWriter {
            out,
            pipeline,
            blocks,
            data_end,
            checks,
            files,
            refs,
            media,
            apps,
            snapshots,
            resources,
            extensions,
            ..
        } = self;
        drop(pipeline);
        let mut resolved = resolve(&apps, &snapshots, &resources, &extensions)?;
        plan_media(&mut resolved, &snapshots, &media)?;
        let built = build_manifest(&resolved, &snapshots, &resources, &files, &refs)?;
        let catalog = encode_catalog(&resolved, &built, &snapshots, &resources, extensions)?;
        let media_region = encode_media(&resolved.media_order, &media)?;
        write_tail(
            out,
            Tail {
                blocks: &blocks,
                checks: &checks,
                data_end,
                media: media_region,
                catalog,
                manifest: built.bytes,
                minor: if resources.is_empty() { 2 } else { 3 },
            },
        )
    }

    fn add_block(&mut self, bytes: Vec<u8>, chunk_log2: u8, raw: bool) -> NxarResult<u32> {
        let sha: [u8; 32] = Sha256::digest(&bytes).into();
        if let Some(&id) = self.block_map.get(&sha) {
            if self.block_equals(id, &bytes)? {
                return Ok(id);
            }
            return self.submit(bytes, chunk_log2, raw);
        }
        let id = self.submit(bytes, chunk_log2, raw)?;
        self.block_map.insert(sha, id);
        Ok(id)
    }

    /// Confirms a hash candidate byte for byte against its stored block.
    fn block_equals(&mut self, id: u32, bytes: &[u8]) -> NxarResult<bool> {
        let index = id as usize;
        if self.blocks[index].logical as usize != bytes.len() {
            return Ok(false);
        }
        while self.written <= index {
            self.receive()?;
        }
        let b = self.blocks[index];
        self.readback.resize(b.stored as usize, 0);
        file_read_exact_at(&self.out, &mut self.readback, b.offset)?;
        if b.codec == CODEC_RAW {
            return Ok(self.readback == bytes);
        }
        self.decoded.resize(bytes.len(), 0);
        let n = self
            .dctx
            .decompress_to_buffer(&self.readback, self.decoded.as_mut_slice())?;
        Ok(n == bytes.len() && self.decoded == bytes)
    }

    fn submit(&mut self, bytes: Vec<u8>, chunk_log2: u8, raw: bool) -> NxarResult<u32> {
        let id = u32::try_from(self.blocks.len())
            .map_err(|_| NxarError::Limit("too many blocks".into()))?;
        let first_check = u32::try_from(self.next_check)
            .map_err(|_| NxarError::Limit("too many integrity checks".into()))?;
        let logical = bytes.len() as u32;
        self.blocks.push(BlockRow {
            offset: 0,
            stored: 0,
            logical,
            codec: CODEC_RAW,
            first_check,
        });
        self.next_check += u64::from(logical).div_ceil(CHECK_SIZE);
        // Finished blocks waiting for an earlier ID count too, so a slow
        // block cannot let the reorder buffer grow without bound.
        while self.pipeline.in_flight + self.pipeline.ready.len() >= self.pipeline.max_in_flight {
            self.receive()?;
        }
        self.pipeline.pool().submit(
            u64::from(id),
            BlockJob {
                bytes,
                window_log: u32::from(chunk_log2),
                raw,
            },
        )?;
        self.pipeline.in_flight += 1;
        Ok(id)
    }

    /// Takes one finished block from the pool and writes every block that
    /// is now next in ID order.
    fn receive(&mut self) -> NxarResult<()> {
        let (seq, outcome) = self.pipeline.pool().recv();
        self.pipeline.in_flight -= 1;
        match outcome {
            PoolOutcome::Done(Ok(block)) => {
                self.pipeline.ready.insert(seq, block);
            }
            PoolOutcome::Done(Err(e)) => return Err(e),
            PoolOutcome::Panicked => return Err(PoolChannelClosed.into()),
        }
        while let Some(mut enc) = self.pipeline.ready.remove(&(self.written as u64)) {
            let offset = align16(self.data_end)?;
            let stored = enc.stored.len();
            let row = &mut self.blocks[self.written];
            row.offset = offset;
            row.stored = stored as u32;
            row.codec = enc.codec;
            enc.stored.resize(stored.next_multiple_of(16), 0);
            file_write_all_at(&self.out, &enc.stored, offset)?;
            self.data_end = offset + stored as u64;
            self.checks.extend(enc.crcs);
            self.written += 1;
        }
        Ok(())
    }
}

pub(crate) fn new_dctx() -> NxarResult<zstd::bulk::Decompressor<'static>> {
    let mut dctx = zstd::bulk::Decompressor::new()?;
    dctx.set_parameter(DParameter::WindowLogMax(20))?;
    Ok(dctx)
}

fn align16(v: u64) -> NxarResult<u64> {
    align_up(v, 16).ok_or_else(|| NxarError::Limit("archive offset overflows".into()))
}

fn valid_name(name: &str) -> bool {
    is_safe_dirent_name(name) && name.len() <= MAX_NAME as usize
}

fn insert(root: &mut Dir, path: &str, leaf: Option<NxFileRef>) -> NxarResult<()> {
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() > MAX_DEPTH || !parts.iter().all(|p| valid_name(p)) {
        return Err(input_err(format!("unsafe or too deep tree path {path:?}")));
    }
    let (last, parents) = parts.split_last().expect("split yields at least one part");
    let mut dir = root;
    for part in parents {
        dir = match dir
            .0
            .entry((*part).to_owned())
            .or_insert_with(|| Node::Dir(Dir::default()))
        {
            Node::Dir(d) => d,
            Node::File(_) => return Err(input_err(format!("{path:?} passes through a file"))),
        };
    }
    match (dir.0.get(*last), leaf) {
        (None, Some(f)) => {
            dir.0.insert((*last).to_owned(), Node::File(f));
        }
        (None, None) => {
            dir.0.insert((*last).to_owned(), Node::Dir(Dir::default()));
        }
        (Some(Node::Dir(_)), None) => {}
        _ => return Err(input_err(format!("duplicate tree path {path:?}"))),
    }
    Ok(())
}

fn stored_content_id(s: &SnapshotSpec) -> [u8; 16] {
    match s.addon_id {
        Some(addon) => {
            let mut id = [0u8; 16];
            id[..8].copy_from_slice(&addon.to_le_bytes());
            id
        }
        None => s.content_id,
    }
}

struct AppPlan {
    first_program: u32,
    program_count: u32,
    first_snapshot: u32,
    snapshot_count: u32,
    flags: u8,
    metadata_snapshot: u32,
}

struct ProgramPlan {
    id: u64,
    app: u32,
    kind: ProgramKind,
    first_snapshot: u32,
    snapshot_count: u32,
}

/// Catalog order and cross-references, before the trees are laid out.
struct Resolved<'a> {
    apps: Vec<&'a AppSpec>,
    app_plans: Vec<AppPlan>,
    programs: Vec<ProgramPlan>,
    /// Catalog index to writer snapshot index.
    order: Vec<usize>,
    /// Writer snapshot index to Catalog index.
    catalog_index: Vec<u32>,
    /// Program table index per Catalog snapshot, or `NO_INDEX`.
    program_of: Vec<u32>,
    /// Application index per Catalog snapshot.
    app_of: Vec<u32>,
    /// Display metadata written per Catalog snapshot: the application row
    /// for the metadata snapshot, the history for every other.
    metadata: Vec<Option<&'a SnapshotMetadata>>,
    app_index: HashMap<u64, u32>,
    /// Final Media index per writer media index, or `NO_INDEX` when dropped.
    media_index: Vec<u32>,
    /// Writer media indexes in final record order.
    media_order: Vec<usize>,
}

fn resolve<'a>(
    apps: &'a BTreeMap<u64, AppSpec>,
    snapshots: &'a [Snapshot],
    resources: &[Resource],
    extensions: &[(u32, ExtOwner, Vec<u8>)],
) -> NxarResult<Resolved<'a>> {
    if snapshots.is_empty() {
        return Err(input_err("an archive needs at least one snapshot"));
    }
    let mut sorted: Vec<&AppSpec> = apps.values().collect();
    sorted.sort_by_key(|a| (a.platform as u8, a.id));
    if sorted.len() > MAX_APPS as usize {
        return Err(NxarError::Limit("too many applications".into()));
    }
    let app_index: HashMap<u64, u32> = sorted
        .iter()
        .enumerate()
        .map(|(i, a)| (a.id, i as u32))
        .collect();
    let mut by_app: HashMap<u64, Vec<usize>> = HashMap::new();
    for (i, s) in snapshots.iter().enumerate() {
        if !app_index.contains_key(&s.spec.app) {
            return Err(input_err(format!(
                "snapshot names unknown application {:016x}",
                s.spec.app
            )));
        }
        by_app.entry(s.spec.app).or_default().push(i);
    }
    let unknown_owner = resources.iter().any(|r| !app_index.contains_key(&r.app))
        || extensions
            .iter()
            .any(|(_, o, _)| matches!(o, ExtOwner::App(a) if !app_index.contains_key(a)));
    if unknown_owner {
        return Err(input_err(
            "source resource or extension names an unknown application",
        ));
    }

    let mut r = Resolved {
        apps: Vec::new(),
        app_plans: Vec::new(),
        programs: Vec::new(),
        order: Vec::with_capacity(snapshots.len()),
        catalog_index: vec![0; snapshots.len()],
        program_of: Vec::with_capacity(snapshots.len()),
        app_of: Vec::with_capacity(snapshots.len()),
        metadata: Vec::with_capacity(snapshots.len()),
        app_index,
        media_index: Vec::new(),
        media_order: Vec::new(),
    };
    for (ai, app) in sorted.iter().enumerate() {
        let mut mine = by_app
            .remove(&app.id)
            .ok_or_else(|| input_err(format!("application {:016x} has no snapshots", app.id)))?;
        let mut kinds: BTreeMap<u64, ProgramKind> = BTreeMap::new();
        for &i in &mine {
            if let Some((id, kind)) = snapshots[i].spec.program
                && *kinds.entry(id).or_insert(kind) != kind
            {
                return Err(input_err(format!(
                    "program {id:016x} has two different kinds"
                )));
            }
        }
        let ids: Vec<u64> = kinds.keys().copied().collect();
        let key = |i: usize| {
            let s = &snapshots[i].spec;
            let program = s
                .program
                .map_or(ids.len(), |(id, _)| ids.partition_point(|&p| p < id));
            (
                program,
                s.kind as u8,
                s.version,
                stored_content_id(s),
                s.build_id,
            )
        };
        mine.sort_by_key(|&i| key(i));
        if mine.windows(2).any(|w| key(w[0]) == key(w[1])) {
            return Err(input_err(format!(
                "two snapshots of application {:016x} share type, version, content ID and build ID",
                app.id
            )));
        }
        let first_program = r.programs.len() as u32;
        let first_snapshot = r.order.len() as u32;
        for (pos, (&id, &kind)) in kinds.iter().enumerate() {
            let start = mine.partition_point(|&i| key(i).0 < pos);
            let end = mine.partition_point(|&i| key(i).0 <= pos);
            r.programs.push(ProgramPlan {
                id,
                app: ai as u32,
                kind,
                first_snapshot: first_snapshot + start as u32,
                snapshot_count: (end - start) as u32,
            });
        }
        let mut flags = 0;
        let mut metadata = None;
        for (k, &i) in mine.iter().enumerate() {
            let s = &snapshots[i].spec;
            let catalog = first_snapshot + k as u32;
            r.catalog_index[i] = catalog;
            r.program_of.push(match s.program {
                Some((id, _)) => first_program + ids.partition_point(|&p| p < id) as u32,
                None => NO_INDEX,
            });
            r.app_of.push(ai as u32);
            match s.kind {
                SnapshotType::Base => flags |= APP_HAS_BASE,
                SnapshotType::Dlc => flags |= APP_HAS_DLC,
                _ => {}
            }
            let meta = s.metadata.as_ref().filter(|m| !m.is_empty());
            // Highest version wins; a later Catalog index wins a tie.
            if s.kind != SnapshotType::Dlc
                && meta.is_some()
                && metadata.is_none_or(|(v, _)| s.version >= v)
            {
                metadata = Some((s.version, catalog));
            }
            r.metadata.push(meta);
        }
        let metadata_snapshot = metadata.map_or(NO_INDEX, |(_, catalog)| catalog);
        // History rows exist only beside a metadata snapshot, so DLC
        // metadata alone is not stored.
        if metadata.is_none() {
            r.metadata[first_snapshot as usize..].fill(None);
        }
        r.order.extend_from_slice(&mine);
        r.app_plans.push(AppPlan {
            first_program: if kinds.is_empty() {
                NO_INDEX
            } else {
                first_program
            },
            program_count: kinds.len() as u32,
            first_snapshot,
            snapshot_count: mine.len() as u32,
            flags,
            metadata_snapshot,
        });
        r.apps.push(app);
    }
    if r.programs.len() > MAX_PROGRAMS as usize {
        return Err(NxarError::Limit("too many programs".into()));
    }
    Ok(r)
}

/// Assigns final Media indexes to referenced records and checks each
/// reference's type. Icons may be shared; every other record is owned by
/// exactly one reference.
fn plan_media(r: &mut Resolved<'_>, snapshots: &[Snapshot], media: &[Media]) -> NxarResult<()> {
    let mut uses = vec![0u32; media.len()];
    let mut take = |m: Option<MediaRef>, icon: bool, kind: u16| -> NxarResult<()> {
        let Some(MediaRef(i)) = m else {
            return Ok(());
        };
        let rec = media
            .get(i as usize)
            .ok_or_else(|| input_err("unknown media reference"))?;
        let fits = if icon {
            rec.kind <= MEDIA_JPEG
        } else {
            rec.kind == kind
        };
        uses[i as usize] += 1;
        if !fits || (!icon && uses[i as usize] > 1) {
            return Err(input_err(
                "media record used with the wrong type or by two owners",
            ));
        }
        Ok(())
    };
    for m in r.metadata.iter().flatten() {
        take(m.icon, true, 0)?;
        take(m.nacp, false, MEDIA_NACP)?;
        for (_, _, icon) in &m.localized {
            take(*icon, true, 0)?;
        }
    }
    for s in snapshots {
        take(s.spec.npdm, false, MEDIA_NPDM)?;
    }
    r.media_index = vec![NO_INDEX; media.len()];
    for (i, n) in uses.iter().enumerate() {
        if *n > 0 {
            r.media_index[i] = r.media_order.len() as u32;
            r.media_order.push(i);
        }
    }
    if r.media_order.len() > MAX_MEDIA as usize {
        return Err(NxarError::Limit("too many media records".into()));
    }
    Ok(())
}

struct Built {
    bytes: Vec<u8>,
    /// Root directory per Catalog snapshot.
    roots: Vec<u32>,
    identities: Vec<[u8; 32]>,
    logical_sizes: Vec<u64>,
    /// Root directory per writer resource.
    resource_roots: Vec<u32>,
}

#[derive(Default)]
struct ManifestBuilder<'a> {
    dirs: Vec<DirRow>,
    entries: Vec<(u64, u32, u32, u8)>,
    /// Writer file record per output file record.
    out_files: Vec<usize>,
    pool: Vec<u8>,
    names: HashMap<&'a str, u64>,
    /// Output records per (application, program, path), one per content.
    canon: HashMap<(u32, u64, String), Vec<u32>>,
}

impl<'a> ManifestBuilder<'a> {
    fn name(&mut self, name: &'a str) -> u64 {
        *self.names.entry(name).or_insert_with(|| {
            let at = self.pool.len() as u64;
            self.pool.extend_from_slice(name.as_bytes());
            at
        })
    }

    fn new_file(&mut self, writer_file: usize) -> u32 {
        self.out_files.push(writer_file);
        (self.out_files.len() - 1) as u32
    }

    /// The output record for a file at `path` of an application/program:
    /// an unchanged file reuses the record it had in an earlier snapshot.
    fn file(
        &mut self,
        scope: (u32, u64),
        path: String,
        f: usize,
        files: &[FileRec],
        refs: &[u32],
    ) -> u32 {
        let same = |a: &FileRec, b: &FileRec| {
            a.size == b.size
                && a.chunk_log2 == b.chunk_log2
                && a.sha256 == b.sha256
                && refs[a.first_ref..a.first_ref + a.count]
                    == refs[b.first_ref..b.first_ref + b.count]
        };
        let key = (scope.0, scope.1, path);
        if let Some(&c) = self.canon.get(&key).and_then(|cands| {
            cands
                .iter()
                .find(|&&c| same(&files[self.out_files[c as usize]], &files[f]))
        }) {
            return c;
        }
        let c = self.new_file(f);
        self.canon.entry(key).or_default().push(c);
        c
    }

    /// Lays out one tree breadth-first, so directory IDs and their entry
    /// ranges both grow in processing order. Returns the root ID and the
    /// identity nodes.
    fn tree(
        &mut self,
        root: &'a Dir,
        scope: (u32, u64),
        files: &[FileRec],
        refs: &[u32],
    ) -> (u32, Vec<(String, NodeFile)>) {
        let root_id = self.dirs.len() as u32;
        self.dirs.push(DirRow { first: 0, count: 0 });
        let mut queue = VecDeque::from([(root, String::new(), root_id)]);
        let mut nodes = Vec::new();
        while let Some((dir, prefix, id)) = queue.pop_front() {
            self.dirs[id as usize] = DirRow {
                first: self.entries.len() as u32,
                count: dir.0.len() as u32,
            };
            for (name, node) in &dir.0 {
                let path = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}/{name}")
                };
                let name_at = self.name(name);
                match node {
                    Node::Dir(child) => {
                        let child_id = self.dirs.len() as u32;
                        self.dirs.push(DirRow { first: 0, count: 0 });
                        self.entries
                            .push((name_at, name.len() as u32, child_id, KIND_DIR));
                        queue.push_back((child, path.clone(), child_id));
                        nodes.push((path, None));
                    }
                    Node::File(f) => {
                        let rec = files[f.0 as usize];
                        let out = self.file(scope, path.clone(), f.0 as usize, files, refs);
                        self.entries
                            .push((name_at, name.len() as u32, out, KIND_FILE));
                        nodes.push((path, Some((rec.size, rec.sha256))));
                    }
                }
            }
        }
        (root_id, nodes)
    }
}

/// Refuses a Manifest the reader would not load.
fn check_manifest_size(total: u64) -> NxarResult<()> {
    if total > MANIFEST_BUDGET {
        return Err(NxarError::Limit(
            "Manifest exceeds the reader budget".into(),
        ));
    }
    Ok(())
}

fn build_manifest(
    r: &Resolved<'_>,
    snapshots: &[Snapshot],
    resources: &[Resource],
    files: &[FileRec],
    refs: &[u32],
) -> NxarResult<Built> {
    let mut b = ManifestBuilder::default();
    let mut built = Built {
        bytes: Vec::new(),
        roots: Vec::with_capacity(r.order.len()),
        identities: Vec::with_capacity(r.order.len()),
        logical_sizes: Vec::with_capacity(r.order.len()),
        resource_roots: Vec::with_capacity(resources.len()),
    };
    let mut seen = HashSet::new();
    for (catalog, &i) in r.order.iter().enumerate() {
        let s = &snapshots[i].spec;
        let app = r.apps[r.app_of[catalog] as usize];
        let program = s.program.map_or(u64::MAX, |(id, _)| id);
        let (root, nodes) = b.tree(
            &snapshots[i].root,
            (r.app_of[catalog], program),
            files,
            refs,
        );
        let mut logical = 0u64;
        for (_, file) in &nodes {
            if let Some((size, _)) = file {
                logical = logical
                    .checked_add(*size)
                    .ok_or_else(|| NxarError::Limit("snapshot size overflows".into()))?;
            }
        }
        let mut ident: Vec<IdentityNode<'_>> =
            nodes.iter().map(|(p, f)| (p.as_bytes(), *f)).collect();
        let identity = snapshot_identity(
            &IdentityScope {
                platform: app.platform as u8,
                app: app.id,
                program,
                kind: s.kind as u8,
                version: s.version,
                content_id: stored_content_id(s),
            },
            &mut ident,
        );
        if !seen.insert(identity) {
            return Err(input_err(
                "two snapshots have the same identity (same scope, version and tree)",
            ));
        }
        built.roots.push(root);
        built.identities.push(identity);
        built.logical_sizes.push(logical);
    }
    for res in resources {
        let root = b.dirs.len() as u32;
        b.dirs.push(DirRow {
            first: b.entries.len() as u32,
            count: res.files.len() as u32,
        });
        for (name, f) in &res.files {
            let name_at = b.name(name);
            let out = b.new_file(f.0 as usize);
            b.entries.push((name_at, name.len() as u32, out, KIND_FILE));
        }
        built.resource_roots.push(root);
    }

    if b.dirs.len() > MAX_DIRECTORIES as usize
        || b.out_files.len() > MAX_FILES as usize
        || b.entries.len() > MAX_ENTRIES as usize
        || b.pool.len() as u64 > MAX_PATH_POOL
    {
        return Err(NxarError::Limit("tree exceeds the Manifest limits".into()));
    }
    let ref_count: usize = b.out_files.iter().map(|&f| files[f].count).sum();
    let ref_count = u32::try_from(ref_count)
        .map_err(|_| NxarError::Limit("too many block references".into()))?;
    let counts = [
        b.dirs.len() as u32,
        b.out_files.len() as u32,
        b.entries.len() as u32,
        ref_count,
    ];
    let tables: Vec<(u64, u64, u64)> = counts
        .iter()
        .zip(MANIFEST_TABLES)
        .map(|(&c, (w, a))| (u64::from(c), w, a))
        .collect();
    let overflow = || NxarError::Limit("Manifest size overflows".into());
    let (offsets, end) = table_layout(MANIFEST_HEADER, &tables).ok_or_else(overflow)?;
    let pool_offset = align_up(end, 8).ok_or_else(overflow)?;
    let total = pool_offset + b.pool.len() as u64;
    check_manifest_size(total)?;
    let mut m = vec![0u8; total as usize];
    ManifestHeader {
        total_size: total,
        counts,
        offsets: [offsets[0], offsets[1], offsets[2], offsets[3]],
        pool_offset,
        pool_size: b.pool.len() as u64,
    }
    .encode(&mut m);
    for (i, d) in b.dirs.iter().enumerate() {
        let at = (offsets[0] + i as u64 * DIR_ROW) as usize;
        d.encode(&mut m[at..]);
    }
    let mut cursor = 0u32;
    for (i, &f) in b.out_files.iter().enumerate() {
        let rec = files[f];
        let at = (offsets[1] + i as u64 * FILE_ROW) as usize;
        FileRow {
            size: rec.size,
            first_ref: cursor,
            block_count: rec.count as u32,
            chunk_log2: rec.chunk_log2,
            sha256: rec.sha256,
        }
        .encode(&mut m[at..]);
        for (k, id) in refs[rec.first_ref..rec.first_ref + rec.count]
            .iter()
            .enumerate()
        {
            let at = (offsets[3] + (u64::from(cursor) + k as u64) * REF_ROW) as usize;
            wr32(&mut m, at, *id);
        }
        cursor += rec.count as u32;
    }
    for (i, &(name, len, target, kind)) in b.entries.iter().enumerate() {
        let at = (offsets[2] + i as u64 * ENTRY_ROW) as usize;
        EntryRow {
            name_offset: pool_offset + name,
            name_len: len,
            target,
            kind,
        }
        .encode(&mut m[at..]);
    }
    m[pool_offset as usize..].copy_from_slice(&b.pool);
    built.bytes = m;
    Ok(built)
}

/// Returns the string when it is present and valid for the catalog, `None`
/// when absent or empty.
fn check_string(s: Option<&str>, max: u32) -> NxarResult<Option<&str>> {
    let Some(s) = s.filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if s.len() > max as usize || s.contains('\0') {
        return Err(input_err(format!(
            "catalog string {s:?} is longer than {max} bytes or holds NUL"
        )));
    }
    Ok(Some(s))
}

fn check_language(lang: &str) -> NxarResult<()> {
    if !valid_language(lang.as_bytes()) {
        return Err(input_err(format!("invalid language tag {lang:?}")));
    }
    Ok(())
}

/// Runs the catalog string checks on a snapshot's metadata, so a bad value
/// fails before any content is written.
pub(crate) fn check_snapshot_strings(
    display_version: Option<&str>,
    metadata: Option<&SnapshotMetadata>,
) -> NxarResult<()> {
    check_string(display_version, MAX_DISPLAY_VERSION)?;
    let Some(m) = metadata else {
        return Ok(());
    };
    check_string(m.title.as_deref(), MAX_STRING)?;
    check_string(m.publisher.as_deref(), MAX_STRING)?;
    for (lang, title, _) in &m.localized {
        check_language(lang)?;
        check_string(title.as_deref(), MAX_STRING)?;
    }
    Ok(())
}

#[derive(Default)]
struct Strings {
    pool: Vec<u8>,
    map: HashMap<String, StrRef>,
}

impl Strings {
    fn add(&mut self, s: Option<&str>, max: u32) -> NxarResult<StrRef> {
        let Some(s) = check_string(s, max)? else {
            return Ok(StrRef::ABSENT);
        };
        if let Some(&r) = self.map.get(s) {
            return Ok(r);
        }
        let r = StrRef {
            off: u32::try_from(self.pool.len())
                .map_err(|_| NxarError::Limit("string pool overflows".into()))?,
            len: s.len() as u32,
        };
        self.pool.extend_from_slice(s.as_bytes());
        self.map.insert(s.to_owned(), r);
        Ok(r)
    }
}

/// Validated localized rows of one metadata source, sorted by language.
fn localized_rows(
    strings: &mut Strings,
    mi: &impl Fn(Option<MediaRef>) -> u32,
    localized: &[(String, Option<String>, Option<MediaRef>)],
) -> NxarResult<Vec<LocalizedRow>> {
    let mut rows: Vec<(&str, StrRef, u32)> = Vec::with_capacity(localized.len());
    for (lang, title, icon) in localized {
        check_language(lang)?;
        let title = strings.add(title.as_deref(), MAX_STRING)?;
        if title == StrRef::ABSENT && icon.is_none() {
            return Err(input_err(format!(
                "localized entry {lang} has no title or icon"
            )));
        }
        rows.push((lang, title, mi(*icon)));
    }
    rows.sort_by(|a, b| a.0.cmp(b.0));
    if rows.windows(2).any(|w| w[0].0 == w[1].0) {
        return Err(input_err("duplicate localized language"));
    }
    rows.into_iter()
        .map(|(lang, title, icon)| {
            Ok(LocalizedRow {
                language: strings.add(Some(lang), MAX_LANGUAGE)?,
                title,
                icon,
            })
        })
        .collect()
}

/// Snapshot Metadata History (`NXSM`) payload of one application: a row
/// per (Catalog index, metadata) in Catalog order, then their localized
/// rows. The writer stores no opaque metadata.
fn encode_history(
    strings: &mut Strings,
    mi: &impl Fn(Option<MediaRef>) -> u32,
    rows: &[(u32, &SnapshotMetadata)],
) -> NxarResult<Vec<u8>> {
    let mut table = Vec::with_capacity(rows.len() * 48);
    let mut localized = Vec::new();
    for &(catalog, m) in rows {
        let title = strings.add(m.title.as_deref(), MAX_STRING)?;
        let publisher = strings.add(m.publisher.as_deref(), MAX_STRING)?;
        let first = localized.len() as u32;
        localized.extend(localized_rows(strings, mi, &m.localized)?);
        let count = localized.len() as u32 - first;
        for v in [
            catalog,
            title.off,
            title.len,
            publisher.off,
            publisher.len,
            mi(m.icon),
            mi(m.nacp),
            first,
            count,
            0,
            0,
            0,
        ] {
            table.extend_from_slice(&v.to_le_bytes());
        }
    }
    if localized.len() > MAX_LOCALIZED as usize {
        return Err(NxarError::Limit(
            "too many metadata history localized entries".into(),
        ));
    }
    let mut payload = vec![0u8; 24];
    payload[..4].copy_from_slice(b"NXSM");
    wr16(&mut payload, 4, 1);
    wr16(&mut payload, 6, 24);
    wr32(&mut payload, 8, rows.len() as u32);
    wr32(&mut payload, 12, localized.len() as u32);
    payload.extend_from_slice(&table);
    let at = payload.len();
    payload.resize(at + localized.len() * 24, 0);
    for (k, l) in localized.iter().enumerate() {
        l.encode(&mut payload[at + k * 24..]);
    }
    Ok(payload)
}

struct ExtOut {
    ty: u32,
    flags: u32,
    owner_kind: u16,
    owner_index: u32,
    payload: Vec<u8>,
}

fn encode_catalog(
    r: &Resolved<'_>,
    built: &Built,
    snapshots: &[Snapshot],
    resources: &[Resource],
    extensions: Vec<(u32, ExtOwner, Vec<u8>)>,
) -> NxarResult<Vec<u8>> {
    let mi = |m: Option<MediaRef>| m.map_or(NO_INDEX, |MediaRef(i)| r.media_index[i as usize]);
    let mut strings = Strings::default();
    let mut apps = Vec::with_capacity(r.apps.len());
    let mut localized = Vec::new();
    let mut exts = Vec::new();
    for (ai, (app, plan)) in r.apps.iter().zip(&r.app_plans).enumerate() {
        let current = match plan.metadata_snapshot {
            NO_INDEX => None,
            ms => r.metadata[ms as usize],
        };
        let first_localized = localized.len() as u32;
        if let Some(m) = current {
            localized.extend(localized_rows(&mut strings, &mi, &m.localized)?);
        }
        apps.push(AppRow {
            id: app.id,
            platform: app.platform as u8,
            flags: plan.flags,
            first_program: plan.first_program,
            program_count: plan.program_count,
            first_snapshot: plan.first_snapshot,
            snapshot_count: plan.snapshot_count,
            title: strings.add(current.and_then(|m| m.title.as_deref()), MAX_STRING)?,
            publisher: strings.add(current.and_then(|m| m.publisher.as_deref()), MAX_STRING)?,
            icon: mi(current.and_then(|m| m.icon)),
            first_localized,
            localized_count: localized.len() as u32 - first_localized,
            nacp: mi(current.and_then(|m| m.nacp)),
            first_opaque: 0,
            opaque_count: 0,
            metadata_snapshot: plan.metadata_snapshot,
        });
        let history: Vec<(u32, &SnapshotMetadata)> = (plan.first_snapshot
            ..plan.first_snapshot + plan.snapshot_count)
            .filter(|&c| c != plan.metadata_snapshot)
            .filter_map(|c| r.metadata[c as usize].map(|m| (c, m)))
            .collect();
        if !history.is_empty() {
            exts.push(ExtOut {
                ty: EXT_HISTORY,
                flags: 1,
                owner_kind: 1,
                owner_index: ai as u32,
                payload: encode_history(&mut strings, &mi, &history)?,
            });
        }
    }
    if localized.len() > MAX_LOCALIZED as usize {
        return Err(NxarError::Limit("too many localized entries".into()));
    }
    let programs: Vec<ProgramRow> = r
        .programs
        .iter()
        .map(|p| ProgramRow {
            id: p.id,
            app_index: p.app,
            kind: p.kind as u8,
            flags: 0,
            content_id: [0; 16],
            first_snapshot: p.first_snapshot,
            snapshot_count: p.snapshot_count,
            npdm: NO_INDEX,
        })
        .collect();

    let mut snaps = Vec::with_capacity(r.order.len());
    let mut deps = Vec::new();
    let mut native: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
    for (catalog, &i) in r.order.iter().enumerate() {
        let s = &snapshots[i].spec;
        let first_dependency = deps.len() as u32;
        let mut rows = Vec::with_capacity(s.deps.len());
        for &(kind, SnapshotId(target)) in &s.deps {
            let target = r
                .catalog_index
                .get(target as usize)
                .copied()
                .filter(|&t| t as usize != catalog)
                .ok_or_else(|| input_err("dependency on an unknown snapshot or on itself"))?;
            rows.push((kind as u8, built.identities[target as usize]));
        }
        rows.sort_unstable();
        if rows.windows(2).any(|w| w[0] == w[1]) {
            return Err(input_err("duplicate dependency"));
        }
        deps.extend(rows.into_iter().map(|(kind, target)| DependencyRow {
            kind,
            content_id: None,
            target,
        }));
        let mut flags = 0;
        if s.build_id != [0; 32] {
            flags |= SNAP_BUILD_ID;
        }
        if s.addon_id.is_some() {
            flags |= SNAP_ADDON;
        }
        snaps.push(SnapshotRow {
            program_index: r.program_of[catalog],
            kind: s.kind as u8,
            flags,
            version: s.version,
            root_dir: built.roots[catalog],
            logical_size: built.logical_sizes[catalog],
            display_version: strings.add(s.display_version.as_deref(), MAX_DISPLAY_VERSION)?,
            content_id: stored_content_id(s),
            first_dependency,
            dependency_count: deps.len() as u32 - first_dependency,
            identity: built.identities[catalog],
            build_id: s.build_id,
        });
        if s.npdm.is_some() || s.required_firmware.is_some() {
            let rows = native.entry(r.app_of[catalog]).or_default();
            let mut row = [0u8; 16];
            wr32(&mut row, 0, catalog as u32);
            wr32(&mut row, 4, mi(s.npdm));
            wr32(&mut row, 8, s.required_firmware.unwrap_or(0));
            wr32(&mut row, 12, u32::from(s.required_firmware.is_some()));
            rows.extend_from_slice(&row);
        }
    }
    if deps.len() > MAX_DEPENDENCIES as usize {
        return Err(NxarError::Limit("too many dependencies".into()));
    }

    for (app, rows) in native {
        let mut payload = vec![0u8; 16];
        payload[..4].copy_from_slice(b"NXNM");
        wr16(&mut payload, 4, 1);
        wr16(&mut payload, 6, 16);
        wr32(&mut payload, 8, (rows.len() / 16) as u32);
        payload.extend_from_slice(&rows);
        exts.push(ExtOut {
            ty: EXT_NATIVE_METADATA,
            flags: 1,
            owner_kind: 1,
            owner_index: app,
            payload,
        });
    }
    let mut by_app: BTreeMap<u32, Vec<(u32, u32)>> = BTreeMap::new();
    for (res, &root) in resources.iter().zip(&built.resource_roots) {
        by_app
            .entry(r.app_index[&res.app])
            .or_default()
            .push((res.kind, root));
    }
    for (app, mut rows) in by_app {
        rows.sort_unstable();
        let mut payload = vec![0u8; 16 + rows.len() * 8];
        payload[..4].copy_from_slice(b"NXSR");
        wr16(&mut payload, 4, 1);
        wr16(&mut payload, 6, 16);
        wr32(&mut payload, 8, rows.len() as u32);
        for (k, (kind, root)) in rows.into_iter().enumerate() {
            wr32(&mut payload, 16 + 8 * k, kind);
            wr32(&mut payload, 20 + 8 * k, root);
        }
        exts.push(ExtOut {
            ty: EXT_SOURCE_RESOURCES,
            flags: 1,
            owner_kind: 1,
            owner_index: app,
            payload,
        });
    }
    for (ty, owner, payload) in extensions {
        let (owner_kind, owner_index) = match owner {
            ExtOwner::Archive => (0, NO_INDEX),
            ExtOwner::App(id) => (1, r.app_index[&id]),
            ExtOwner::Snapshot(SnapshotId(i)) => (
                3,
                *r.catalog_index
                    .get(i as usize)
                    .ok_or_else(|| input_err("extension names an unknown snapshot"))?,
            ),
        };
        exts.push(ExtOut {
            ty,
            flags: 0,
            owner_kind,
            owner_index,
            payload,
        });
    }
    exts.sort_by_key(|e| (e.ty, e.owner_kind, e.owner_index));
    if exts.len() > MAX_EXTENSIONS as usize {
        return Err(NxarError::Limit("too many extensions".into()));
    }
    if exts.windows(2).any(|w| {
        (w[0].ty, w[0].owner_kind, w[0].owner_index) == (w[1].ty, w[1].owner_kind, w[1].owner_index)
    }) {
        return Err(input_err("two extensions share type and owner"));
    }

    let counts = [
        apps.len(),
        programs.len(),
        snaps.len(),
        localized.len(),
        deps.len(),
        exts.len(),
    ];
    let tables: Vec<(u64, u64, u64)> = counts
        .iter()
        .zip(CATALOG_WIDTHS)
        .map(|(&c, w)| (c as u64, w, 8))
        .collect();
    let too_big = || NxarError::Limit("Catalog exceeds 16 MiB".into());
    let (offsets, end) = table_layout(CATALOG_HEADER, &tables).ok_or_else(too_big)?;
    let string_offset = align_up(end, 8).ok_or_else(too_big)?;
    let mut cursor = string_offset + strings.pool.len() as u64;
    let mut ext_offsets = Vec::with_capacity(exts.len());
    for e in &exts {
        cursor = align_up(cursor, 8).ok_or_else(too_big)?;
        ext_offsets.push(cursor);
        cursor += e.payload.len() as u64;
    }
    if cursor > MAX_CATALOG {
        return Err(too_big());
    }
    let mut c = vec![0u8; cursor as usize];
    CatalogHeader {
        total_size: cursor,
        counts: counts.map(|n| n as u32),
        offsets: [
            offsets[0], offsets[1], offsets[2], offsets[3], offsets[4], offsets[5],
        ],
        string_offset,
        string_size: strings.pool.len() as u64,
    }
    .encode(&mut c);
    let row = |table: usize, i: usize| (offsets[table] + i as u64 * CATALOG_WIDTHS[table]) as usize;
    for (i, a) in apps.iter().enumerate() {
        a.encode(&mut c[row(0, i)..]);
    }
    for (i, p) in programs.iter().enumerate() {
        p.encode(&mut c[row(1, i)..]);
    }
    for (i, s) in snaps.iter().enumerate() {
        s.encode(&mut c[row(2, i)..]);
    }
    for (i, l) in localized.iter().enumerate() {
        l.encode(&mut c[row(3, i)..]);
    }
    for (i, d) in deps.iter().enumerate() {
        d.encode(&mut c[row(4, i)..]);
    }
    let pool_at = string_offset as usize;
    c[pool_at..pool_at + strings.pool.len()].copy_from_slice(&strings.pool);
    for (i, (e, &at)) in exts.iter().zip(&ext_offsets).enumerate() {
        ExtensionRow {
            ty: e.ty,
            flags: e.flags,
            owner_kind: e.owner_kind,
            owner_index: e.owner_index,
            data_offset: at,
            data_size: e.payload.len() as u64,
        }
        .encode(&mut c[row(5, i)..]);
        c[at as usize..at as usize + e.payload.len()].copy_from_slice(&e.payload);
    }
    Ok(c)
}

fn encode_media(order: &[usize], media: &[Media]) -> NxarResult<Vec<u8>> {
    if order.is_empty() {
        return Ok(Vec::new());
    }
    let payload_offset = (MEDIA_HEADER + order.len() as u64 * MEDIA_ROW).next_multiple_of(16);
    let mut offsets = Vec::with_capacity(order.len());
    let mut cursor = payload_offset;
    for &i in order {
        cursor = cursor.next_multiple_of(16);
        offsets.push(cursor);
        cursor += media[i].bytes.len() as u64;
    }
    if cursor > MAX_MEDIA_REGION {
        return Err(NxarError::Limit("Media region exceeds 4 GiB".into()));
    }
    let mut m = vec![0u8; cursor as usize];
    MediaHeader {
        total_size: cursor,
        count: order.len() as u32,
        payload_offset: payload_offset as u32,
    }
    .encode(&mut m);
    for (k, (&i, &at)) in order.iter().zip(&offsets).enumerate() {
        let rec = &media[i];
        MediaRow {
            kind: rec.kind,
            size: rec.bytes.len() as u64,
            offset: at,
            sha256: rec.sha256,
        }
        .encode(&mut m[(MEDIA_HEADER + k as u64 * MEDIA_ROW) as usize..]);
        m[at as usize..at as usize + rec.bytes.len()].copy_from_slice(&rec.bytes);
    }
    Ok(m)
}

struct Tail<'a> {
    blocks: &'a [BlockRow],
    checks: &'a [u32],
    data_end: u64,
    media: Vec<u8>,
    catalog: Vec<u8>,
    manifest: Vec<u8>,
    minor: u16,
}

fn write_tail(out: File, t: Tail<'_>) -> NxarResult<File> {
    let mut index = vec![0u8; t.blocks.len() * BLOCK_ROW as usize];
    for (i, b) in t.blocks.iter().enumerate() {
        b.encode(&mut index[i * BLOCK_ROW as usize..]);
    }
    let integrity: Vec<u8> = t.checks.iter().flat_map(|c| c.to_le_bytes()).collect();
    let mut index_hash = Sha256::new();
    index_hash.update(&index);
    index_hash.update(&integrity);
    let has_blocks = !t.blocks.is_empty();
    let mut h = Header {
        minor: t.minor,
        catalog_sha256: Sha256::digest(&t.catalog).into(),
        manifest_sha256: Sha256::digest(&t.manifest).into(),
        index_sha256: index_hash.finalize().into(),
        block_count: t.blocks.len() as u64,
        ..Header::default()
    };
    let mut cursor = if has_blocks {
        h.data_offset = DATA_OFFSET;
        h.data_size = t.data_end - DATA_OFFSET;
        align16(t.data_end)?
    } else {
        DATA_OFFSET
    };
    let mut regions: Vec<(u64, Vec<u8>)> = Vec::new();
    let mut place = |bytes: Vec<u8>, cursor: &mut u64| -> NxarResult<(u64, u64)> {
        let at = align16(*cursor)?;
        let len = bytes.len() as u64;
        *cursor = at + len;
        regions.push((at, bytes));
        Ok((at, len))
    };
    if !t.media.is_empty() {
        (h.media_offset, h.media_size) = place(t.media, &mut cursor)?;
    }
    (h.catalog_offset, h.catalog_size) = place(t.catalog, &mut cursor)?;
    (h.manifest_offset, h.manifest_size) = place(t.manifest, &mut cursor)?;
    if has_blocks {
        h.index_offset = place(index, &mut cursor)?.0;
        (h.integrity_offset, h.integrity_size) = place(integrity, &mut cursor)?;
    }
    h.archive_size = cursor;
    for (at, mut bytes) in regions {
        bytes.resize(bytes.len().next_multiple_of(16), 0);
        file_write_all_at(&out, &bytes, at)?;
    }
    let mut page = vec![0u8; PAGE_SIZE as usize];
    page[..HEADER_SIZE].copy_from_slice(&h.encode());
    file_write_all_at(&out, &page, 0)?;
    file_write_all_at(&out, &page, PAGE_SIZE)?;
    out.set_len(h.archive_size)?;
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::{Seek, SeekFrom};

    use super::*;
    use crate::nintendo::nxar::{NxDependency, NxReader};
    use crate::util::NoProgress;

    pub(crate) const APP: u64 = 0x0100_0000_0001_0000;
    pub(crate) const ADDON: u64 = 0x0100_0000_0001_1001;
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfake icon";
    const JPEG: &[u8] = b"\xff\xd8\xff\xe0fake base icon";

    /// Incompressible bytes, so the block stays RAW.
    pub(crate) fn noise(len: usize, mut seed: u64) -> Vec<u8> {
        (0..len)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                seed as u8
            })
            .collect()
    }

    /// Compressible bytes that differ in every 64 KiB chunk.
    pub(crate) fn text(len: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(len + 32);
        let mut i = 0u64;
        while out.len() < len {
            out.extend_from_slice(format!("line {i} of a compressible file\n").as_bytes());
            i += 1;
        }
        out.truncate(len);
        out
    }

    pub(crate) fn add(w: &mut NxWriter, data: &[u8]) -> NxFileRef {
        w.add_file(&mut &data[..], data.len() as u64, &CancelToken::new())
            .unwrap()
            .0
    }

    pub(crate) fn file(path: &str, f: NxFileRef, len: usize) -> (TreeNode, Option<NxFileRef>) {
        (
            TreeNode {
                path: path.into(),
                size: Some(len as u64),
            },
            Some(f),
        )
    }

    pub(crate) fn dir(path: &str) -> (TreeNode, Option<NxFileRef>) {
        (
            TreeNode {
                path: path.into(),
                size: None,
            },
            None,
        )
    }

    pub(crate) fn snapshot(
        program: Option<u64>,
        kind: SnapshotType,
        version: u32,
        entries: Vec<(TreeNode, Option<NxFileRef>)>,
    ) -> SnapshotSpec {
        SnapshotSpec {
            app: APP,
            program: program.map(|p| (p, ProgramKind::Primary)),
            kind,
            version,
            content_id: [0; 16],
            addon_id: None,
            build_id: [0; 32],
            display_version: None,
            npdm: None,
            required_firmware: None,
            metadata: None,
            deps: Vec::new(),
            entries,
        }
    }

    #[test]
    fn manifest_over_the_reader_budget_is_refused() {
        assert!(check_manifest_size(MANIFEST_BUDGET).is_ok());
        assert!(matches!(
            check_manifest_size(MANIFEST_BUDGET + 1),
            Err(NxarError::Limit(_))
        ));
    }

    #[test]
    fn add_snapshot_rejects_bad_metadata_up_front() {
        let mut w = NxWriter::create(tempfile::tempfile().unwrap(), 3).unwrap();
        let with_meta = |m: SnapshotMetadata| {
            let mut s = snapshot(Some(APP), SnapshotType::Base, 0, Vec::new());
            s.metadata = Some(m);
            s
        };
        let meta = |localized| SnapshotMetadata {
            title: None,
            publisher: None,
            icon: None,
            nacp: None,
            localized,
        };
        let bad_lang = meta(vec![("EN_us".into(), Some("Game".into()), None)]);
        assert!(w.add_snapshot(with_meta(bad_lang)).is_err());
        let nul_title = SnapshotMetadata {
            title: Some("a\0b".into()),
            ..meta(Vec::new())
        };
        assert!(w.add_snapshot(with_meta(nul_title)).is_err());
        let mut long_version = snapshot(Some(APP), SnapshotType::Base, 0, Vec::new());
        long_version.display_version = Some("x".repeat(MAX_DISPLAY_VERSION as usize + 1));
        assert!(w.add_snapshot(long_version).is_err());
    }

    fn deep_path() -> String {
        let mut p = String::from("romfs");
        for i in 0..20 {
            p.push_str(&format!("/d{i}"));
        }
        p.push_str("/leaf.bin");
        p
    }

    /// Expected logical tree of one snapshot: path to bytes, `None` for a
    /// directory.
    pub(crate) type Expected = Vec<(String, Option<Vec<u8>>)>;

    /// Base, update and add-on DLC of one application; the update re-adds
    /// unchanged files, deletes one and changes one.
    pub(crate) fn sample() -> (File, [Expected; 3]) {
        let mut w = NxWriter::create(tempfile::tempfile().unwrap(), 3).unwrap();
        let main = noise(300 << 10, 1);
        let main2 = noise(300 << 10, 2);
        let npdm = text(1024);
        let data = text(200 << 10);
        let (leaf, ab, ax, new) = (
            b"deep leaf!".to_vec(),
            b"a-b".to_vec(),
            b"a/x".to_vec(),
            b"new!!".to_vec(),
        );
        let deep = deep_path();

        let f_main = add(&mut w, &main);
        let f_npdm = add(&mut w, &npdm);
        let f_data = add(&mut w, &data);
        let f_empty = add(&mut w, &[]);
        let f_leaf = add(&mut w, &leaf);
        let f_ab = add(&mut w, &ab);
        let f_ax = add(&mut w, &ax);
        let icon = w.add_media(MediaKind::Icon, PNG.to_vec()).unwrap();
        let icon_again = w.add_media(MediaKind::Icon, PNG.to_vec()).unwrap();
        assert_eq!(icon, icon_again);
        let nacp = w.add_media(MediaKind::Nacp, vec![7; 0x4000]).unwrap();
        let base_icon = w.add_media(MediaKind::Icon, JPEG.to_vec()).unwrap();
        let base_nacp = w.add_media(MediaKind::Nacp, vec![5; 0x4000]).unwrap();
        let npdm_base = w.add_media(MediaKind::Npdm, npdm.clone()).unwrap();
        let npdm_update = w.add_media(MediaKind::Npdm, npdm.clone()).unwrap();
        w.set_app(AppSpec {
            platform: Platform::Switch1,
            id: APP,
        })
        .unwrap();

        let mut base_entries = vec![
            file("exefs/main", f_main, main.len()),
            file("exefs/main.npdm", f_npdm, npdm.len()),
            file("romfs/data.bin", f_data, data.len()),
            file("romfs/empty.txt", f_empty, 0),
            file(&deep, f_leaf, leaf.len()),
            file("romfs/a-b", f_ab, ab.len()),
            file("romfs/a/x", f_ax, ax.len()),
            dir("romfs/dir-empty"),
        ];
        let mut base = snapshot(Some(APP), SnapshotType::Base, 0, base_entries.clone());
        base.build_id = [0xab; 32];
        base.display_version = Some("1.0.0".into());
        base.npdm = Some(npdm_base);
        base.metadata = Some(SnapshotMetadata {
            title: Some("Sample Base".into()),
            publisher: Some("Pub".into()),
            icon: Some(base_icon),
            nacp: Some(base_nacp),
            localized: vec![("en-us".into(), Some("Sample Base".into()), Some(icon))],
        });
        let base_id = w.add_snapshot(base).unwrap();

        let f_main2 = add(&mut w, &main2);
        let f_data2 = add(&mut w, &data);
        let f_new = add(&mut w, &new);
        base_entries.retain(|(n, _)| {
            n.path != "romfs/dir-empty" && n.path != "exefs/main" && n.path != "romfs/data.bin"
        });
        let mut update_entries = base_entries;
        update_entries.push(file("exefs/main", f_main2, main2.len()));
        update_entries.push(file("romfs/data.bin", f_data2, data.len()));
        update_entries.push(file("romfs/new.bin", f_new, new.len()));
        let mut update = snapshot(Some(APP), SnapshotType::Update, 0x10000, update_entries);
        update.display_version = Some("1.0.1".into());
        update.npdm = Some(npdm_update);
        update.required_firmware = Some(0x1000);
        update.metadata = Some(SnapshotMetadata {
            title: Some("Sample".into()),
            publisher: Some("Pub".into()),
            icon: Some(icon),
            nacp: Some(nacp),
            localized: vec![
                ("ja".into(), Some("サンプル".into()), None),
                ("en-us".into(), Some("Sample".into()), Some(icon)),
            ],
        });
        update.deps = vec![(DependencyKind::RequiredBase, base_id)];
        w.add_snapshot(update).unwrap();

        let f_dlc = add(&mut w, &data);
        let mut dlc = snapshot(
            None,
            SnapshotType::Dlc,
            0,
            vec![file("romfs/dlc.bin", f_dlc, data.len())],
        );
        dlc.addon_id = Some(ADDON);
        dlc.metadata = Some(SnapshotMetadata {
            title: Some("Sample DLC".into()),
            ..SnapshotMetadata::default()
        });
        w.add_snapshot(dlc).unwrap();
        let out = w.finish().unwrap();

        let dirs = |paths: &[&str]| {
            paths
                .iter()
                .map(|p| (p.to_string(), None))
                .collect::<Expected>()
        };
        let deep_dirs: Vec<String> = (1..=20)
            .map(|n| deep.split('/').take(n + 1).collect::<Vec<_>>().join("/"))
            .collect();
        let mut common = dirs(&["exefs", "romfs", "romfs/a"]);
        common.extend(deep_dirs.iter().map(|d| (d.clone(), None)));
        common.extend([
            ("exefs/main.npdm".to_string(), Some(npdm)),
            ("romfs/empty.txt".into(), Some(Vec::new())),
            (deep.clone(), Some(leaf)),
            ("romfs/a-b".into(), Some(ab)),
            ("romfs/a/x".into(), Some(ax)),
            ("romfs/data.bin".into(), Some(data.clone())),
        ]);
        let mut base_tree = common.clone();
        base_tree.extend([
            ("exefs/main".to_string(), Some(main)),
            ("romfs/dir-empty".into(), None),
        ]);
        let mut update_tree = common;
        update_tree.extend([
            ("exefs/main".to_string(), Some(main2)),
            ("romfs/new.bin".into(), Some(new)),
        ]);
        let dlc_tree = vec![
            ("romfs".to_string(), None),
            ("romfs/dlc.bin".into(), Some(data)),
        ];
        (out, [base_tree, update_tree, dlc_tree])
    }

    fn read_all(r: &NxReader, f: NxFileRef) -> Vec<u8> {
        let mut out = Vec::new();
        r.open_file(f).unwrap().read_to_end(&mut out).unwrap();
        out
    }

    fn tree_of(r: &NxReader, snap: usize) -> Expected {
        let mut t: Expected = r
            .tree(snap)
            .into_iter()
            .map(|(n, f)| (n.path, f.map(|f| read_all(r, f))))
            .collect();
        t.sort();
        t
    }

    #[test]
    fn round_trips_base_update_and_dlc() {
        let (out, mut expected) = sample();
        let r = NxReader::open(out).unwrap();
        for (i, e) in expected.iter_mut().enumerate() {
            e.sort();
            assert_eq!(&tree_of(&r, i), e, "snapshot {i}");
        }

        let [app] = r.apps() else {
            panic!("one application expected")
        };
        assert_eq!((app.platform, app.id), (Platform::Switch1, APP));
        assert_eq!(app.title.as_deref(), Some("Sample"));
        assert_eq!(app.publisher.as_deref(), Some("Pub"));
        assert_eq!(app.metadata_snapshot, Some(SnapshotId(1)));
        assert_eq!(r.media(app.icon.unwrap()).unwrap(), PNG);
        assert_eq!(r.media(app.nacp.unwrap()).unwrap(), vec![7; 0x4000]);
        let langs: Vec<_> = app.localized.iter().map(|l| l.0.as_str()).collect();
        assert_eq!(langs, ["en-us", "ja"]);
        assert_eq!(app.localized[0].2, app.icon);

        let s = r.snapshots();
        assert_eq!(s.len(), 3);
        assert_eq!(
            s.iter().map(|s| s.kind).collect::<Vec<_>>(),
            [SnapshotType::Base, SnapshotType::Update, SnapshotType::Dlc]
        );
        assert_eq!(s[0].build_id, Some([0xab; 32]));
        assert_eq!(s[0].display_version.as_deref(), Some("1.0.0"));
        assert!(s[0].npdm.is_some() && s[0].required_firmware.is_none());
        assert!(s[1].npdm.is_some() && s[1].npdm != s[0].npdm);
        assert_eq!(s[1].required_firmware, Some(0x1000));
        let current = s[1].metadata.as_ref().unwrap();
        assert_eq!(
            (
                &current.title,
                &current.publisher,
                current.icon,
                current.nacp
            ),
            (&app.title, &app.publisher, app.icon, app.nacp)
        );
        assert_eq!(current.localized, app.localized);
        let base = s[0].metadata.as_ref().unwrap();
        assert_eq!(base.title.as_deref(), Some("Sample Base"));
        assert_eq!(base.publisher.as_deref(), Some("Pub"));
        assert_eq!(r.media(base.icon.unwrap()).unwrap(), JPEG);
        assert_eq!(r.media(base.nacp.unwrap()).unwrap(), vec![5; 0x4000]);
        assert_eq!(
            base.localized,
            [("en-us".into(), Some("Sample Base".into()), app.icon)]
        );
        let dlc = s[2].metadata.as_ref().unwrap();
        assert_eq!(dlc.title.as_deref(), Some("Sample DLC"));

        // The history holds the base and DLC rows, never the metadata
        // snapshot, then the base's one localized row.
        let h = r.extension(EXT_HISTORY, ExtOwner::App(APP)).unwrap();
        assert_eq!(&h[..4], b"NXSM");
        let head = (rd16(h, 4), rd16(h, 6), rd32(h, 8), rd32(h, 12), rd32(h, 16));
        assert_eq!(head, (1, 24, 2, 1, 0));
        assert_eq!(h.len(), 24 + 2 * 48 + 24);
        let row = |k: usize, field: usize| rd32(h, 24 + k * 48 + field * 4);
        assert_eq!((row(0, 0), row(1, 0)), (0, 2));
        assert_eq!(
            (row(0, 5), row(0, 6)),
            (base.icon.unwrap().0, base.nacp.unwrap().0)
        );
        assert_eq!((row(1, 5), row(1, 6)), (NO_INDEX, NO_INDEX));
        assert_eq!((row(0, 7), row(0, 8), row(1, 7), row(1, 8)), (0, 1, 1, 0));
        assert_eq!(
            s[1].deps,
            [NxDependency {
                kind: DependencyKind::RequiredBase,
                content_id: None,
                target: s[0].identity,
            }]
        );
        assert_eq!(s[2].program, None);
        assert_eq!((s[2].addon_id, s[2].content_id), (Some(ADDON), None));
        assert_eq!(s[0].program, Some((APP, ProgramKind::Primary)));

        // Unchanged files reuse their record; identical chunks elsewhere
        // share blocks: 10 base + 3 update blocks, none for the DLC.
        let find = |snap: usize, path: &str| {
            r.tree(snap)
                .into_iter()
                .find(|(n, _)| n.path == path)
                .and_then(|(_, f)| f)
                .unwrap()
        };
        assert_eq!(find(0, "romfs/data.bin"), find(1, "romfs/data.bin"));
        assert_eq!(find(0, "exefs/main.npdm"), find(1, "exefs/main.npdm"));
        assert_ne!(find(0, "exefs/main"), find(1, "exefs/main"));
        assert_ne!(find(0, "romfs/data.bin"), find(2, "romfs/dlc.bin"));
        assert_eq!(r.files.len(), 10);
        assert_eq!(r.store.blocks.len(), 13);
        let codecs: HashSet<u8> = r.store.blocks.iter().map(|b| b.codec).collect();
        assert_eq!(codecs, HashSet::from([CODEC_RAW, CODEC_ZSTD]));
        let data = r.files[find(0, "romfs/data.bin").0 as usize];
        assert_eq!(data.chunk_log2, SMALL_CHUNK_LOG2);
        let main = r.files[find(0, "exefs/main").0 as usize];
        assert_eq!(main.chunk_log2, BASE_CHUNK_LOG2);
        let empty = r.files[find(0, "romfs/empty.txt").0 as usize];
        assert_eq!((empty.block_count, empty.chunk_log2), (0, BASE_CHUNK_LOG2));

        assert!(r.verify(&NoProgress, &CancelToken::new()).unwrap().ok());
    }

    #[test]
    fn random_reads_match_sequential_reads() {
        let (out, _) = sample();
        let r = NxReader::open(out).unwrap();
        for snap in 0..r.snapshots().len() {
            for (_, f) in r.tree(snap) {
                let Some(f) = f else { continue };
                let whole = read_all(&r, f);
                let storage = r.file_storage(f).unwrap();
                let len = whole.len();
                for (off, n) in [
                    (0, len),
                    (len / 3, len / 2),
                    (65530, 20),
                    (len.saturating_sub(7), 7),
                ] {
                    if off + n > len {
                        continue;
                    }
                    let mut buf = vec![0u8; n];
                    storage.read_exact_at(&mut buf, off as u64).unwrap();
                    assert_eq!(buf, whole[off..off + n]);
                }
                let mut past = [0u8; 1];
                assert!(storage.read_exact_at(&mut past, len as u64).is_err());
            }
        }
    }

    #[test]
    fn native_snapshot_with_source_resource_is_version_3() {
        let mut w = NxWriter::create(tempfile::tempfile().unwrap(), 3).unwrap();
        let nca = noise(70 << 10, 9);
        let hfs = text(5000);
        let f_nca = add(&mut w, &nca);
        let f_meta = add(&mut w, b"cnmt");
        let f_hfs = add(&mut w, &hfs);
        w.set_app(AppSpec {
            platform: Platform::Switch2,
            id: APP,
        })
        .unwrap();
        let mut s = snapshot(
            Some(APP),
            SnapshotType::Base,
            0,
            vec![
                file("0123.nca", f_nca, nca.len()),
                file("4567.cnmt.nca", f_meta, 4),
            ],
        );
        s.content_id = [0x45; 16];
        let id = w.add_snapshot(s).unwrap();
        w.add_source_resource(APP, 1, vec![file("partition.hfs0", f_hfs, hfs.len())])
            .unwrap();
        w.add_extension(EXT_RECIPES, ExtOwner::App(APP), b"recipe".to_vec())
            .unwrap();
        w.add_extension(0x7000_0001, ExtOwner::Snapshot(id), vec![1, 2, 3])
            .unwrap();
        let mut out = w.finish().unwrap();

        let mut head = [0u8; 8];
        out.seek(SeekFrom::Start(0)).unwrap();
        out.read_exact(&mut head).unwrap();
        assert_eq!(rd16(&head, 6), 3);
        let r = NxReader::open(out).unwrap();
        let s = &r.snapshots()[0];
        assert_eq!(
            (s.platform, s.content_id),
            (Platform::Switch2, Some([0x45; 16]))
        );
        let [res] = r.source_resources() else {
            panic!("one source resource expected")
        };
        assert_eq!((res.app, res.kind, res.files.len()), (APP, 1, 1));
        assert_eq!(read_all(&r, res.files[0].1), hfs);
        assert_eq!(
            r.extension(EXT_RECIPES, ExtOwner::App(APP)),
            Some(&b"recipe"[..])
        );
        assert_eq!(
            r.extension(0x7000_0001, ExtOwner::Snapshot(SnapshotId(0))),
            Some(&[1u8, 2, 3][..])
        );
        assert_eq!(r.extension(EXT_RECIPES, ExtOwner::Archive), None);
    }

    #[test]
    fn rejects_bad_specs() {
        let mut w = NxWriter::create(tempfile::tempfile().unwrap(), 3).unwrap();
        let f = add(&mut w, b"abc");
        let bad_path = snapshot(Some(APP), SnapshotType::Base, 0, vec![file("../x", f, 3)]);
        assert!(w.add_snapshot(bad_path).is_err());
        let bad_size = snapshot(Some(APP), SnapshotType::Base, 0, vec![file("x", f, 4)]);
        assert!(w.add_snapshot(bad_size).is_err());
        let dup = snapshot(
            Some(APP),
            SnapshotType::Base,
            0,
            vec![file("x", f, 3), file("x", f, 3)],
        );
        assert!(w.add_snapshot(dup).is_err());
        let no_program = snapshot(None, SnapshotType::Base, 0, Vec::new());
        assert!(w.add_snapshot(no_program).is_err());
        assert!(
            w.add_extension(EXT_NATIVE_METADATA, ExtOwner::Archive, Vec::new())
                .is_err()
        );
        assert!(w.add_media(MediaKind::Icon, b"GIF89a".to_vec()).is_err());
        // A snapshot naming an application that was never set fails at finish.
        w.add_snapshot(snapshot(Some(APP), SnapshotType::Base, 0, Vec::new()))
            .unwrap();
        assert!(matches!(w.finish(), Err(NxarError::InvalidInput(_))));
    }

    #[test]
    fn cancel_during_add_file_returns_the_marker() {
        let mut w = NxWriter::create(tempfile::tempfile().unwrap(), 3).unwrap();
        let cancel = CancelToken::new();
        cancel.cancel();
        let data = noise(1 << 20, 3);
        let err = w
            .add_file(&mut &data[..], data.len() as u64, &cancel)
            .unwrap_err();
        assert!(matches!(err, NxarError::Cancelled(_)));
        assert!(Cancelled::in_chain(&anyhow::Error::from(err)));
    }
}
