//! Shared RVZ and WIA compression pipeline.
//!
//! # Pipeline
//!
//! 1. [`compress_disc`] is the async public entry. It hands the whole
//!    sync pipeline to [`tokio::task::spawn_blocking`] and polls a
//!    shared `AtomicU64` for progress.
//! 2. `compress_blocking` is the sync pipeline. It reads the disc
//!    header, runs [`RegionPlan::gamecube`] / [`RegionPlan::wii`] to
//!    slice the disc into an ordered list of raw and partition
//!    regions, then walks the plan calling one of:
//!    * `raw::encode_raw_region` for every raw region,
//!    * `partition::encode_partition_region` for every
//!      Wii partition.
//! 3. After every region lands, the partition table, raw-data table,
//!    and group table are serialized and written back, followed by
//!    a final rewrite of the file head and disc struct now that
//!    every offset is known.
//!
//! # Submodule layout
//!
//! * [`raw`]: all pieces that only the raw-region encoder uses
//!   (work items, worker struct, produce/consume halves).
//! * [`partition`]: the Wii partition encoder, including the
//!   per-cluster decrypt/recompute/exception/re-encrypt pipeline.
//! * [`crate::util::worker_pool`]: the shared generic
//!   [`Pool<W, O>`] + [`crate::util::worker_pool::drive`] helper. Both submodules instantiate
//!   it with their own work-item and output types.
//!
//! # Compression methods
//!
//! RVZ uses Zstandard with packing and raw fallback. WIA uses its selected
//! codec for all groups and tables, without packing or compressed raw fallback.

mod codec;
pub mod partition;
pub mod raw;

