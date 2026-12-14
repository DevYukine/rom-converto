//! Unified `Read + Seek` source for Wii and GameCube info readers.
//! `.iso` / `.gcm` open as a plain `BufReader<File>`; `.rvz` opens
//! through [`crate::nintendo::disc::rvz::decompress::RvzDiscReader`] and
//! `.wbfs` through [`crate::nintendo::disc::wbfs::WbfsReader`] so that only
//! the groups or blocks actually touched are materialised, capping
//! peak disk + memory at a few MB even for a multi-GB Wii title.

use binrw::{BinRead, Endian};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek};
use std::path::{Path, PathBuf};
use thiserror::Error;

use crate::nintendo::disc::gcz::error::GczError;
use crate::nintendo::disc::gcz::{GczHeader, GczReader};
use crate::nintendo::disc::legacy::{LegacyFormat, detect_legacy_format};
use crate::nintendo::disc::nkit::NkitReader;
use crate::nintendo::disc::nkit::error::NkitError;
use crate::nintendo::disc::nkit::format::NkitHeader;
use crate::nintendo::disc::rvz::decompress::RvzDiscReader;
use crate::nintendo::disc::rvz::error::RvzError;
use crate::nintendo::disc::rvz::format::{WIA_FILE_HEAD_SIZE, WiaDisc, WiaFileHead};
use crate::nintendo::disc::wbfs::WbfsReader;
use crate::nintendo::disc::wbfs::error::WbfsError;
use crate::nintendo::disc::wia::WiaReader;
use crate::nintendo::disc::wia::error::WiaError;
use crate::nintendo::disc::wia::format::{
    WIA_COMPR_BZIP2, WIA_COMPR_LZMA, WIA_COMPR_LZMA2, WIA_COMPR_NONE, WIA_COMPR_PURGE,
};
use crate::util::bytes::cstr_ascii;

/// A disc image source that abstracts over the container format, so
/// callers can read a plain byte stream regardless of whether the file
/// is an ISO, RVZ, WBFS, GCZ, WIA, or NKit container.
pub trait DiscReader: Read + Seek {
    /// Size of the logical (decompressed) disc image in bytes.
    fn logical_size(&self) -> u64;

    /// Name of the underlying container format, for display in info and verify output.
    fn container_name(&self) -> &'static str;

    /// Bytes on disk across every file of a container split over several
    /// files, or `None` when the opened file holds it all.
    fn physical_size(&self) -> Option<u64> {
        None
    }

    /// The container's own header fields, or `None` for a plain image.
    fn details(&self) -> Option<DiscContainerDetails> {
        None
    }
}

/// Header fields of a disc image container, as `info` shows them. Each
/// field is set only by the containers that carry it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct DiscContainerDetails {
    /// RVZ and WIA compression method: `none`, `purge`, `bzip2`, `lzma`,
    /// `lzma2` or `zstd`.
    pub compression: Option<String>,
    /// RVZ and WIA compression level.
    pub compression_level: Option<i32>,
    /// RVZ and WIA chunk size in bytes.
    pub chunk_size: Option<u32>,
    /// GCZ and WBFS block size in bytes.
    pub block_size: Option<u64>,
    /// Files a WBFS image spans, more than one for a split set.
    pub part_count: Option<u32>,
    /// The NKit header of an NKit image.
    pub nkit: Option<NkitDetails>,
}

/// The NKit header of an NKit image.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct NkitDetails {
    /// CRC32 of the original disc image.
    pub source_crc: u32,
    /// Size of the original disc image in bytes.
    pub image_size: u64,
    /// The junk stream ID used in place of the disc's own.
    pub forced_junk_id: Option<String>,
    /// CRC32 of the Wii update partition NKit removed.
    pub update_partition_crc: Option<u32>,
}

impl From<&WiaDisc> for DiscContainerDetails {
    fn from(disc: &WiaDisc) -> Self {
        // The RVZ and WIA readers refuse any other method on open.
        let method = match disc.compression {
            WIA_COMPR_NONE => "none",
            WIA_COMPR_PURGE => "purge",
            WIA_COMPR_BZIP2 => "bzip2",
            WIA_COMPR_LZMA => "lzma",
            WIA_COMPR_LZMA2 => "lzma2",
            5 => "zstd",
            _ => "unknown",
        };
        Self {
            compression: Some(method.to_string()),
            compression_level: Some(disc.compr_level),
            chunk_size: Some(disc.chunk_size),
            ..Self::default()
        }
    }
}

