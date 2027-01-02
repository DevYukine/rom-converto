//! Errors from converting a GBA ROM to a Virtual Console CIA.

use std::path::PathBuf;

use thiserror::Error;

use super::rom::GbaSaveType;

/// Errors from converting a GBA ROM to a Virtual Console CIA.
#[derive(Debug, Error)]
pub enum GbaToCiaError {
    /// Wraps an underlying I/O failure.
    #[error(transparent)]
    Io(#[from] std::io::Error),

    /// The restore footer of a trimmed ROM could not be read.
    #[error(transparent)]
    Trim(#[from] crate::trim::TrimError),

    /// The ROM, or the one its restore footer describes, has this many bytes,
    /// more than the largest cartridge.
    #[error("GBA ROM of {0} bytes is larger than the largest cartridge (32 MiB)")]
    TooLarge(u64),

    /// The ROM has this many bytes, fewer than the cartridge header.
    #[error("GBA ROM of {0} bytes is shorter than the 192-byte cartridge header")]
    TooShort(u64),

    /// The input has no GBA cartridge header.
    #[error("not a GBA ROM: {0:#}")]
    InvalidHeader(anyhow::Error),

    /// No save type has this name.
    #[error(
        "unknown save type {0:?}; use none, eeprom-4k, eeprom-64k, sram, flash-512k, or flash-1m"
    )]
    UnknownSaveType(String),

    /// A clock was requested with a save type that cannot have one.
    #[error("the clock (RTC) needs a flash save type, not {}", .0.as_str())]
    ClockNeedsFlash(GbaSaveType),

    /// The title ID is malformed or outside the range for such titles.
    #[error(
        "invalid title ID {0:?}; use 16 hex digits from 0004000000030000 to \
         000400000FFFFF00 that end in 00"
    )]
    InvalidTitleId(String),

    /// The title is empty or only whitespace.
    #[error("the title is empty")]
    EmptyTitle,

    /// An image given for the icon or banner cannot be read.
    #[error("{path}: cannot read the image: {source}")]
    ReadImage {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// An image given for the icon or banner is not a PNG or JPEG the decoder
    /// can read.
    #[error("{path}: not a readable PNG or JPEG image: {source}")]
    InvalidImage {
        path: PathBuf,
        #[source]
        source: image::ImageError,
    },
}

/// Convenience alias for a [`Result`] with [`GbaToCiaError`].
pub type GbaToCiaResult<T> = Result<T, GbaToCiaError>;