use crate::nintendo::disc::input::disc_size_of;
use crate::nintendo::disc::partitions::{PartitionRemoval, open_disc_input_without};
use crate::nintendo::disc::rvz::constants::{
    DEFAULT_CHUNK_SIZE, DEFAULT_COMPRESSION_LEVEL, MAX_CHUNK_SIZE, MIN_CHUNK_SIZE, RVZ_MAGIC,
};
use crate::nintendo::disc::rvz::error::{RvzError, RvzResult};
use crate::nintendo::disc::rvz::format::sha1::{
    compute_disc_hash, compute_file_head_hash, compute_part_hash,
};
use crate::nintendo::disc::rvz::format::{
    RvzGroup, WIA_DISC_SIZE, WIA_FILE_HEAD_SIZE, WiaDisc, WiaFileHead, WiaPart, WiaPartData,
    WiaRawData,
};
use crate::nintendo::disc::rvz::regions::{DiscRegion, RegionPlan};
use crate::nintendo::disc::wia::format::{WIA_CHUNK_GRANULARITY, WIA_MAGIC, WIA_VERSION, WiaGroup};
use crate::nintendo::disc::wia::{WiaCompressOptions, WiaCompression};
use crate::nintendo::dol::is_gamecube;
use crate::nintendo::rvl::constants::WII_SECTOR_SIZE_U64;
use crate::nintendo::rvl::is_wii;
use crate::util::worker_pool::{Admission, Budget, Pool, parallelism};
use crate::util::{CancelToken, Cancelled, ProgressReporter, run_scratch_write};
use binrw::{BinWrite, Endian};
use codec::{ChunkCodec, Container};
use log::info;
use std::io::{BufReader, BufWriter, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use tokio::task;

#[derive(Clone, Copy)]
struct EncodeOptions {
    container: Container,
    level: i32,
    chunk_size: u32,
    compression: WiaCompression,
}

/// Compression options for [`compress_disc`].
#[derive(Debug, Clone, Copy)]
pub struct RvzCompressOptions {
    /// Zstandard compression level, signed to allow negative levels.
    pub compression_level: i32,
    /// Chunk size in bytes. Must be a power of two between
    /// [`MIN_CHUNK_SIZE`] and [`MAX_CHUNK_SIZE`].
    pub chunk_size: u32,
    /// Reserved for the RVZ packing encoder. Currently a no-op: the
    /// decoder side of packing is fully implemented (so packed RVZ
    /// files decompress correctly), but the encoder side needs the
    /// LFG seed reverse derivation, which is not implemented here
    /// yet. Setting this flag has no effect on output until that
    /// lands.
    pub use_rvz_packing: bool,
}

impl Default for RvzCompressOptions {
    fn default() -> Self {
        Self {
            compression_level: DEFAULT_COMPRESSION_LEVEL,
            chunk_size: DEFAULT_CHUNK_SIZE,
            use_rvz_packing: false,
        }
    }
}

/// Compresses a disc image to RVZ, checking `cancel` at region and chunk
/// boundaries; on cancel the partial RVZ is removed (the writer targets
/// a sibling temp file renamed into place only on success). Legacy
/// containers (GCZ, WIA, NKit) are detected by magic and routed through
/// [`crate::nintendo::disc::legacy::migrate_disc`], which
/// verifies their integrity before converting; everything else goes
/// straight to the raw writer.
pub async fn compress_disc(
    input: &Path,
    output: &Path,
    options: RvzCompressOptions,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> RvzResult<()> {
    let legacy = {
        let input = input.to_path_buf();
        task::spawn_blocking(move || crate::nintendo::disc::legacy::detect_legacy_format(&input))
            .await??
    };
    if legacy.is_some() {
        return crate::nintendo::disc::legacy::migrate_disc(
            input,
            output,
            options,
            crate::nintendo::disc::legacy::MigrateOptions::default(),
            crate::nintendo::disc::legacy::ALL_MIGRATE_FORMATS,
            progress,
            cancel,
        )
        .await;
    }
    let removal = PartitionRemoval::default();
    compress_iso(input, output, options, removal, progress, cancel).await
}

/// The raw cancellable RVZ writer. Performs no legacy detection or
/// routing: it opens the input through the standard reader set (so a
/// legacy container reconstructs its logical disc on the fly), streams
/// it to a sibling temp file, and renames into place only on success.
/// An `.rvz` input is transcoded through the RVZ reader rather than
/// copied raw. The Wii partitions `removal` names are left out.
/// On cancel the partial RVZ is removed. This is the single point every
/// compress path bottoms out in, which keeps the migrate route free of
/// recursion.
pub(crate) async fn compress_iso(
    input: &Path,
    output: &Path,
    options: RvzCompressOptions,
    removal: PartitionRemoval,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> RvzResult<()> {
    validate_chunk_size(options.chunk_size)?;
    compress_container(
        input,
        output,
        EncodeOptions {
            container: Container::Rvz,
            level: options.compression_level,
            chunk_size: options.chunk_size,
            compression: WiaCompression::None,
        },
        removal,
        progress,
        cancel,
    )
    .await
}

/// Compresses a Wii disc from any supported container to WIA with 2 MiB chunks,
/// without the partitions `removal` names.
///
/// Writes through a sibling temporary file published only on success.
///
/// # Errors
/// Returns an error for invalid compression levels, GameCube or unrecognized
/// discs, malformed inputs, I/O or codec failures, or cancellation.
pub async fn compress_wia(
    input: &Path,
    output: &Path,
    options: WiaCompressOptions,
    removal: PartitionRemoval,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> RvzResult<()> {
    if let Some(range) = options.compression.level_range()
        && !range.contains(&options.level)
    {
        return Err(RvzError::Custom(format!(
            "invalid WIA {} level {}: expected {}..={}",
            options.compression.as_str(),
            options.level,
            range.start(),
            range.end(),
        )));
    }
    compress_container(
        input,
        output,
        EncodeOptions {
            container: Container::Wia,
            level: options.level as i32,
            chunk_size: WIA_CHUNK_GRANULARITY,
            compression: options.compression,
        },
        removal,
        progress,
        cancel,
    )
    .await
}

async fn compress_container(
    input: &Path,
    output: &Path,
    options: EncodeOptions,
    removal: PartitionRemoval,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> RvzResult<()> {
    let iso_size = {
        let input = input.to_path_buf();
        task::spawn_blocking(move || logical_input_size(&input)).await??
    };
    progress.start(
        iso_size,
        match options.container {
            Container::Rvz => "Compressing disc to RVZ",
            Container::Wia => "Compressing disc to WIA",
        },
    );

    let input_owned: PathBuf = input.to_path_buf();
    let compressed_size = run_scratch_write(
        output,
        true,
        progress,
        &cancel,
        move |file, bytes_done, cancel| {
            compress_blocking(
                &input_owned,
                removal,
                file,
                options,
                iso_size,
                bytes_done,
                &cancel,
            )
        },
    )
    .await?;

    let ratio = (1.0 - compressed_size as f64 / iso_size.max(1) as f64) * 100.0;
    info!(
        "Compressed {} -> {} ({:.1}% reduction)",
        input.display(),
        output.display(),
        ratio
    );

    Ok(())
}

pub(crate) fn validate_chunk_size(chunk_size: u32) -> RvzResult<()> {
    if !(MIN_CHUNK_SIZE..=MAX_CHUNK_SIZE).contains(&chunk_size) || !chunk_size.is_power_of_two() {
        return Err(RvzError::Custom(format!(
            "invalid chunk size {chunk_size}: this writer emits power-of-two chunk sizes \
             between {MIN_CHUNK_SIZE} and {MAX_CHUNK_SIZE} bytes"
        )));
    }
    Ok(())
}

/// Logical disc size of the input in bytes, used as the progress
/// total. Reconstructing containers (WBFS, GCZ, WIA, NKit) report the
/// logical disc size, not their (smaller) on-disk size.
fn logical_input_size(input: &Path) -> RvzResult<u64> {
    Ok(disc_size_of(input)?)
}

/// Shared tag describing how one chunk ended up on disk. Emitted by
/// both encoder paths, handled by the shared chunk-write helpers.
pub(super) enum CompressedKind {
    /// The input chunk was all zeros. Emitted as a sentinel (zero
    /// `data_off4` + zero `data_size`) with no bytes on disk.
    AllZero,
    /// The chunk encoded with the container's codec.
    Compressed(Vec<u8>),
    /// An uncompressed chunk body, with 4-byte-aligned exception
    /// list padding for partition chunks.
    Raw(Vec<u8>),
}

/// Output side shared by both region encoders: the file being
/// written, the position the next chunk lands at, and the group
/// table built so far.
pub(super) struct RegionWriteState<'a> {
    pub writer: &'a mut BufWriter<std::fs::File>,
    pub writer_pos: &'a mut u64,
    pub groups: &'a mut Vec<RvzGroup>,
}

/// Metadata returned by [`partition::encode_partition_region`]
/// so [`compress_blocking`] can populate `WiaPart::pd[0]` and
/// `WiaPart::pd[1]` with the format's partition data entry values.
pub(super) struct PartitionLayout {
    pub pd0_n_sectors: u32,
    pub pd0_n_groups: u32,
    pub pd1_n_sectors: u32,
    pub pd1_n_groups: u32,
}

/// Open the right reader for `input` and hand it to the generic
/// pipeline. Reconstructing containers (WBFS, GCZ, WIA, NKit) stream
/// the logical disc on the fly; any other input is read straight off
/// the file. No temporary ISO is materialized either way.
fn compress_blocking(
    input: &Path,
    removal: PartitionRemoval,
    output: std::fs::File,
    options: EncodeOptions,
    iso_size: u64,
    bytes_done: Arc<AtomicU64>,
    cancel: &CancelToken,
) -> RvzResult<u64> {
    let disc = open_disc_input_without(input, removal)?;
    let reader = BufReader::with_capacity(4 * 1024 * 1024, disc);
    compress_reader(reader, output, options, iso_size, bytes_done, cancel)
}

/// Sync pipeline driven inside `spawn_blocking`. Returns the final
/// file size so the progress bar can report the final reduction
/// ratio.
fn compress_reader<R: Read + Seek>(
    mut reader: BufReader<R>,
    output: std::fs::File,
    options: EncodeOptions,
    iso_size: u64,
    bytes_done: Arc<AtomicU64>,
    cancel: &CancelToken,
) -> RvzResult<u64> {
    let (dhead, disc_type, plan) = read_disc_plan(&mut reader, iso_size)?;
    if options.container == Container::Wia && disc_type == 1 {
        return Err(RvzError::Custom(
            "WIA output is Wii-only; use GCZ or RVZ for GameCube discs".into(),
        ));
    }

    let mut writer = BufWriter::with_capacity(4 * 1024 * 1024, output);

    // Placeholder header and disc struct. Rewritten at the end once
    // all offsets and sizes are known.
    writer.write_all(&[0u8; WIA_FILE_HEAD_SIZE])?;
    writer.write_all(&[0u8; WIA_DISC_SIZE])?;

    // Manually tracked writer position. Every region encoder and
    // the metadata emitters update this in sync with their
    // writes so `writer.stream_position()` never needs to be called,
    // which on a `BufWriter` flushes the internal buffer to
    // disk and negates the whole point of buffering.
    let mut writer_pos: u64 = (WIA_FILE_HEAD_SIZE + WIA_DISC_SIZE) as u64;

    let tables = encode_regions(
        &mut reader,
        &mut writer,
        &mut writer_pos,
        &plan,
        RegionEncodeCtx {
            options,
            iso_size,
            bytes_done: &bytes_done,
            cancel,
        },
    )?;

    write_tables_and_head(
        &mut writer,
        writer_pos,
        &tables,
        dhead,
        disc_type,
        options,
        iso_size,
    )
}

/// Read the 0x80-byte disc header used by both the format struct and
/// the GC/Wii detection helpers, then slice the disc into the ordered
/// region plan the encoder walks.
fn read_disc_plan<R: Read + Seek>(
    reader: &mut BufReader<R>,
    iso_size: u64,
) -> RvzResult<([u8; 128], u32, RegionPlan)> {
    let mut dhead = [0u8; 128];
    reader.read_exact(&mut dhead)?;
    reader.seek(SeekFrom::Start(0))?;

    let disc_type = if is_gamecube(&dhead) {
        1u32
    } else if is_wii(&dhead) {
        2u32
    } else {
        return Err(RvzError::UnrecognizedDisc);
    };

    let plan = if disc_type == 1 {
        RegionPlan::gamecube(iso_size)
    } else {
        RegionPlan::wii(reader, iso_size)?
    };
    Ok((dhead, disc_type, plan))
}

/// Everything the region walk needs beyond the reader, the writer,
/// and the plan itself.
struct RegionEncodeCtx<'a> {
    options: EncodeOptions,
    iso_size: u64,
    bytes_done: &'a Arc<AtomicU64>,
    cancel: &'a CancelToken,
}

/// The three metadata tables the region walk fills in. Serialized to
/// the tail of the file once the last region has landed.
struct EncodedTables {
    groups: Vec<RvzGroup>,
    raw_data: Vec<WiaRawData>,
    partitions: Vec<WiaPart>,
}

/// Walk the region plan, encoding every raw region and Wii partition
/// into `writer` and recording their group ranges.
fn encode_regions<R: Read + Seek>(
    reader: &mut BufReader<R>,
    writer: &mut BufWriter<std::fs::File>,
    writer_pos: &mut u64,
    plan: &RegionPlan,
    ctx: RegionEncodeCtx<'_>,
) -> RvzResult<EncodedTables> {
    // Wii partitions: the user's chunk_size flows through unchanged.
    // One Wii cluster (2 MiB) spans `chunks_per_cluster =
    // 0x200000 / chunk_size` output chunks, each carrying its own
    // `wia_except_list_t` with chunk-local block offsets. The
    // common default is 128 KiB (16 chunks per cluster).
    let effective_chunk_size = ctx.options.chunk_size;

    let mut tables = EncodedTables {
        groups: Vec::new(),
        raw_data: Vec::new(),
        partitions: Vec::new(),
    };

    // Retain worker codecs across regions. GameCube runs skip the partition pool.
    let admission = if ctx.options.container == Container::Wia {
        Budget {
            codec_per_worker: ChunkCodec::new_for(ctx.options)?.memory_usage(),
            per_job: effective_chunk_size as usize * 2,
            writer_slot: effective_chunk_size as usize,
            fixed: 8 * 1024 * 1024,
        }
        .admit(
            parallelism(),
            ctx.iso_size.div_ceil(effective_chunk_size as u64),
        )
        .expect("fixed WIA chunks and capped dictionaries fit the worker memory target")
    } else {
        let workers = parallelism();
        Admission {
            workers,
            max_in_flight: workers * 2,
            writer_capacity: workers * 4,
        }
    };
    let raw_workers = raw::make_raw_compress_workers(admission.workers, ctx.options)?;
    let raw_pool: Pool<raw::RawWork, raw::CompressedChunk, RvzError> = Pool::spawn(raw_workers);

    let has_partitions = plan
        .regions
        .iter()
        .any(|r| matches!(r, DiscRegion::Partition(_)));
    let mut partition_pool: Option<
        Pool<partition::PartitionWork, Vec<partition::PartitionChunk>, RvzError>,
    > = if has_partitions {
        let workers = partition::make_partition_compress_workers(admission.workers, ctx.options)?;
        Some(Pool::spawn(workers))
    } else {
        None
    };

    let encode_result: RvzResult<()> = (|| {
        for region in &plan.regions {
            if ctx.cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            match region {
                DiscRegion::Raw { offset, size } => {
                    let group_index = tables.groups.len() as u32;
                    raw::encode_raw_region(
                        &raw_pool,
                        &mut *reader,
                        RegionWriteState {
                            writer: &mut *writer,
                            writer_pos: &mut *writer_pos,
                            groups: &mut tables.groups,
                        },
                        raw::RawRegionEncode {
                            region_offset: *offset,
                            region_size: *size,
                            iso_size: ctx.iso_size,
                            chunk_size: effective_chunk_size,
                            admission,
                            bytes_done: ctx.bytes_done,
                            cancel: ctx.cancel,
                        },
                    )?;
                    let n_groups = tables.groups.len() as u32 - group_index;
                    tables.raw_data.push(WiaRawData {
                        raw_data_off: *offset,
                        raw_data_size: *size,
                        group_index,
                        n_groups,
                    });
                }
                DiscRegion::Partition(info) => {
                    let group_index = tables.groups.len() as u32;
                    let layout = partition::encode_partition_region(
                        partition_pool
                            .as_ref()
                            .expect("partition_pool must exist if plan contains partitions"),
                        &mut *reader,
                        RegionWriteState {
                            writer: &mut *writer,
                            writer_pos: &mut *writer_pos,
                            groups: &mut tables.groups,
                        },
                        partition::PartitionRegionEncode {
                            info,
                            chunk_size: effective_chunk_size,
                            admission,
                            iso_size: ctx.iso_size,
                            bytes_done: ctx.bytes_done,
                            cancel: ctx.cancel,
                        },
                    )?;
                    let first_sector = (info.data_start() / WII_SECTOR_SIZE_U64) as u32;
                    tables.partitions.push(WiaPart {
                        part_key: info.title_key,
                        pd: [
                            WiaPartData {
                                first_sector,
                                n_sectors: layout.pd0_n_sectors,
                                group_index,
                                n_groups: layout.pd0_n_groups,
                            },
                            WiaPartData {
                                first_sector: first_sector + layout.pd0_n_sectors,
                                n_sectors: layout.pd1_n_sectors,
                                group_index: group_index + layout.pd0_n_groups,
                                n_groups: layout.pd1_n_groups,
                            },
                        ],
                    });
                }
            }
        }
        Ok(())
    })();

    // Always tear down the pools before propagating the error.
    // `Pool::shutdown` takes `self`, so `partition_pool.take()`
    // is the idiomatic way to drain the Option.
    raw_pool.shutdown();
    if let Some(pool) = partition_pool.take() {
        pool.shutdown();
    }
    encode_result?;

    Ok(tables)
}

/// Emit the three metadata tables and rewrite the file head and disc
/// struct now that every offset is known. Returns the final file size.
fn write_tables_and_head(
    writer: &mut BufWriter<std::fs::File>,
    mut writer_pos: u64,
    tables: &EncodedTables,
    dhead: [u8; 128],
    disc_type: u32,
    options: EncodeOptions,
    iso_size: u64,
) -> RvzResult<u64> {
    // Tables follow the chunks: cleartext partitions, then codec-compressed
    // raw-data and group descriptors. Each table starts on a 4-byte boundary.
    //
    // These offsets come from the tracked `writer_pos` rather
    // than `writer.stream_position()` so the BufWriter never
    // flushes in the middle of a contiguous write stream.
    let part_off = if !tables.partitions.is_empty() {
        let pos = writer_pos;
        for part in &tables.partitions {
            let mut bytes = Vec::with_capacity(crate::nintendo::disc::rvz::format::WIA_PART_SIZE);
            part.write_options(&mut Cursor::new(&mut bytes), Endian::Big, ())?;
            writer.write_all(&bytes)?;
            writer_pos += bytes.len() as u64;
        }
        pad_to_alignment(writer, &mut writer_pos, 4)?;
        pos
    } else {
        0
    };
    let part_hash = compute_part_hash(&tables.partitions);

    let raw_data_off = writer_pos;
    let mut codec = ChunkCodec::new_for(options)?;
    let raw_data_compressed = serialize_and_compress(&tables.raw_data, &mut codec, options)?;
    writer.write_all(&raw_data_compressed)?;
    writer_pos += raw_data_compressed.len() as u64;
    pad_to_alignment(writer, &mut writer_pos, 4)?;

    let group_off = writer_pos;
    let group_compressed = match options.container {
        Container::Rvz => serialize_and_compress(&tables.groups, &mut codec, options)?,
        Container::Wia => {
            let groups: Vec<WiaGroup> = tables
                .groups
                .iter()
                .map(|group| WiaGroup {
                    data_off4: group.data_off4,
                    data_size: group.compressed_size(),
                })
                .collect();
            serialize_and_compress(&groups, &mut codec, options)?
        }
    };
    writer.write_all(&group_compressed)?;
    writer_pos += group_compressed.len() as u64;
    pad_to_alignment(writer, &mut writer_pos, 4)?;

    let wia_file_size = writer_pos;

    let (compr_data, compr_data_len) = codec.compr_data();
    let disc = WiaDisc {
        disc_type,
        compression: codec.compression_id(),
        compr_level: options.level,
        chunk_size: options.chunk_size,
        dhead,
        n_part: tables.partitions.len() as u32,
        part_t_size: crate::nintendo::disc::rvz::format::WIA_PART_SIZE as u32,
        part_off,
        part_hash,
        n_raw_data: tables.raw_data.len() as u32,
        raw_data_off,
        raw_data_size: raw_data_compressed.len() as u32,
        n_groups: tables.groups.len() as u32,
        group_off,
        group_size: group_compressed.len() as u32,
        compr_data_len,
        compr_data,
    };
    let disc_hash = compute_disc_hash(&disc);

    let head = WiaFileHead {
        magic: match options.container {
            Container::Rvz => RVZ_MAGIC,
            Container::Wia => WIA_MAGIC,
        },
        version: WIA_VERSION,
        version_compatible: match options.container {
            Container::Rvz => 0x00030000,
            Container::Wia => 0x00090000,
        },
        disc_size: WIA_DISC_SIZE as u32,
        disc_hash,
        iso_file_size: iso_size,
        wia_file_size,
        file_head_hash: [0u8; 20],
    };
    let file_head_hash = compute_file_head_hash(&head);
    let head_final = WiaFileHead {
        file_head_hash,
        ..head
    };

    writer.flush()?;
    writer.seek(SeekFrom::Start(0))?;
    let mut head_bytes = Vec::with_capacity(WIA_FILE_HEAD_SIZE);
    head_final.write_options(&mut Cursor::new(&mut head_bytes), Endian::Big, ())?;
    writer.write_all(&head_bytes)?;

    let mut disc_bytes = Vec::with_capacity(WIA_DISC_SIZE);
    disc.write_options(&mut Cursor::new(&mut disc_bytes), Endian::Big, ())?;
    writer.write_all(&disc_bytes)?;
    writer.flush()?;

    Ok(wia_file_size)
}

/// Pad the writer forward to the next `alignment`-byte boundary with
/// zero bytes, updating the tracked `writer_pos` in place. Shared
/// by both the raw-chunk and partition-chunk emitters because
/// every group entry stores a `data_off4` that's multiplied by 4
/// on read, so emitting a non-aligned group would corrupt the
/// next group's offset.
///
/// `writer_pos` replaces the previous `writer.stream_position()`
/// call; see [`push_compressed_chunk`] for why.
pub(super) fn pad_to_alignment(
    writer: &mut BufWriter<std::fs::File>,
    writer_pos: &mut u64,
    alignment: u64,
) -> RvzResult<()> {
    let rem = *writer_pos % alignment;
    if rem != 0 {
        let pad = alignment - rem;
        std::io::copy(&mut std::io::repeat(0).take(pad), writer)?;
        *writer_pos += pad;
    }
    Ok(())
}

/// One message sent from an encoder dispatcher to its writer
/// thread. `Bytes` ships a completed chunk's payload; `Pad`
/// requests `n` zero bytes for 4-byte group alignment. Shared
/// between the raw and partition region encoders so both can
/// overlap writes with reads + dispatch via the same channel
/// shape.
pub(super) enum WriteMsg {
    Bytes(Vec<u8>),
    Pad(u32),
}

/// Channel-flavored analogue of [`push_compressed_chunk`]. Updates
/// the group table and tracked `writer_pos` on the dispatcher
/// side, but ships the actual bytes to a writer thread over
/// `write_tx` so `write_all` runs in parallel with the next
/// read/dispatch. Handles all three [`CompressedKind`] variants
/// identically to the direct-writer path.
pub(super) fn push_compressed_chunk_via_channel(
    write_tx: &std::sync::mpsc::SyncSender<WriteMsg>,
    writer_pos: &mut u64,
    groups: &mut Vec<RvzGroup>,
    kind: CompressedKind,
    rvz_packed_size: u32,
) -> RvzResult<()> {
    match kind {
        CompressedKind::AllZero => {
            groups.push(RvzGroup {
                data_off4: 0,
                data_size: 0,
                rvz_packed_size: 0,
            });
        }
        CompressedKind::Compressed(bytes) => {
            debug_assert_eq!(*writer_pos % 4, 0);
            let data_off4 = (*writer_pos / 4) as u32;
            let len = bytes.len();
            groups.push(RvzGroup::new_compressed(
                data_off4,
                len as u32,
                rvz_packed_size,
            ));
            write_tx
                .send(WriteMsg::Bytes(bytes))
                .map_err(|_| RvzError::Custom("writer channel closed".into()))?;
            *writer_pos += len as u64;
            pad_to_alignment_via_channel(write_tx, writer_pos, 4)?;
        }
        CompressedKind::Raw(bytes) => {
            debug_assert_eq!(*writer_pos % 4, 0);
            let data_off4 = (*writer_pos / 4) as u32;
            let len = bytes.len() as u32;
            groups.push(RvzGroup {
                data_off4,
                data_size: len,
                rvz_packed_size,
            });
            write_tx
                .send(WriteMsg::Bytes(bytes))
                .map_err(|_| RvzError::Custom("writer channel closed".into()))?;
            *writer_pos += len as u64;
            pad_to_alignment_via_channel(write_tx, writer_pos, 4)?;
        }
    }
    Ok(())
}

/// Channel-flavored analogue of [`pad_to_alignment`]. Queues a
/// `Pad` message on the writer channel if the tracked position is
/// not aligned, and advances `writer_pos` by the pad amount so
/// subsequent chunks see the correct base offset.
pub(super) fn pad_to_alignment_via_channel(
    write_tx: &std::sync::mpsc::SyncSender<WriteMsg>,
    writer_pos: &mut u64,
    alignment: u64,
) -> RvzResult<()> {
    let rem = *writer_pos % alignment;
    if rem != 0 {
        let pad = alignment - rem;
        write_tx
            .send(WriteMsg::Pad(pad as u32))
            .map_err(|_| RvzError::Custom("writer channel closed".into()))?;
        *writer_pos += pad;
    }
    Ok(())
}

/// Body of the dedicated writer thread used by both region
/// encoders. Drains `write_rx` and writes each message to
/// `writer`, exiting cleanly when the dispatcher drops its
/// sender.
pub(super) fn write_msg_drain_loop(
    writer: &mut BufWriter<std::fs::File>,
    write_rx: std::sync::mpsc::Receiver<WriteMsg>,
) -> RvzResult<()> {
    while let Ok(msg) = write_rx.recv() {
        match msg {
            WriteMsg::Bytes(bytes) => writer.write_all(&bytes)?,
            WriteMsg::Pad(n) => {
                std::io::copy(&mut std::io::repeat(0).take(n as u64), writer)?;
            }
        }
    }
    Ok(())
}

/// Serializes and compresses a metadata table with the container's codec.
fn serialize_and_compress<T>(
    items: &[T],
    codec: &mut ChunkCodec,
    options: EncodeOptions,
) -> RvzResult<Vec<u8>>
where
    T: BinWrite<Args<'static> = ()>,
{
    let mut plain = Vec::new();
    let mut cursor = Cursor::new(&mut plain);
    for item in items {
        item.write_options(&mut cursor, Endian::Big, ())?;
    }
    if options.container == Container::Rvz {
        Ok(zstd::bulk::compress(&plain, options.level)?)
    } else if matches!(codec, ChunkCodec::None) {
        Ok(plain)
    } else {
        codec.compress(&plain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rvz_tables_use_fresh_zstd_contexts() {
        let options = EncodeOptions {
            container: Container::Rvz,
            level: DEFAULT_COMPRESSION_LEVEL,
            chunk_size: DEFAULT_CHUNK_SIZE,
            compression: WiaCompression::None,
        };
        let items = [RvzGroup::new_compressed(100, 123, 0)];
        let mut plain = Vec::new();
        items[0]
            .write_options(&mut Cursor::new(&mut plain), Endian::Big, ())
            .unwrap();
        let expected = zstd::bulk::compress(&plain, options.level).unwrap();
        let mut codec = ChunkCodec::new_for(options).unwrap();
        for _ in 0..2 {
            codec.compress(&[1; 1024]).unwrap();
            assert_eq!(
                serialize_and_compress(&items, &mut codec, options).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn validate_chunk_size_accepts_min_max_and_default() {
        assert!(validate_chunk_size(MIN_CHUNK_SIZE).is_ok());
        assert!(validate_chunk_size(MAX_CHUNK_SIZE).is_ok());
        assert!(validate_chunk_size(DEFAULT_CHUNK_SIZE).is_ok());
    }

    #[test]
    fn validate_chunk_size_rejects_below_min() {
        assert!(matches!(
            validate_chunk_size(MIN_CHUNK_SIZE / 2),
            Err(RvzError::Custom(_))
        ));
    }

    #[test]
    fn validate_chunk_size_rejects_above_max() {
        assert!(matches!(
            validate_chunk_size(MAX_CHUNK_SIZE * 2),
            Err(RvzError::Custom(_))
        ));
    }

    #[test]
    fn validate_chunk_size_rejects_non_power_of_two() {
        let mid = MIN_CHUNK_SIZE + (MIN_CHUNK_SIZE / 2);
        assert!(matches!(validate_chunk_size(mid), Err(RvzError::Custom(_))));
    }

    #[test]
    fn default_options_match_constants() {
        let d = RvzCompressOptions::default();
        assert_eq!(d.chunk_size, DEFAULT_CHUNK_SIZE);
        assert_eq!(d.compression_level, DEFAULT_COMPRESSION_LEVEL);
        assert!(!d.use_rvz_packing);
    }
}
