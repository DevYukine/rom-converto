//! Error type for `.x1z` containers and Xbox One / Series X|S dump folders.

use std::path::{Path, PathBuf};

use thiserror::Error;

/// Errors from packing, reading, and inspecting `.x1z` files.
#[derive(Debug, Error)]
pub enum X1zError {
    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Join(#[from] tokio::task::JoinError),

    #[error(transparent)]
    WorkerPool(#[from] crate::util::worker_pool::PoolChannelClosed),

    #[error("{0}")]
    Cancelled(#[from] crate::util::Cancelled),

    #[error(
        "{} is not an Xbox One or Xbox Series X|S dump folder: it holds no AppxManifest.xml or MicrosoftGame.Config",
        .0.display()
    )]
    NotADump(PathBuf),

    #[error("{} holds several packages; use the folder of one package", .0.display())]
    SeveralPackages(PathBuf),

    #[error("cannot read the package manifest: {0}")]
    Manifest(String),

    #[error("invalid zstd compression level {level}: must be in the range {min}..={max}")]
    InvalidCompressionLevel { level: i32, min: i32, max: i32 },

    #[error("the output {} is inside the input folder; choose another location", .0.display())]
    OutputInsideInput(PathBuf),

    #[error("cannot pack {}: {reason}", path.display())]
    UnsupportedEntry { path: PathBuf, reason: &'static str },

    #[error(
        "cannot pack both {} and {}: their names differ only in case",
        first.display(),
        second.display()
    )]
    NameCollision { first: PathBuf, second: PathBuf },

    #[error("{} changed while it was being packed", .0.display())]
    InputChanged(PathBuf),

    #[error("this folder holds too many files for one .x1z file")]
    DumpTooLarge,

    #[error("not an .x1z file")]
    BadMagic,

    #[error("both copies of the .x1z header are damaged")]
    BadHeader,

    #[error(
        "the .x1z header declares {declared} bytes, but the file has {actual}; it is truncated or damaged"
    )]
    SizeMismatch { declared: u64, actual: u64 },

    #[error("unsupported .x1z format version {major}.{minor}")]
    UnsupportedVersion { major: u16, minor: u16 },

    #[error("this .x1z file uses {0}, which is not supported")]
    UnsupportedFeature(String),

    #[error(
        "this .x1z file is an update, which only holds changes to a base game; only base game and DLC files are supported"
    )]
    Update,

    #[error(
        "this .x1z file is a bundle of several packages; only base game and DLC files are supported"
    )]
    Bundle,

    #[error("damaged .x1z file: {0}")]
    Corrupt(String),

    #[error("{path:?} is damaged in the .x1z file: {reason}")]
    DamagedFile { path: String, reason: String },

    #[error("cannot extract {path:?}: this system does not allow the name")]
    UnsafePath { path: String },

    #[error(
        "cannot extract {path:?}: another file of the archive has the same name on this volume"
    )]
    OutputCollision { path: String },
}

/// Convenience alias for a [`Result`] with [`X1zError`].
pub type X1zResult<T> = Result<T, X1zError>;

/// Shorthand for the [`X1zError::Corrupt`] a failed bounds or layout check returns.
pub(super) fn corrupt(reason: impl Into<String>) -> X1zError {
    X1zError::Corrupt(reason.into())
}

/// Adds the path to an I/O error. The path can hold a name from a container,
/// whose control characters must not reach a terminal.
pub(super) fn at(path: &Path, err: std::io::Error) -> X1zError {
    let path = path.display().to_string();
    let path = path.replace(char::is_control, "\u{fffd}");
    std::io::Error::new(err.kind(), format!("{path}: {err}")).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_io_error_names_the_path_without_control_characters() {
        let err = std::io::Error::other("no space");
        let message = at(Path::new("out/a\u{1b}[2J.bin"), err).to_string();
        assert_eq!(message, "out/a\u{fffd}[2J.bin: no space");
    }
}
