//! NX archive (`NXAR`, header versions 0.2 and 0.3) for decrypted Switch and
//! Switch 2 games: complete snapshots of a base, its updates and DLC as file
//! trees over deduplicated RAW or zstd blocks, with a Catalog of
//! applications, programs and snapshots, optional icons and native metadata,
//! and extensions such as rebuild recipes and source resources.
//!
//! [`NxWriter`] streams blocks into the data region and writes the metadata
//! tail and both header pages in [`NxWriter::finish`]. [`NxReader`] validates
//! the archive structurally on open and reads files sequentially
//! ([`NxReader::open_file`]) or at random offsets ([`NxReader::file_storage`]),
//! checking every block against its CRC-32C slices. [`NxReader::verify`]
//! hashes everything.

pub mod error;
pub(crate) mod format;
pub(crate) mod identity;
pub mod info;
pub mod native;
pub mod read;
pub mod verify;
pub mod write;

pub use error::{NxarError, NxarResult};
pub use read::{NxApp, NxDependency, NxReader, NxSnapshot, NxSourceResource};
pub use verify::{NxarVerifyFailure, NxarVerifyReport, VerifyTarget};
pub use write::{AppSpec, NxWriter, SnapshotSpec};

/// Console generation an application targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Platform {
    /// Generation not established by the source.
    Unknown = 0,
    Switch1 = 1,
    Switch2 = 2,
}

/// A stored file record, reusable in several snapshot trees and source
/// resources.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NxFileRef(pub(crate) u32);

/// A stored media record (icon, NACP, or NPDM).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MediaRef(pub(crate) u32);

/// What a media payload is. Icons are PNG or JPEG, detected from the bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Icon,
    Nacp,
    Npdm,
}

/// Role of a snapshot in its application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SnapshotType {
    Base = 0,
    Update = 1,
    Dlc = 2,
    /// An update stored without its base.
    StandaloneUpdate = 3,
    Unknown = 4,
}

/// Role of an executable program in its application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProgramKind {
    Primary = 0,
    Auxiliary = 1,
    Unknown = 2,
}

/// Relationship a dependency records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DependencyKind {
    /// The exact base an update was made against.
    RequiredBase = 1,
    Requires = 2,
    Recommends = 3,
}

/// A snapshot: its index in add order for [`NxWriter`], its Catalog index
/// for [`NxReader`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SnapshotId(pub u32);

/// Display metadata of one snapshot, from that snapshot's own NACP and
/// icons. Empty strings count as absent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnapshotMetadata {
    pub title: Option<String>,
    pub publisher: Option<String>,
    pub icon: Option<MediaRef>,
    pub nacp: Option<MediaRef>,
    /// Lowercase BCP 47 language tag, localized title, localized icon.
    pub localized: Vec<(String, Option<String>, Option<MediaRef>)>,
}

impl SnapshotMetadata {
    pub(crate) fn is_empty(&self) -> bool {
        let blank = |s: &Option<String>| s.as_deref().is_none_or(str::is_empty);
        blank(&self.title)
            && blank(&self.publisher)
            && self.icon.is_none()
            && self.nacp.is_none()
            && self.localized.is_empty()
    }
}

/// Owner of a Catalog extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExtOwner {
    Archive,
    App(u64),
    Snapshot(SnapshotId),
}

impl Platform {
    pub(crate) fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Unknown),
            1 => Some(Self::Switch1),
            2 => Some(Self::Switch2),
            _ => None,
        }
    }
}

impl SnapshotType {
    pub(crate) fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Base),
            1 => Some(Self::Update),
            2 => Some(Self::Dlc),
            3 => Some(Self::StandaloneUpdate),
            4 => Some(Self::Unknown),
            _ => None,
        }
    }
}

impl ProgramKind {
    pub(crate) fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Primary),
            1 => Some(Self::Auxiliary),
            2 => Some(Self::Unknown),
            _ => None,
        }
    }
}

impl DependencyKind {
    pub(crate) fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::RequiredBase),
            2 => Some(Self::Requires),
            3 => Some(Self::Recommends),
            _ => None,
        }
    }
}
