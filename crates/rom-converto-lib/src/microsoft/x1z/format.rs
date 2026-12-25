//! On-disk records of the `.x1z` container, format 1.1.
//!
//! Every integer is little-endian. A 4096-byte header at offset 0 is repeated
//! byte for byte at the end of the file; the block data and the metadata
//! sections its section table lists lie between the two copies.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use twox_hash::XxHash3_64;

use super::error::{X1zError, X1zResult, corrupt};
use crate::nintendo::nxar::format::CRC32C;
use crate::util::bytes::{cstr_ascii, u16_le, u32_le, u64_le};

const MAGIC: [u8; 8] = *b"X1Z\0\r\n\x1a\n";
pub(super) const HEADER_SIZE: usize = 4096;
pub(super) const VERSION_MAJOR: u16 = 1;
pub(super) const VERSION_MINOR: u16 = 1;
const CRC_OFFSET: usize = HEADER_SIZE - 4;
const SECTION_TABLE: usize = 584;
const SECTION_SIZE: usize = 48;
const MAX_SECTIONS: usize = 32;

pub(super) const PFN_LEN: usize = 256;
pub(super) const DISPLAY_NAME_LEN: usize = 128;
pub(super) const EXECUTABLE_LEN: usize = 64;

/// log2 of the 128 KiB block size this writer uses.
pub(super) const BLOCK_LOG2: u8 = 17;
/// The x1z-upcase-1 folding table.
pub(super) const CASEFOLD_ID: u8 = 1;

const INCOMPAT_REF_EXTENTS: u32 = 1 << 0;
const INCOMPAT_DICT: u32 = 1 << 2;
const INCOMPAT_REF_DISTANCE: u32 = 1 << 3;
pub(super) const COMPAT_FILEHASH: u32 = 1 << 0;

pub(super) const NODE_SIZE: usize = 48;
pub(super) const EXTENT_SIZE: usize = 32;
pub(super) const BLOCK_SIZE: usize = 24;

pub(super) const ATTR_READONLY: u32 = 0x1;
pub(super) const ATTR_DIRECTORY: u32 = 0x10;
pub(super) const ATTR_ARCHIVE: u32 = 0x20;

pub(super) const META_TOOL: u16 = 1;
pub(super) const META_SOURCE_NAME: u16 = 3;
pub(super) const META_ALLOWED_PRODUCT: u16 = 4;
pub(super) const META_IDENTITY_NAME: u16 = 6;
pub(super) const META_PUBLISHER_HASH: u16 = 7;
pub(super) const META_PACK_OPTIONS: u16 = 8;

/// What a container holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PackageKind {
    Base = 1,
    Update = 2,
    Dlc = 3,
    Bundle = 4,
}

/// The console generation a package was built for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Platform {
    Unknown = 0,
    Era = 1,
    Gdk = 2,
    X360Bc = 3,
}

/// The metadata sections this implementation reads or writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SectionType {
    Nodes = 1,
    Strings = 2,
    Index = 3,
    Extents = 4,
    Blocks = 5,
    Meta = 6,
    FileHash = 7,
    Manifest = 9,
    Icon = 10,
    RawCheck = 13,
}

/// One row of the header's section table. `ty` stays a number because a
/// reader ignores the types it does not know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Section {
    pub(crate) ty: u32,
    pub(crate) codec: u8,
    pub(crate) offset: u64,
    pub(crate) stored_size: u64,
    pub(crate) size: u64,
    pub(crate) hash: [u8; 16],
}

/// The decoded 4096-byte header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Header {
    pub(crate) version_major: u16,
    pub(crate) version_minor: u16,
    pub(crate) kind: PackageKind,
    pub(crate) platform: Platform,
    pub(crate) casefold_id: u8,
    pub(crate) feat_compat: u32,
    pub(crate) feat_incompat: u32,
    pub(crate) file_size: u64,
    pub(crate) content_id: [u8; 32],
    /// RFC 4122 byte order, all zero when the package has none.
    pub(crate) scid: [u8; 16],
    pub(crate) pkg_version: [u16; 4],
    pub(crate) pfn: String,
    pub(crate) display_name: String,
    pub(crate) executable: String,
    pub(crate) block_log2: u8,
    pub(crate) sections: Vec<Section>,
}

