//! Error type for the PS5 module.

use std::path::PathBuf;

use thiserror::Error;

/// Errors from reading and converting PS5 game folders.
#[derive(Debug, Error)]
pub enum Ps5Error {
    /// Wraps an underlying I/O failure.
    #[error(transparent)]
    Io(#[from] std::io::Error),

    /// Wraps a failed worker task join.
    #[error(transparent)]
    Join(#[from] tokio::task::JoinError),

    /// The input is not the unpacked files of a game.
    #[error(
        "{} is not a PS5 game folder; it needs eboot.bin and sce_sys/param.json, \
         and no sce_sys/param.sfo of a PS4 title",
        .0.display()
    )]
    NotGameFolder(PathBuf),

    /// A ZArchive could not be read or written.
    #[error(transparent)]
    Zar(#[from] crate::zar::ZarError),

    /// The operation was cancelled by the caller.
    #[error("{0}")]
    Cancelled(#[from] crate::util::Cancelled),
}

/// Convenience alias for a [`Result`] with [`Ps5Error`].
pub type Ps5Result<T> = Result<T, Ps5Error>;
