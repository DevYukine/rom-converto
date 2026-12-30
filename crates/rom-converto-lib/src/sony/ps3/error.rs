//! Error type for the PS3 module.

use std::path::PathBuf;

use thiserror::Error;

/// Errors from reading and converting PS3 discs and disc folders.
#[derive(Debug, Error)]
pub enum Ps3Error {
    /// Wraps an underlying I/O failure.
    #[error(transparent)]
    Io(#[from] std::io::Error),

    /// Wraps a failed worker task join.
    #[error(transparent)]
    Join(#[from] tokio::task::JoinError),

    /// The output ISO already exists and no overwrite was requested.
    #[error("output already exists; pass --on-conflict overwrite to replace it")]
    OutputAlreadyExists,

    /// The sector 0 region table is malformed or internally inconsistent.
    #[error("invalid PS3 region table: {0}")]
    InvalidRegionTable(String),

    /// A `PS3_DISC.SFB` (`.SFB`) blob is malformed or truncated.
    #[error("invalid PS3 PS3_DISC.SFB: {0}")]
    InvalidSfb(String),

    /// A disc key file could not be read.
    #[error(transparent)]
    Keys(#[from] crate::keys::KeysError),

    /// No disc key file or embedded entry exists for the input ISO.
    #[error(
        "no PS3 disc key found for {}; add a .dkey or .key beside it, list it in ps3_disc.keys or pass --key",
        .0.display()
    )]
    KeyMissing(PathBuf),

    /// No key in the file passed with `--key` matches the disc.
    #[error("no disc key in {} matches this PS3 disc", .0.display())]
    KeyNotInFile(PathBuf),

    /// Without the probe, disc key lists name the disc with different keys.
    #[error(
        "several different PS3 disc keys are listed for this disc; run without --skip-probe so each is checked"
    )]
    AmbiguousKey,

    /// The input holds no encrypted sectors, so there is nothing to do.
    #[error("PS3 ISO is already decrypted")]
    AlreadyDecrypted,

    /// The disc key did not turn any sampled encrypted sector into
    /// plausible plaintext, or left a file without its clear magic.
    #[error("PS3 disc key does not match this ISO")]
    KeyMismatch,

    /// Some encrypted regions are already decrypted and others are not, so
    /// neither compressing as is nor decrypting yields the disc.
    #[error("PS3 ISO is partly decrypted; start again from the original dump")]
    PartlyDecrypted,

    /// The ISO still holds encrypted content, or carries the 3k3y
    /// encryption marker without a valid region table, and decryption was
    /// not requested.
    #[error(
        "PS3 ISO is still encrypted; pass --decrypt to decrypt it while compressing, or run ps3 decrypt first"
    )]
    StillEncrypted,

    /// The input folder is not the unpacked files of a disc.
    #[error(
        "{} is not a PS3 disc folder; pick the folder that holds PS3_DISC.SFB and PS3_GAME",
        .0.display()
    )]
    NotDiscFolder(PathBuf),

    /// A ZArchive could not be read or written.
    #[error(transparent)]
    Zar(#[from] crate::zar::ZarError),

    /// The worker pool's channel closed before the task could be submitted.
    #[error(transparent)]
    WorkerPoolClosed(#[from] crate::util::worker_pool::PoolChannelClosed),

    /// The operation was cancelled by the caller.
    #[error("{0}")]
    Cancelled(#[from] crate::util::Cancelled),
}

/// Convenience alias for a [`Result`] with [`Ps3Error`].
pub type Ps3Result<T> = Result<T, Ps3Error>;