impl Header {
    /// Serializes the header with its checksum. The string fields must
    /// already fit their widths.
    pub(super) fn encode(&self) -> [u8; HEADER_SIZE] {
        let mut b = [0u8; HEADER_SIZE];
        let mut put = |at: usize, bytes: &[u8]| b[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, &MAGIC);
        put(8, &self.version_major.to_le_bytes());
        put(10, &self.version_minor.to_le_bytes());
        put(12, &(HEADER_SIZE as u32).to_le_bytes());
        put(
            16,
            &[self.kind as u8, self.platform as u8, self.casefold_id],
        );
        put(20, &self.feat_compat.to_le_bytes());
        put(28, &self.feat_incompat.to_le_bytes());
        put(32, &self.file_size.to_le_bytes());
        put(40, &self.content_id);
        put(104, &self.scid);
        for (i, part) in self.pkg_version.iter().enumerate() {
            put(120 + i * 2, &part.to_le_bytes());
        }
        put(128, self.pfn.as_bytes());
        put(384, self.display_name.as_bytes());
        put(512, self.executable.as_bytes());
        put(576, &[self.block_log2, Codec::Zstd as u8]);
        put(580, &(self.sections.len() as u32).to_le_bytes());
        for (i, section) in self.sections.iter().enumerate() {
            let at = SECTION_TABLE + i * SECTION_SIZE;
            put(at, &section.ty.to_le_bytes());
            put(at + 4, &[section.codec]);
            put(at + 8, &section.offset.to_le_bytes());
            put(at + 16, &section.stored_size.to_le_bytes());
            put(at + 24, &section.size.to_le_bytes());
            put(at + 32, &section.hash);
        }
        let crc = CRC32C.checksum(&b[..CRC_OFFSET]);
        b[CRC_OFFSET..].copy_from_slice(&crc.to_le_bytes());
        b
    }

    /// True when `raw` starts with the container magic.
    pub(super) fn has_magic(raw: &[u8]) -> bool {
        raw.starts_with(&MAGIC)
    }

    /// True when `raw` has the magic and its checksum matches. Only a copy
    /// that fails this may be replaced by the other one.
    pub(super) fn is_intact(raw: &[u8; HEADER_SIZE]) -> bool {
        Self::has_magic(raw) && CRC32C.checksum(&raw[..CRC_OFFSET]) == u32_le(raw, CRC_OFFSET)
    }

