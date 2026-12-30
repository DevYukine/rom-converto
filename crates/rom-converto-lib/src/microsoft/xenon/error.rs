//! Error type for the Xbox 360 (xenon) ISO/ZArchive pipeline.

use thiserror::Error;

use crate::microsoft::xdvdfs::XdvdfsError;
use crate::zar::format::ZarError;

/// Errors from the Xbox 360 (Xenon) ISO/ZArchive pipeline.
#[derive(Debug, Error)]
pub enum XenonError {
    #[error(transparent)]
    Xdvdfs(#[from] XdvdfsError),

    #[error(transparent)]
    Zar(#[from] ZarError),

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Join(#[from] tokio::task::JoinError),

    #[error("{0}")]
    Cancelled(#[from] crate::util::Cancelled),
}

/// Convenience alias for a [`Result`] with [`XenonError`].
pub type XenonResult<T> = Result<T, XenonError>;