impl From<&GczHeader> for DiscContainerDetails {
    fn from(header: &GczHeader) -> Self {
        Self {
            block_size: Some(header.block_size.into()),
            ..Self::default()
        }
    }
}

impl From<&NkitHeader> for DiscContainerDetails {
    fn from(header: &NkitHeader) -> Self {
        Self {
            nkit: Some(NkitDetails {
                source_crc: header.source_crc,
                image_size: header.image_size,
                forced_junk_id: header.forced_junk_id.map(|id| cstr_ascii(&id)),
                update_partition_crc: Some(header.update_partition_crc).filter(|crc| *crc != 0),
            }),
            ..Self::default()
        }
    }
}

macro_rules! impl_disc_reader {
    ($ty:ty, $name:literal, $size:ident, $header:ident) => {
        impl DiscReader for $ty {
            fn logical_size(&self) -> u64 {
                self.$size()
            }
            fn container_name(&self) -> &'static str {
                $name
            }
            fn details(&self) -> Option<DiscContainerDetails> {
                Some(self.$header().into())
            }
        }
    };
}

impl_disc_reader!(RvzDiscReader, "RVZ", iso_size, disc);
impl_disc_reader!(GczReader, "GCZ", data_size, header);
impl_disc_reader!(WiaReader, "WIA", iso_size, disc);
impl_disc_reader!(NkitReader, "NKit", image_size, header);

impl DiscReader for WbfsReader {
    fn logical_size(&self) -> u64 {
        self.disc_size()
    }
    fn container_name(&self) -> &'static str {
        "WBFS"
    }
    fn physical_size(&self) -> Option<u64> {
        Some(WbfsReader::physical_size(self))
    }
    fn details(&self) -> Option<DiscContainerDetails> {
        Some(DiscContainerDetails {
            block_size: Some(self.block_size()),
            part_count: Some(self.part_count()),
            ..DiscContainerDetails::default()
        })
    }
}

/// A plain `.iso` / `.gcm`: buffered file bytes plus the length taken
/// at open time.
struct IsoFile {
    inner: BufReader<File>,
    size: u64,
}

impl DiscReader for IsoFile {
    fn logical_size(&self) -> u64 {
        self.size
    }
    fn container_name(&self) -> &'static str {
        "ISO"
    }
}

impl Read for IsoFile {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.inner.read(buf)
    }
}

impl Seek for IsoFile {
    fn seek(&mut self, from: std::io::SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(from)
    }
}