    /// Decodes a header copy that [`Self::is_intact`] accepted.
    ///
    /// # Errors
    ///
    /// Refuses another major version, an unknown incompatible feature, a
    /// reserved package kind, and out-of-range fields.
    pub(super) fn decode(raw: &[u8; HEADER_SIZE]) -> X1zResult<Self> {
        let version_major = u16_le(raw, 8);
        let version_minor = u16_le(raw, 10);
        if version_major != VERSION_MAJOR {
            return Err(X1zError::UnsupportedVersion {
                major: version_major,
                minor: version_minor,
            });
        }
        if u32_le(raw, 12) != HEADER_SIZE as u32 {
            return Err(corrupt("wrong header size"));
        }
        let feat_incompat = u32_le(raw, 28);
        if feat_incompat & INCOMPAT_DICT != 0 {
            return Err(X1zError::UnsupportedFeature("zstd dictionaries".into()));
        }
        let unknown = feat_incompat & !(INCOMPAT_REF_EXTENTS | INCOMPAT_REF_DISTANCE);
        if unknown != 0 {
            return Err(X1zError::UnsupportedFeature(format!(
                "unknown feature bits {unknown:#x}"
            )));
        }
        let kind = match raw[16] {
            1 => PackageKind::Base,
            2 => PackageKind::Update,
            3 => PackageKind::Dlc,
            4 => PackageKind::Bundle,
            other => {
                return Err(X1zError::UnsupportedFeature(format!(
                    "package kind {other}"
                )));
            }
        };
        let platform = match raw[17] {
            1 => Platform::Era,
            2 => Platform::Gdk,
            3 => Platform::X360Bc,
            _ => Platform::Unknown,
        };
        let block_log2 = raw[576];
        if !(12..=20).contains(&block_log2) {
            return Err(corrupt("block size out of range"));
        }
        let count = u32_le(raw, 580) as usize;
        if count > MAX_SECTIONS {
            return Err(corrupt("too many sections"));
        }
        let mut sections: Vec<Section> = Vec::with_capacity(count);
        for row in raw[SECTION_TABLE..]
            .as_chunks::<SECTION_SIZE>()
            .0
            .iter()
            .take(count)
        {
            let ty = u32_le(row, 0);
            if sections.iter().any(|section| section.ty == ty) {
                return Err(corrupt(format!("section type {ty} appears twice")));
            }
            sections.push(Section {
                ty,
                codec: row[4],
                offset: u64_le(row, 8),
                stored_size: u64_le(row, 16),
                size: u64_le(row, 24),
                hash: array(&row[32..48]),
            });
        }
        Ok(Self {
            version_major,
            version_minor,
            kind,
            platform,
            casefold_id: raw[18],
            feat_compat: u32_le(raw, 20),
            feat_incompat,
            file_size: u64_le(raw, 32),
            content_id: array(&raw[40..72]),
            scid: array(&raw[104..120]),
            pkg_version: std::array::from_fn(|i| u16_le(raw, 120 + i * 2)),
            pfn: cstr_ascii(&raw[128..128 + PFN_LEN]),
            display_name: cstr_ascii(&raw[384..384 + DISPLAY_NAME_LEN]),
            executable: cstr_ascii(&raw[512..512 + EXECUTABLE_LEN]),
            block_log2,
            sections,
        })
    }
}

/// Copies a slice whose length the caller fixed to `N`.
pub(super) fn array<const N: usize>(bytes: &[u8]) -> [u8; N] {
    bytes.try_into().expect("the caller slices N bytes")
}

/// Files and directories; whiteouts only occur in updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum NodeKind {
    File = 1,
    Dir = 2,
}

/// One entry of the tree. `first` and `count` are its child nodes or its
/// extents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Node {
    pub(super) parent: u32,
    pub(super) name_off: u32,
    pub(super) name_len: u16,
    pub(super) kind: NodeKind,
    pub(super) attrs: u32,
    pub(super) mtime: u64,
    pub(super) size: u64,
    pub(super) first: u64,
    pub(super) count: u32,
}

impl Node {
    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.parent.to_le_bytes());
        out.extend_from_slice(&self.name_off.to_le_bytes());
        out.extend_from_slice(&self.name_len.to_le_bytes());
        out.extend_from_slice(&(self.kind as u16).to_le_bytes());
        out.extend_from_slice(&self.attrs.to_le_bytes());
        out.extend_from_slice(&self.mtime.to_le_bytes());
        out.extend_from_slice(&self.size.to_le_bytes());
        out.extend_from_slice(&self.first.to_le_bytes());
        out.extend_from_slice(&self.count.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
    }

    pub(super) fn decode(b: &[u8]) -> X1zResult<Self> {
        Ok(Self {
            parent: u32_le(b, 0),
            name_off: u32_le(b, 4),
            name_len: u16_le(b, 8),
            kind: match u16_le(b, 10) {
                1 => NodeKind::File,
                2 => NodeKind::Dir,
                other => return Err(corrupt(format!("unknown node kind {other}"))),
            },
            attrs: u32_le(b, 12),
            mtime: u64_le(b, 16),
            size: u64_le(b, 24),
            first: u64_le(b, 32),
            count: u32_le(b, 40),
        })
    }
}

