use thiserror::Error;

use crate::nintendo::nx::error::NxError;
use crate::util::worker_pool::PoolChannelClosed;

/// Errors from reading, writing, or verifying an NX archive.
#[derive(Debug, Error)]
pub enum NxarError {
    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    WorkerPoolClosed(#[from] PoolChannelClosed),

    #[error("{0}")]
    Cancelled(#[from] crate::util::Cancelled),

    /// The archive breaks a structural rule of the spec.
    #[error("invalid NX archive: {0}")]
    Format(String),

    /// A hash or CRC does not match the bytes it covers.
    #[error("NX integrity check failed: {0}")]
    Integrity(String),

    /// The archive uses a version, feature, or required extension this
    /// reader does not implement.
    #[error("unsupported NX archive: {0}")]
    Unsupported(String),

    /// A count or size is above the spec limits or this reader's budget.
    #[error("NX archive exceeds a limit: {0}")]
    Limit(String),

    /// The writer was given data it cannot store.
    #[error("cannot write NX archive: {0}")]
    InvalidInput(String),
}

/// Convenience alias for a `Result` with [`NxarError`].
pub type NxarResult<T> = Result<T, NxarError>;

/// Keeps the cancellation marker when an NX file storage read fails inside
/// the NCA readers, which speak [`NxError`].
impl From<NxarError> for NxError {
    fn from(e: NxarError) -> Self {
        match e {
            NxarError::Cancelled(c) => Self::Cancelled(c),
            NxarError::Io(e) => Self::IoError(e),
            other => Self::IoError(std::io::Error::new(std::io::ErrorKind::InvalidData, other)),
        }
    }
}

pub(crate) fn format_err(msg: impl Into<String>) -> NxarError {
    NxarError::Format(msg.into())
}

pub(crate) fn input_err(msg: impl Into<String>) -> NxarError {
    NxarError::InvalidInput(msg.into())
}
