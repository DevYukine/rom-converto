//! Error type for the PS4 conversions.

use thiserror::Error;

/// Errors from packing a PS4 `.pkg` or title folder into a ZArchive, and
/// from reading one back.
#[derive(Debug, Error)]
pub enum Ps4Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Join(#[from] tokio::task::JoinError),

    #[error(transparent)]
    Zar(#[from] crate::zar::format::ZarError),

    /// The container header or entry table does not parse.
    #[error("{0:#}")]
    Container(anyhow::Error),

    #[error("this is not a PS4 .pkg; PSP, PS3, PS Vita and PS5 packages are not supported here")]
    NotPs4,

    #[error(
        "{} is not a PS4 title: it needs sce_sys/param.sfo of a PS4 game, update or add-on inside", .0.display()
    )]
    NotTitleFolder(std::path::PathBuf),

    /// The header states a larger package than the file holds.
    #[error("the package is incomplete: the header states {expected} bytes, the file has {actual}")]
    Truncated { expected: u64, actual: u64 },

    #[error("the package has no entry {0:#06x}")]
    MissingEntry(u32),

    #[error("entry {id:#06x} is {size} bytes, over the {max}-byte limit")]
    EntryTooLarge { id: u32, size: u64, max: u64 },

    #[error("the entries take {size} bytes, more than the {file_size} of the package")]
    EntriesTooLarge { size: u64, file_size: u64 },

    #[error("an encrypted entry of {0} bytes is not a whole number of AES blocks")]
    EntryLength(usize),

    #[error("the entry keys of the package cannot be read")]
    EntryKeys,

    /// No key file supplied the console's own package key, which no build
    /// embeds.
    #[error(
        "this package is encrypted and needs your PS4 key: add ps4_pkg_entry_key_3 to ps4.keys, or pass a key file with --keys; see docs/keys.md"
    )]
    NoEntryKey,

    #[error(
        "the package is locked to a PlayStation account; only fake-signed packages (fPKG) can be converted"
    )]
    NotFakeSigned,

    /// A PFS structure is malformed or uses a layout the reader does not know.
    #[error("invalid PFS image: {0}")]
    Pfs(String),

    /// A PFSC block did not inflate to its stated size.
    #[error("cannot decompress PFSC block {block}: {reason}")]
    Inflate { block: u64, reason: String },

    #[error("package path {0:?} is unsafe to pack")]
    UnsafePath(String),

    #[error(transparent)]
    NoEmbeddedKeys(#[from] crate::util::embedded_keys::NoEmbeddedKeys),

    #[error("{0}")]
    Cancelled(#[from] crate::util::Cancelled),
}

/// Convenience alias for a [`Result`] with [`Ps4Error`].
pub type Ps4Result<T> = Result<T, Ps4Error>;
