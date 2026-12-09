//! Error type for the Wii U (WUP) pipeline: NUS decryption, disc
//! reading, ZArchive read/write, and the loadiine/NUS/disc info paths.

use std::path::PathBuf;

use thiserror::Error;

use crate::zar::ZarError;

/// Error type covering every stage of Wii U title handling: NUS layout
/// discovery, ticket/TMD/FST parsing, AES decryption, disc partition
/// reading, and ZArchive read/write.
#[derive(Debug, Error)]
pub enum WupError {
    #[error(transparent)]
    IoError(#[from] std::io::Error),

    #[error(transparent)]
    JoinError(#[from] tokio::task::JoinError),

    #[error(transparent)]
    Zar(#[from] ZarError),

    #[error(transparent)]
    NoEmbeddedKeys(#[from] crate::util::embedded_keys::NoEmbeddedKeys),

    #[error("invalid zstd compression level {level}: must be in the range {min}..={max}")]
    InvalidCompressionLevel { level: i32, min: i32, max: i32 },

    #[error("path is empty or malformed: {0:?}")]
    InvalidPath(String),

    #[error("title directory is neither loadiine nor NUS layout: {0}")]
    UnrecognizedTitleDirectory(PathBuf),

    #[error("missing required file: {0}")]
    MissingRequiredFile(PathBuf),

    #[error("could not parse title metadata from {0}")]
    InvalidAppXml(PathBuf),

    #[error("ticket is malformed")]
    InvalidTicket,

    #[error("title metadata (TMD) is malformed")]
    InvalidTmd,

    #[error("FST section is malformed")]
    InvalidFst,

    #[error("the title has no ticket and no embedded keys to derive its title key")]
    NoTicketNoKeys(#[source] crate::util::embedded_keys::NoEmbeddedKeys),

    #[error("the title has no ticket and the key derived from the title ID does not decrypt it")]
    DerivedTitleKeyWrong,

    #[error("unknown common key index {0}")]
    InvalidCommonKeyIndex(u8),

    #[error("failed to decrypt title key")]
    TitleKeyDecryptFailed,

    #[error("TMD references content id {content_id:#010x} which is not in the title directory")]
    ContentNotFound { content_id: u32 },

    #[error("content encryption mode is not supported")]
    UnsupportedContentMode,

    #[error("AES operation failed: {0}")]
    AesError(String),

    #[error(transparent)]
    Keys(#[from] crate::keys::KeysError),

    #[error(
        "no Wii U disc key that decrypts {} was found; add <name>.key or game.key beside it, list it in wiiu_disc.keys or keys.txt, or pass --key",
        .0.display()
    )]
    DiscKeyMissing(PathBuf),

    #[error("no disc key in {} decrypts this Wii U disc", .0.display())]
    DiscKeyNotInFile(PathBuf),

    #[error("disc key did not decrypt the partition table; wrong key?")]
    DiscKeyWrong,

    #[error("unsupported disc container format: {0}")]
    UnsupportedDiscFormat(PathBuf),

    #[error("{0} is already a WUX image")]
    AlreadyWux(PathBuf),

    #[error("disc contains no GM (game) partition")]
    NoGamePartitionFound,

    #[error("disc image is truncated: expected {expected} bytes, got {actual}")]
    DiscTruncated { expected: u64, actual: u64 },

    #[error("partition header missing or corrupt")]
    InvalidPartitionHeader,

    /// Virtual file extends past the decrypted cluster bytes. Update
    /// titles that describe the merged game but only ship delta
    /// clusters hit this; the NUS orchestrator skips the file so a
    /// stacked base `.wua` can fill it in.
    #[error(
        "file {path:?} (cluster {cluster_index}) extends past the cluster's available bytes; likely inherited from another title"
    )]
    FileInheritedFromOtherTitle { path: String, cluster_index: u16 },

    #[error("invalid ZArchive: {0}")]
    InvalidZArchive(String),

    #[error("{0}")]
    Cancelled(#[from] crate::util::Cancelled),

    /// The worker pool's channel closed before the task could be submitted.
    #[error(transparent)]
    WorkerPoolClosed(#[from] crate::util::worker_pool::PoolChannelClosed),

    /// The worker pool's writer thread panicked.
    #[error("worker pool writer thread panicked")]
    WorkerPoolPanic,
}

/// Result alias used throughout the `wup` module.
pub type WupResult<T> = Result<T, WupError>;
