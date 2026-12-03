use thiserror::Error;

use crate::util::Cancelled;

/// Errors from reading, writing, or verifying a NUP container.
#[derive(Debug, Error)]
pub enum NupError {
    #[error(transparent)]
    Io(std::io::Error),

    #[error("{0}")]
    Cancelled(#[from] Cancelled),

    #[error("not a NUP v1 file")]
    NotNup,

    #[error("NUP table of contents does not match its SHA-256")]
    TocHashMismatch,

    #[error("NUP structure is invalid: {0}")]
    Malformed(&'static str),

    #[error("NUP exceeds a limit: {0}")]
    LimitExceeded(&'static str),

    #[error("NUP package kind {0} is not supported")]
    UnsupportedKind(u8),

    #[error("NUP file uses unknown codec {0}")]
    UnknownCodec(u8),

    #[error("NUP entry name {0:?} is not a safe file name")]
    UnsafeName(String),

    #[error("NUP directory entry {0:?} is duplicated or out of order")]
    DuplicateName(String),

    #[error("NUP file {0:?} does not decode to its stored size and SHA-256")]
    FileCorrupt(String),

    #[error("NUP meta block is invalid: {0}")]
    InvalidMeta(&'static str),

    #[error("NUP package set is invalid: {0}")]
    InvalidPackages(&'static str),

    #[error("tree path {0:?} is declared twice or collides with another entry")]
    DuplicatePath(String),

    #[error("file id does not belong to this NUP writer")]
    UnknownFileId,

    #[error("source for {path:?} is not {expected} bytes long")]
    SizeMismatch { path: String, expected: u64 },

    #[error("file {0:?} was already written")]
    AlreadyWritten(String),

    #[error("no file written so far has the given digest")]
    UnknownDigest,

    #[error("file {0:?} was declared but never written")]
    Unwritten(String),
}

/// Keeps the [`Cancelled`] marker and NUP errors that crossed an
/// [`std::io::Read`] boundary as their own variants.
impl From<std::io::Error> for NupError {
    fn from(err: std::io::Error) -> Self {
        match err.get_ref() {
            Some(inner) if inner.is::<Cancelled>() => Self::Cancelled(Cancelled),
            Some(inner) if inner.is::<NupError>() => *err
                .into_inner()
                .and_then(|inner| inner.downcast().ok())
                .expect("payload was checked to be a NupError"),
            _ => Self::Io(err),
        }
    }
}

/// Convenience alias for results returned by the NUP module.
pub type NupResult<T> = Result<T, NupError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_survives_io_and_anyhow() {
        let err = NupError::from(std::io::Error::other(Cancelled));
        assert!(matches!(err, NupError::Cancelled(_)));
        assert!(Cancelled::in_chain(&anyhow::Error::from(err)));
    }

    #[test]
    fn nup_error_survives_io_boundary() {
        let io = std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            NupError::FileCorrupt("a".into()),
        );
        assert!(matches!(NupError::from(io), NupError::FileCorrupt(_)));
    }
}
