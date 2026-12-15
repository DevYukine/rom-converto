use std::path::PathBuf;

use thiserror::Error;

use crate::nintendo::nup::NupError;
use crate::nintendo::nx::models::npdm::Platform;
use crate::util::worker_pool::PoolChannelClosed;

/// Errors from parsing, encrypting, compressing, or decompressing
/// Nintendo Switch (NX) containers and their NCA/PFS0/HFS0 contents.
#[derive(Debug, Error)]
pub enum NxError {
    #[error(transparent)]
    IoError(#[from] std::io::Error),

    #[error(transparent)]
    JoinError(#[from] tokio::task::JoinError),

    #[error(transparent)]
    BinRwError(#[from] binrw::Error),

    #[error(transparent)]
    WorkerPoolClosed(#[from] PoolChannelClosed),

    #[error("prod.keys not found; tried: {}", format_paths(.0))]
    KeyfileMissing(Vec<PathBuf>),

    #[error("malformed line in keys file: {line:?}")]
    KeyfileParse { line: String },

    #[error(transparent)]
    Keys(#[from] crate::keys::KeysError),

    #[error("missing required key {name:?} in keys file")]
    MissingKey { name: String },

    #[error("invalid hex value in keys file for {name:?}: {value:?}")]
    InvalidKeyHex { name: String, value: String },

    #[error("NCA header is invalid (wrong magic or unsupported version)")]
    InvalidNcaHeader,

    #[error("unsupported NCA version {0} (only NCA3 is supported)")]
    UnsupportedNcaVersion(u8),

    #[error("unsupported NCA section encryption type {0}")]
    UnsupportedEncryption(u8),

    #[error("PFS0 container has wrong magic")]
    Pfs0BadMagic,

    #[error("HFS0 container has wrong magic")]
    Hfs0BadMagic,

    #[error("NCZ block has wrong magic: {0:?}")]
    NczBadMagic([u8; 8]),

    #[error("NCZ block size exponent {0} out of range (must be 14..=32)")]
    BlockSizeOutOfRange(u8),

    #[error("NCZ section is incomplete or truncated")]
    IncompleteSection,

    #[error("invalid zstd compression level {level}: must be in the range {min}..={max}")]
    InvalidCompressionLevel { level: i32, min: i32, max: i32 },

    #[error("zstd error: {0}")]
    ZstdError(String),

    #[error("AES operation failed: {0}")]
    AesError(String),

    #[error("input is not a recognized Switch container (NSP/XCI/NSZ/XCZ)")]
    UnknownContainer,

    #[error("input container kind {0:?} cannot be the source of a {1} operation")]
    WrongContainerKind(String, &'static str),

    #[error("XCI cartridge image is truncated or malformed")]
    InvalidXci,

    #[error("ticket file is truncated or has unknown signature type")]
    InvalidTicket,

    #[error("no ticket found for rights_id {0}")]
    MissingTicket(String),

    #[error("{0}")]
    Cancelled(#[from] crate::util::Cancelled),

    #[error("compressed container {0} is not supported here; decompress it to NSP/XCI first")]
    CompressedInputUnsupported(PathBuf),

    #[error("no title content (CNMT) found in {0}")]
    NoContentInInput(PathBuf),

    #[error("container holds a single title, nothing to split")]
    SingleTitle,

    #[error(
        "input {input} has no common ticket or title key for rights ID {rights_id}, which XCI output needs",
        input = .input.display()
    )]
    MergeMissingTitleKey { input: PathBuf, rights_id: String },

    #[error("input {input} is missing NCA {nca_id} referenced by its CNMT", input = .input.display())]
    MissingReferencedNca { input: PathBuf, nca_id: String },

    #[error("merge needs at least one input container")]
    NoInputs,

    #[error("merge output {0} is also one of the inputs")]
    OutputIsInput(PathBuf),

    #[error("NCA content type {content_type} is not meta (expected a .cnmt.nca)")]
    NotMetaNca { content_type: u8 },

    #[error("meta NCA has no filesystem sections")]
    MetaNcaNoSections,

    #[error("meta NCA holds no .cnmt file")]
    MetaMissingCnmt,

    #[error("meta NCA .cnmt entry runs past the end of its section")]
    MetaCnmtTruncated,

    #[error("NCZ solid payload previously failed to decode; not retrying")]
    NczSolidDecodeFailed,
    #[error("NCA {0} is already decrypted (DNCA header)")]
    AlreadyDecrypted(String),

    #[error("NCA {0} is smaller than an NCA header")]
    NcaTruncated(String),

    #[error("NCA {0} has overlapping filesystem sections")]
    OverlappingSections(String),

    #[error("NCA {nca} section {section} has a sparse layer, which cannot be decrypted")]
    SparseSectionUnsupported { nca: String, section: usize },

    #[error(
        "NCA {nca} section {section} has an invalid BKTR table ({reason}); the table is corrupt or the key is wrong"
    )]
    InvalidBucketTree {
        nca: String,
        section: usize,
        reason: &'static str,
    },

    #[error(
        "NCA {nca} section {section} declares {count} AesCtrEx entries, above the supported limit"
    )]
    UnsupportedAesCtrExEntryCount {
        nca: String,
        section: usize,
        count: u32,
    },

    #[error("container entries overlap or run past the end of the file")]
    OverlappingEntries,

    #[error("container string table is malformed")]
    InvalidStringTable,

    #[error("NCA {nca} section {section} uses hash type {hash_type}, which NxEmu cannot load")]
    UnsupportedHashType {
        nca: String,
        section: usize,
        hash_type: u8,
    },

    #[error(
        "NCA {nca} section {section} did not decrypt to a valid filesystem; the title key or key area key is wrong"
    )]
    WrongKey { nca: String, section: usize },

    #[error(
        "NCA {nca} section {section} has a compression layer, which extraction does not support"
    )]
    CompressedSectionUnsupported { nca: String, section: usize },

    #[error("NCA {nca} section {section} declares its filesystem outside the section")]
    InvalidDataLayer { nca: String, section: usize },

    #[error("RomFS is malformed: {0}")]
    InvalidRomfs(&'static str),

    #[error("PFS0 is malformed: {0}")]
    InvalidPfs0(&'static str),

    #[error("filesystem entry name {0:?} is not a safe file name")]
    UnsafeEntryName(String),

    #[error(
        "firmware NCA {0:?} is not named like a dump NCA: expected 32 hex digits followed by .nca or .cnmt.nca"
    )]
    InvalidFirmwareNcaName(String),

    #[error(
        "{} appears twice in the extracted filesystem (names may differ only in case)",
        .0.display()
    )]
    DuplicateEntryName(PathBuf),

    #[error("the inputs hold no RomFS or ExeFS to extract")]
    NothingToExtract,

    #[error(
        "{} is not a Switch firmware dump: it lacks the SystemUpdate meta 0100000000000816 or the version title 0100000000000809",
        .0.display()
    )]
    NotFirmware(PathBuf),

    #[error(
        "NCZ {nca} was read out of order so often that it would decode its payload over and over; decompress it first with `rom-converto nx decompress` to avoid that"
    )]
    NczReadOutOfOrder { nca: String },

    #[error(
        "could not restore {} after a failed extract ({source}); its previous contents are in {}",
        .target.display(),
        .backup.display()
    )]
    RestoreFailed {
        target: PathBuf,
        backup: PathBuf,
        source: std::io::Error,
    },

    #[error(transparent)]
    Nup(NupError),

    #[error("main.npdm is invalid: {0}")]
    InvalidNpdm(&'static str),

    #[error("unsupported pack input: {0}")]
    UnsupportedPackInput(String),

    #[error("RAW dump is invalid: {0}")]
    InvalidDump(String),

    #[error("the input is {found} content; use the {} commands for it", .found.family())]
    WrongPlatform { found: Platform },

    #[error(
        "a Switch 2 Edition holds more than one program, which a .nup cannot store; pack it to .nx"
    )]
    EditionNeedsNx,

    #[error("the input already is a .{0}; choose the other format")]
    SameFormat(&'static str),
}

/// Keeps the [`crate::util::Cancelled`] marker of a NUP error.
impl From<NupError> for NxError {
    fn from(err: NupError) -> Self {
        match err {
            NupError::Cancelled(c) => Self::Cancelled(c),
            NupError::Io(err) => Self::IoError(err),
            other => Self::Nup(other),
        }
    }
}

fn format_paths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Convenience alias for results returned by the NX (Switch) module.
pub type NxResult<T> = Result<T, NxError>;