/// Error from opening or sizing a disc image. Each container reader's
/// own error is kept whole so callers can match on the cause (and on
/// [`std::io::ErrorKind`]) instead of a flattened string.
#[derive(Debug, Error)]
pub enum DiscInputError {
    #[error("disc_input: {op} {}", path.display())]
    Io {
        op: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error(transparent)]
    BinRw(#[from] binrw::Error),

    #[error(transparent)]
    Rvz(#[from] Box<RvzError>),

    #[error(transparent)]
    Wbfs(#[from] WbfsError),

    #[error(transparent)]
    Gcz(#[from] GczError),

    #[error(transparent)]
    Wia(#[from] Box<WiaError>),

    #[error(transparent)]
    Nkit(#[from] NkitError),
}

impl From<RvzError> for DiscInputError {
    fn from(err: RvzError) -> Self {
        Self::Rvz(Box::new(err))
    }
}

impl From<WiaError> for DiscInputError {
    fn from(err: WiaError) -> Self {
        Self::Wia(Box::new(err))
    }
}

impl From<DiscInputError> for RvzError {
    fn from(err: DiscInputError) -> Self {
        match err {
            DiscInputError::Io { source, .. } => Self::IoError(source),
            DiscInputError::BinRw(e) => Self::BinRWError(e),
            DiscInputError::Rvz(e) => *e,
            DiscInputError::Wbfs(e) => Self::Wbfs(e),
            DiscInputError::Gcz(e) => Self::Gcz(e),
            DiscInputError::Wia(e) => Self::Wia(e),
            DiscInputError::Nkit(e) => Self::Nkit(e),
        }
    }
}

/// Result alias for the disc input helpers.
pub type DiscInputResult<T> = Result<T, DiscInputError>;

fn io_err<'a>(op: &'static str, path: &'a Path) -> impl Fn(std::io::Error) -> DiscInputError + 'a {
    move |source| DiscInputError::Io {
        op,
        path: path.to_path_buf(),
        source,
    }
}

/// Opens `path` as a disc image, detecting the container format from its
/// extension or magic bytes and falling back to a plain file otherwise.
pub fn open_disc_input(path: &Path) -> DiscInputResult<Box<dyn DiscReader>> {
    open_disc_input_with_lookahead(path, usize::MAX)
}

/// Same as [`open_disc_input`], with `lookahead` as the pipeline prefetch
/// bound in groups; `usize::MAX` means unbounded.
pub fn open_disc_input_with_lookahead(
    path: &Path,
    lookahead: usize,
) -> DiscInputResult<Box<dyn DiscReader>> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());

    if matches!(ext.as_deref(), Some("rvz")) || is_magic(path, &[b'R', b'V', b'Z', 0x01]) {
        return Ok(Box::new(RvzDiscReader::open(path)?));
    }

    if matches!(ext.as_deref(), Some("wbfs")) || is_magic(path, b"WBFS") {
        return Ok(Box::new(WbfsReader::open(path)?));
    }

    match detect_legacy_format(path).unwrap_or(None) {
        Some(LegacyFormat::Gcz) => {
            return Ok(Box::new(GczReader::open_with_lookahead(path, lookahead)?));
        }
        Some(LegacyFormat::Wia) => {
            return Ok(Box::new(WiaReader::open_with_lookahead(path, lookahead)?));
        }
        Some(LegacyFormat::NkitIso) => {
            return Ok(Box::new(NkitReader::open_with_lookahead(path, lookahead)?));
        }
        Some(LegacyFormat::NkitGcz) => {
            let gcz = GczReader::open_with_lookahead(path, lookahead)?;
            return Ok(Box::new(NkitReader::from_source_with_lookahead(
                gcz, lookahead,
            )?));
        }
        None => {}
    }

    let file = File::open(path).map_err(io_err("open", path))?;
    let size = file.metadata().map_err(io_err("stat", path))?.len();
    Ok(Box::new(IsoFile {
        inner: BufReader::with_capacity(4 * 1024 * 1024, file),
        size,
    }))
}

/// Logical (decompressed) size of the disc image at `path`, read from
/// container headers alone. Progress totals use this instead of
/// [`open_disc_input`], which parses the full group tables and, for
/// NKit, builds the whole restore plan.
pub fn disc_size_of(path: &Path) -> DiscInputResult<u64> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());

    if matches!(ext.as_deref(), Some("rvz")) || is_magic(path, &[b'R', b'V', b'Z', 0x01]) {
        let mut head_bytes = [0u8; WIA_FILE_HEAD_SIZE];
        File::open(path)
            .and_then(|mut f| f.read_exact(&mut head_bytes))
            .map_err(io_err("read RVZ head", path))?;
        let head = WiaFileHead::read_options(&mut Cursor::new(&head_bytes[..]), Endian::Big, ())?;
        return Ok(head.iso_file_size);
    }

    if matches!(ext.as_deref(), Some("wbfs")) || is_magic(path, b"WBFS") {
        return Ok(WbfsReader::open(path)?.disc_size());
    }

    match detect_legacy_format(path).unwrap_or(None) {
        Some(LegacyFormat::Gcz) => Ok(GczReader::data_size_of(path)?),
        Some(LegacyFormat::Wia) => Ok(WiaReader::iso_size_of(path)?),
        Some(LegacyFormat::NkitIso) => Ok(NkitReader::image_size_of(path)?),
        Some(LegacyFormat::NkitGcz) => {
            let dhead = crate::nintendo::disc::gcz::gcz_logical_prefix(path, 0x440)?;
            Ok(crate::nintendo::disc::nkit::format::NkitHeader::parse(&dhead)?.image_size)
        }
        None => Ok(std::fs::metadata(path).map_err(io_err("stat", path))?.len()),
    }
}

/// True when `path` opens with `magic`. A short or unreadable file
/// simply does not match, leaving detection to the next candidate.
fn is_magic(path: &Path, magic: &[u8; 4]) -> bool {
    let mut buf = [0u8; 4];
    File::open(path)
        .and_then(|mut f| f.read_exact(&mut buf))
        .is_ok()
        && buf == *magic
}