/// How an extent's bytes are stored. References to a parent layer only occur
/// in updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExtentKind {
    Blocks = 1,
    Raw = 2,
    Zero = 3,
}

/// `length` bytes of a file. For blocks `a` is the block count and `b` the
/// first block; for raw data `b` is the file offset and `c` the first check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Extent {
    pub(super) kind: ExtentKind,
    pub(super) a: u32,
    pub(super) length: u64,
    pub(super) b: u64,
    pub(super) c: u64,
}

impl Extent {
    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&(self.kind as u32).to_le_bytes());
        out.extend_from_slice(&self.a.to_le_bytes());
        out.extend_from_slice(&self.length.to_le_bytes());
        out.extend_from_slice(&self.b.to_le_bytes());
        out.extend_from_slice(&self.c.to_le_bytes());
    }

    pub(super) fn decode(b: &[u8]) -> X1zResult<Self> {
        Ok(Self {
            kind: match b[0] {
                1 => ExtentKind::Blocks,
                2 => ExtentKind::Raw,
                3 => ExtentKind::Zero,
                other => return Err(corrupt(format!("unexpected extent type {other}"))),
            },
            a: u32_le(b, 4),
            length: u64_le(b, 8),
            b: u64_le(b, 16),
            c: u64_le(b, 24),
        })
    }
}

/// How a block or section is compressed. Sections never use LZ4.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Codec {
    Stored = 0,
    Zstd = 1,
    Lz4 = 2,
}

/// Location and checksum of one independently compressed block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Block {
    pub(super) offset: u64,
    pub(super) stored_size: u32,
    pub(super) size: u32,
    pub(super) check: u32,
    pub(super) codec: Codec,
}

impl Block {
    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.offset.to_le_bytes());
        out.extend_from_slice(&self.stored_size.to_le_bytes());
        out.extend_from_slice(&self.size.to_le_bytes());
        out.extend_from_slice(&self.check.to_le_bytes());
        out.extend_from_slice(&[self.codec as u8, 0, 0, 0]);
    }

    pub(super) fn decode(b: &[u8]) -> X1zResult<Self> {
        if b[21] != 0 {
            return Err(X1zError::UnsupportedFeature("zstd dictionaries".into()));
        }
        Ok(Self {
            offset: u64_le(b, 0),
            stored_size: u32_le(b, 8),
            size: u32_le(b, 12),
            check: u32_le(b, 16),
            codec: match b[20] {
                0 => Codec::Stored,
                1 => Codec::Zstd,
                2 => Codec::Lz4,
                other => {
                    return Err(X1zError::UnsupportedFeature(format!("block codec {other}")));
                }
            },
        })
    }
}

/// Appends one META record, padded to four bytes.
pub(super) fn push_meta(out: &mut Vec<u8>, tag: u16, value: &[u8]) {
    out.extend_from_slice(&u32::from(tag).to_le_bytes());
    out.extend_from_slice(&(value.len() as u32).to_le_bytes());
    out.extend_from_slice(value);
    out.resize(out.len().next_multiple_of(4), 0);
}

/// Splits a META section into its `(tag, value)` records.
///
/// # Errors
///
/// Fails when a record runs past the end of the section.
pub(super) fn meta_records(mut data: &[u8]) -> X1zResult<Vec<(u16, &[u8])>> {
    let mut records = Vec::new();
    while !data.is_empty() {
        let overrun = || corrupt("a META record runs past its section");
        let (head, rest) = data.split_at_checked(8).ok_or_else(overrun)?;
        let len = u32_le(head, 4) as usize;
        records.push((u16_le(head, 0), rest.get(..len).ok_or_else(overrun)?));
        data = rest.get(len.next_multiple_of(4)..).unwrap_or_default();
    }
    Ok(records)
}

