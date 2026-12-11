//! Error type for the CHD module.

use crate::disc::cd::MAX_TRACKS;
use crate::disc::chd::DiscMode;
use crate::disc::chd::compression::ChdCodec;
use crate::disc::cue::error::CueError;
use std::path::PathBuf;
use thiserror::Error;

/// Errors from CHD creation, extraction, and verification.
#[derive(Debug, Error)]
pub enum ChdError {
    /// Wraps an underlying I/O failure.
    #[error(transparent)]
    IoError(#[from] std::io::Error),

    /// Wraps a failed worker task join.
    #[error(transparent)]
    JoinError(#[from] tokio::task::JoinError),

    /// Wraps a binary read/write failure from the `binrw` layer.
    #[error(transparent)]
    BinRWError(#[from] binrw::Error),

    /// Wraps a CUE sheet parsing or validation failure.
    #[error(transparent)]
    CueError(#[from] CueError),

    /// Wraps a PS3 ISO failure: still encrypted, no usable disc key, or a
    /// bad region table.
    #[error(transparent)]
    Ps3(#[from] crate::sony::ps3::Ps3Error),

    /// CD mode was forced for a PS3 ISO, which only compresses to DVD mode.
    #[error("PS3 ISOs compress to DVD-mode CHD only; drop --cd")]
    Ps3NeedsDvdMode,

    /// The output CHD file already exists and no overwrite was requested.
    #[error("output already exists; pass --on-conflict overwrite to replace it")]
    ChdFileAlreadyExists,

    /// The CUE sheet does not reference any files to compress.
    #[error("no files are referenced in the CUE sheet")]
    NoFileReferencedInCueSheet,

    /// The computed hunk size for the CHD data is not valid.
    #[error("invalid hunk size for CHD data")]
    InvalidHunkSize,

    /// The raw ISO input size is not a multiple of the 2048-byte sector size.
    #[error(
        "input size {size} is not a multiple of 2048; not a 2048-byte-sector image \
         (raw 2352-byte CD dumps need bin/cue input)"
    )]
    IsoNotSectorAligned { size: u64 },

    /// A `.cue` or `.gdi` input was given with `--dvd`, which needs a flat `.iso` instead.
    #[error(
        "DVD mode needs a flat .iso input; a .cue or .gdi sheet describes a CD or GD-ROM layout, drop --dvd"
    )]
    DvdModeNeedsIso,

    /// A cue track whose sector width is not 2352 bytes; the CD ingest
    /// reads a uniform raw-sector bin.
    #[error(
        "cue track type {cue_type} is not a 2352-byte raw track; convert from a raw bin/cue \
         dump (or a flat .iso for 2048-byte data discs)"
    )]
    UnsupportedCueTrackWidth { cue_type: &'static str },

    /// A cue FILE that is not `BINARY`; WAVE/MP3/AIFF tracks carry
    /// container headers rather than raw sectors.
    #[error("cue FILE {filename} is not BINARY; only raw bin tracks can be compressed to CHD")]
    UnsupportedCueFileType { filename: String },

    /// A cue track whose INDEX boundaries leave it no frames.
    #[error("cue track {track} has no frames; check its INDEX lines")]
    EmptyCueTrack { track: u8 },

    /// A cue track without an INDEX 01 line, which every track needs.
    #[error("cue track {track} has no INDEX 01 line")]
    CueTrackMissingIndex01 { track: u8 },

    /// The CUE sheet has FILE entries but no TRACK.
    #[error("no tracks are defined in the CUE sheet")]
    NoTrackInCueSheet,

    /// A cue sheet with both GD-ROM density-area markers whose tracks
    /// cannot be laid out as a GD-ROM.
    #[error("unsupported GD-ROM cue sheet: {0}")]
    UnsupportedGdCue(String),

    /// A `.gdi` sheet that cannot be read or does not describe a
    /// complete, in-order track list.
    #[error("invalid gdi sheet: {0}")]
    InvalidGdi(String),

    /// A `.gdi` sheet declaring more tracks than a disc can hold.
    #[error("gdi sheet declares {declared} tracks; at most {MAX_TRACKS} are allowed")]
    TooManyGdiTracks { declared: usize },

    /// A `.gdi` track whose type and sector size pair is not one the
    /// format defines (data 2352, data 2048, audio 2352).
    #[error(
        "gdi track {track} has type {track_type} with {sector_size}-byte sectors; only data \
         (4) tracks of 2352 or 2048 bytes and audio (0) tracks of 2352 bytes can be compressed"
    )]
    UnsupportedGdiTrack {
        track: u32,
        track_type: u32,
        sector_size: u32,
    },

    /// A `.gdi` track whose file holds no whole sector.
    #[error("gdi track {track} has no frames; its file holds no whole sector")]
    EmptyGdiTrack { track: u32 },

    /// A `.gdi` track file that cannot be opened or measured.
    #[error("cannot read gdi track {track} file {filename:?}: {error}")]
    GdiTrackFile {
        track: u32,
        filename: String,
        error: std::io::Error,
    },

    /// A `.gdi` track that starts before the previous track ends.
    #[error("gdi track {track} starts before the previous track ends; check its LBA")]
    GdiTrackOverlap { track: u32 },

    /// Compressing a CHD map hunk failed.
    #[error("CHD map compression failed")]
    MapCompressionError,

    /// Decompressing a CHD map hunk failed.
    #[error("CHD map decompression failed")]
    MapDecompressionError,

    /// The CHD file is not version 5, the only version this operation handles.
    #[error("unsupported CHD version: expected V5, run `chd migrate` to convert a V1-V4 CHD")]
    UnsupportedChdVersion,

    /// A V1-V4 CHD header failed one of the reference validity checks.
    #[error("invalid CHD v{version} header: {reason}")]
    InvalidLegacyHeader { version: u8, reason: String },

    /// A V1-V4 map entry uses a hunk type this crate does not decode.
    #[error("unsupported CHD v1-v4 map entry type: {0}")]
    UnsupportedLegacyMapEntry(u8),

    /// A decompressed V1-V4 hunk's CRC-32 does not match the map entry.
    #[error("CRC-32 mismatch for hunk {hunk}: expected {expected:#010x}, got {actual:#010x}")]
    LegacyHunkCrcMismatch {
        hunk: u32,
        expected: u32,
        actual: u32,
    },

    /// A migrate target is already the version it would be migrated to.
    #[error("CHD is already version 5")]
    ChdAlreadyV5,

    /// The CHD map references a compression codec this crate does not implement.
    #[error("unknown compression codec: {0:02x?}")]
    UnknownCompressionCodec([u8; 4]),

    /// A decompressed hunk's CRC does not match the value stored in the CHD map.
    #[error("CRC mismatch for hunk {hunk}: expected {expected:#06x}, got {actual:#06x}")]
    HunkCrcMismatch {
        hunk: u32,
        expected: u16,
        actual: u16,
    },

    /// A decompressed hunk's SHA-1 does not match the value stored in the CHD map.
    #[error("SHA-1 mismatch: expected {expected}, got {actual}")]
    Sha1Mismatch { expected: String, actual: String },

    /// A decompressed hunk's byte length does not match the size recorded in the header.
    #[error("decompression produced wrong size: expected {expected}, got {actual}")]
    DecompressionSizeMismatch { expected: usize, actual: usize },

    /// The CHD file declares a parent CHD, which this crate does not support.
    #[error("parent CHD references are not supported")]
    ParentChdNotSupported,

    /// The CD track metadata embedded in the CHD could not be parsed.
    #[error("invalid CHD track metadata: {0}")]
    InvalidTrackMetadata(String),

    /// The worker pool's channel closed before the task could be submitted.
    #[error(transparent)]
    WorkerPoolClosed(#[from] crate::util::worker_pool::PoolChannelClosed),

    /// The worker pool's writer thread panicked.
    #[error("worker pool writer thread panicked")]
    WorkerPoolPanic,

    /// The operation was cancelled by the caller.
    #[error("{0}")]
    Cancelled(#[from] crate::util::Cancelled),

    /// A codec list named a codec the reference implementation does not have.
    #[error("unknown compression codec name: {0}")]
    UnknownCodecName(String),

    /// A codec list was empty; at least one codec is required.
    #[error("codec list must not be empty")]
    EmptyCodecList,

    /// A codec list has more entries than a CHD header's 4 compressor slots.
    #[error("codec list has {0} entries; a CHD header supports at most 4")]
    TooManyCodecs(usize),

    /// A codec list names the same codec more than once.
    #[error("duplicate codec in list: {0}")]
    DuplicateCodec(ChdCodec),

    /// A CD-only codec (cdzl/cdzs/cdlz/cdfl) was requested for a DVD-mode CHD.
    #[error("{0} is a CD-only codec and cannot be used for a DVD-mode CHD")]
    CdCodecOnDvd(ChdCodec),

    /// A `--level` value outside the accepted compression level range.
    #[error("compression level {0} out of range 1..=22")]
    InvalidCompressionLevel(i32),

    /// A compressed hunk is shorter than its header or length fields require.
    #[error("malformed compressed hunk: truncated or corrupt")]
    MalformedHunk,

    /// Wraps an AVI parse failure from the laserdisc reader.
    #[error("laserdisc AVI error: {0}")]
    LdAviError(#[from] anyhow::Error),

    /// `--mode ld` was given with a non-`.avi` input.
    #[error("LD mode needs a .avi input")]
    LdModeNeedsAvi,

    /// `--mode cd`/`--mode dvd` was given with an `.avi` input.
    #[error("{0:?} mode cannot be used with a .avi input; laserdisc AVIs need LD mode")]
    AviNeedsLdMode(DiscMode),

    /// LD mode does not accept a codec, level, or hunk-size override;
    /// the `avhu` codec and per-field hunk size are fixed by the AVI.
    #[error("LD mode does not support overriding {knob}")]
    LdRejectsOverride { knob: &'static str },

    /// Extracting a laserdisc (`AVAV`-tagged) CHD is not implemented.
    #[error("LaserDisc CHDs cannot be extracted yet")]
    LdExtractionUnsupported,

    /// A CD-mode CHD was given an output path other than a cue sheet.
    #[error("{} is not a .cue path; a CD-mode CHD extracts to a .cue sheet with its .bin beside it", .0.display())]
    CdExtractNeedsCue(PathBuf),

    /// A DVD-mode CHD was given a cue sheet or CHD as its output path.
    #[error("{} is not an image path; a DVD-mode CHD extracts to a single flat image such as .iso, not .cue or .chd", .0.display())]
    DvdExtractNeedsImage(PathBuf),
}

/// Convenience alias for a [`Result`] with [`ChdError`].
pub type ChdResult<T> = Result<T, ChdError>;
