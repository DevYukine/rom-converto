//! Error type for the GBA and DS trim module.

use thiserror::Error;

/// Errors from trimming and untrimming GBA and DS cartridge ROMs.
#[derive(Debug, Error)]
pub enum TrimError {
    /// Wraps an underlying I/O failure.
    #[error(transparent)]
    Io(#[from] std::io::Error),

    /// Wraps a failed worker task join.
    #[error(transparent)]
    Join(#[from] tokio::task::JoinError),

    /// The input to trim already ends in a restore footer.
    #[error("ROM is already trimmed")]
    AlreadyTrimmed,

    /// The input to trim ends in data, or in less padding than the footer
    /// takes up.
    #[error("ROM has no padding to trim")]
    NothingToTrim,

    /// The input to restore has no footer and already has its full size.
    #[error("ROM is already full size")]
    NotTrimmed,

    /// The input has neither a GBA nor a DS cartridge header.
    #[error("not a GBA or DS cartridge ROM: the header has no valid Nintendo logo")]
    UnknownCartridge,

    /// A DS ROM without a footer ends before the data its header describes,
    /// whose size in bytes this carries.
    #[error("DS ROM is incomplete: its header describes {0} bytes of data")]
    Incomplete(u64),

    /// The input, or the ROM its footer describes, has this many bytes, more
    /// than the largest cartridge.
    #[error("ROM of {0} bytes is larger than the largest cartridge (512 MiB)")]
    TooLarge(u64),

    /// The output ROM already exists and no overwrite was requested.
    #[error("output already exists; pass --on-conflict overwrite to replace it")]
    OutputAlreadyExists,

    /// The operation was cancelled by the caller.
    #[error("{0}")]
    Cancelled(#[from] crate::util::Cancelled),
}

/// Convenience alias for a [`Result`] with [`TrimError`].
pub type TrimResult<T> = Result<T, TrimError>;