/// The 32-bit check of a block's or raw chunk's plain bytes.
pub(super) fn check32(data: &[u8]) -> u32 {
    XxHash3_64::oneshot(data) as u32
}

/// The 128-bit hash of a section's plain bytes.
pub(super) fn hash128(data: &[u8]) -> [u8; 16] {
    array(&blake3::hash(data).as_bytes()[..16])
}

/// True when `name` is a single path component the format allows.
pub(super) fn is_valid_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains(['/', '\\', '\0'])
}

/// Seconds from the FILETIME epoch (1601) to the Unix epoch.
const FILETIME_TO_UNIX_SECS: u64 = 11_644_473_600;
const FILETIME_PER_SEC: u64 = 10_000_000;

/// `time` in 100 ns steps since 1601, clamped to the field.
pub(super) fn to_filetime(time: SystemTime) -> u64 {
    let since_1601 = match time.duration_since(UNIX_EPOCH) {
        Ok(after) => after.checked_add(Duration::from_secs(FILETIME_TO_UNIX_SECS)),
        Err(before) => {
            Some(Duration::from_secs(FILETIME_TO_UNIX_SECS).saturating_sub(before.duration()))
        }
    };
    since_1601
        .and_then(|time| u64::try_from(time.as_nanos() / 100).ok())
        .unwrap_or(u64::MAX)
}

