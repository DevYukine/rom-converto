//! Error type for the Xbox 360 Games on Demand writer and reader.

use std::path::PathBuf;

use thiserror::Error;

use crate::microsoft::xdvdfs::XdvdfsError;

/// Errors from the Xbox 360 Games on Demand writer and reader.
#[derive(Debug, Error)]
pub enum GodError {
    #[error(transparent)]
    Xdvdfs(#[from] XdvdfsError),

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Join(#[from] tokio::task::JoinError),

    #[error(transparent)]
    WorkerPool(#[from] crate::util::worker_pool::PoolChannelClosed),

    #[error("image has no root-level default.xex")]
    MissingDefaultXex,

    #[error("source image is truncated: expected at least {expected} bytes, found {actual}")]
    TruncatedImage { expected: u64, actual: u64 },

    #[error("invalid XEX2 executable: {reason}")]
    InvalidXex { reason: &'static str },

    #[error("{} is a symlink; refusing to write through it", .0.display())]
    SymlinkInOutput(PathBuf),

    #[error("{} is not a Games on Demand header", .0.display())]
    NotAHeader(PathBuf),

    #[error("{} holds no Games on Demand header", .0.display())]
    NoHeader(PathBuf),

    #[error("{0}")]
    Cancelled(#[from] crate::util::Cancelled),
}

/// Convenience alias for a [`Result`] with [`GodError`].
pub type GodResult<T> = Result<T, GodError>;
