//! NUP v1 container for decrypted Switch and Switch 2 game dumps: one file
//! of base, update and add-on packages, each an ExeFS/RomFS file tree
//! whose files are stored raw or as zstd frames and deduplicated across
//! packages. [`NupWriter`] writes one, [`NupReader`] validates and reads
//! one.

mod error;
mod format;
pub mod info;
mod read;
mod verify;
mod write;

#[cfg(test)]
mod test_fixtures;

pub use error::{NupError, NupResult};
pub use format::{
    CODEC_RAW, CODEC_ZSTD, NupKind, TLV_BUILD_ID, TLV_DISPLAY_VERSION, TLV_ICON,
    TLV_LOCALIZED_ICONS, TLV_LOCALIZED_TITLES, TLV_NACP, TLV_NPDM, TLV_PUBLISHER, TLV_SOURCE_DUMP,
    TLV_TITLE_NAME, decode_localized, encode_localized,
};
pub use read::{NupPackage, NupReader};
pub use verify::{NupVerifyFailure, NupVerifyReport};
pub use write::{NupFileIds, NupPackageSpec, NupWriter};

/// One node of a stored file tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeNode {
    /// `/`-joined path relative to the tree root.
    pub path: String,
    /// File size in bytes, or `None` for a directory.
    pub size: Option<u64>,
}

/// Size and SHA-256 of a stored file's logical bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Digest {
    pub size: u64,
    pub sha256: [u8; 32],
}

/// Names one file of a [`NupWriter`] or [`NupReader`]; valid only for the
/// writer or reader that handed it out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileId(u32);