/// The time a FILETIME names, or `None` when it is 0 (not recorded) or this
/// system cannot represent it.
pub(super) fn from_filetime(filetime: u64) -> Option<SystemTime> {
    if filetime == 0 {
        return None;
    }
    let nanos = (filetime % FILETIME_PER_SEC) as u32 * 100;
    UNIX_EPOCH
        .checked_sub(Duration::from_secs(FILETIME_TO_UNIX_SECS))?
        .checked_add(Duration::new(filetime / FILETIME_PER_SEC, nanos))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header() -> Header {
        Header {
            version_major: 1,
            version_minor: 1,
            kind: PackageKind::Dlc,
            platform: Platform::Gdk,
            casefold_id: CASEFOLD_ID,
            feat_compat: COMPAT_FILEHASH,
            feat_incompat: INCOMPAT_REF_EXTENTS | INCOMPAT_REF_DISTANCE,
            file_size: 123_456,
            content_id: [7; 32],
            scid: [9; 16],
            pkg_version: [1, 2, 3, 65535],
            pfn: "p".repeat(PFN_LEN),
            display_name: "Größe".into(),
            executable: "Mount/Game.exe".into(),
            block_log2: BLOCK_LOG2,
            sections: (1..=MAX_SECTIONS as u32)
                .map(|ty| Section {
                    ty,
                    codec: 1,
                    offset: 4096 * u64::from(ty),
                    stored_size: 100,
                    size: 1000,
                    hash: [ty as u8; 16],
                })
                .collect(),
        }
    }

    #[test]
    fn header_round_trips() {
        let header = header();
        let raw = header.encode();
        assert!(Header::is_intact(&raw));
        assert_eq!(Header::decode(&raw).unwrap(), header);
    }

    #[test]
    fn header_refuses_what_it_cannot_read() {
        let refused = |at: usize, value: u8| {
            let mut raw = header().encode();
            raw[at] = value;
            Header::decode(&raw).unwrap_err()
        };
        assert!(matches!(
            refused(8, 2),
            X1zError::UnsupportedVersion { major: 2, minor: 1 }
        ));
        for (at, value) in [(16, 0), (16, 5), (28, 0b0010), (28, 0b0100), (31, 0x80)] {
            assert!(
                matches!(refused(at, value), X1zError::UnsupportedFeature(_)),
                "{at}"
            );
        }
        // Header size, block size, section count, a repeated section type.
        for (at, value) in [(13, 0), (576, 11), (576, 21), (580, 33), (584, 2)] {
            assert!(matches!(refused(at, value), X1zError::Corrupt(_)), "{at}");
        }
    }

    #[test]
    fn a_newer_minor_version_and_unknown_compatible_features_are_accepted() {
        let mut newer = header();
        newer.version_minor = 9;
        newer.feat_compat = u32::MAX;
        assert_eq!(Header::decode(&newer.encode()).unwrap(), newer);
    }

    #[test]
    fn records_round_trip() {
        let node = Node {
            parent: 1,
            name_off: 2,
            name_len: 3,
            kind: NodeKind::File,
            attrs: ATTR_ARCHIVE | ATTR_READONLY,
            mtime: 4,
            size: u64::MAX,
            first: 5,
            count: 6,
        };
        let mut raw = Vec::new();
        node.encode(&mut raw);
        assert_eq!(raw.len(), NODE_SIZE);
        assert_eq!(Node::decode(&raw).unwrap(), node);
        raw[10] = 3;
        assert!(matches!(Node::decode(&raw), Err(X1zError::Corrupt(_))));

        let extent = Extent {
            kind: ExtentKind::Raw,
            a: 1,
            length: 2,
            b: 3,
            c: 4,
        };
        let mut raw = Vec::new();
        extent.encode(&mut raw);
        assert_eq!(raw.len(), EXTENT_SIZE);
        assert_eq!(Extent::decode(&raw).unwrap(), extent);
        raw[0] = 4;
        assert!(matches!(Extent::decode(&raw), Err(X1zError::Corrupt(_))));

        let block = Block {
            offset: 1,
            stored_size: 2,
            size: 3,
            check: 4,
            codec: Codec::Lz4,
        };
        let mut raw = Vec::new();
        block.encode(&mut raw);
        assert_eq!(raw.len(), BLOCK_SIZE);
        assert_eq!(Block::decode(&raw).unwrap(), block);
        for (at, value) in [(20, 16), (21, 1)] {
            let mut raw = raw.clone();
            raw[at] = value;
            assert!(matches!(
                Block::decode(&raw),
                Err(X1zError::UnsupportedFeature(_))
            ));
        }
    }

    #[test]
    fn meta_round_trips_and_refuses_an_overrun() {
        let mut raw = Vec::new();
        push_meta(&mut raw, META_TOOL, b"tool 1");
        push_meta(&mut raw, META_ALLOWED_PRODUCT, &[8; 16]);
        push_meta(&mut raw, META_ALLOWED_PRODUCT, &[]);
        assert_eq!(raw.len() % 4, 0);
        assert_eq!(
            meta_records(&raw).unwrap(),
            [
                (META_TOOL, &b"tool 1"[..]),
                (META_ALLOWED_PRODUCT, &[8; 16][..]),
                (META_ALLOWED_PRODUCT, &[][..]),
            ]
        );
        assert!(meta_records(&raw[..raw.len() - 1]).is_err());
        assert!(meta_records(&[1, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF]).is_err());
    }

    #[test]
    fn filetimes_convert_and_clamp() {
        assert_eq!(to_filetime(UNIX_EPOCH), 116_444_736_000_000_000);
        let time = UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_700);
        assert_eq!(from_filetime(to_filetime(time)), Some(time));
        assert_eq!(from_filetime(0), None);
        // Neither end of the field may panic, whatever the system supports.
        for filetime in [1, u64::MAX] {
            if let Some(time) = from_filetime(filetime) {
                assert_eq!(to_filetime(time), filetime);
            }
        }
        if let Some(early) = UNIX_EPOCH.checked_sub(Duration::from_secs(20_000_000_000)) {
            assert_eq!(to_filetime(early), 0);
        }
        if let Some(late) = UNIX_EPOCH.checked_add(Duration::from_secs(1 << 50)) {
            assert_eq!(to_filetime(late), u64::MAX);
        }
    }
}
