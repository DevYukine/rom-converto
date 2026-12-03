//! NUP v1 on-disk layout: constants, limits, and little-endian encoding
//! of the superblock, TOC records, and package meta TLVs.

use sha2::{Digest as _, Sha256};

use super::error::{NupError, NupResult};
use crate::util::bytes::{u16_le, u32_le, u64_le};

pub(super) const MAGIC: &[u8; 4] = b"NUP\x01";
pub(super) const TOC_MAGIC: &[u8; 4] = b"TOC\x01";
pub(super) const SUPERBLOCK_SIZE: usize = 0x80;
pub(super) const TOC_HEADER_SIZE: usize = 0x30;
pub(super) const PACKAGE_SIZE: usize = 0x40;
pub(super) const DIR_SIZE: usize = 0x18;
pub(super) const FILE_SIZE: usize = 0x50;
pub(super) const EXTENT_ALIGN: u64 = 16;
pub(super) const NO_DIR: u32 = u32::MAX;
pub(super) const FLAG_STANDALONE_UPDATE: u8 = 0x01;
pub(super) const ZSTD_WINDOW_LOG_MAX: u32 = 27;

/// Codec id of a file stored as is.
pub const CODEC_RAW: u8 = 0;
/// Codec id of a file stored as one zstd frame.
pub const CODEC_ZSTD: u8 = 1;

/// Meta TLV: verbatim `main.npdm`.
pub const TLV_NPDM: u16 = 0x0001;
/// Meta TLV: verbatim NACP.
pub const TLV_NACP: u16 = 0x0002;
/// Meta TLV: default-language icon (JPEG or PNG).
pub const TLV_ICON: u16 = 0x0003;
/// Meta TLV: display version, UTF-8.
pub const TLV_DISPLAY_VERSION: u16 = 0x0004;
/// Meta TLV: default-language title name, UTF-8.
pub const TLV_TITLE_NAME: u16 = 0x0005;
/// Meta TLV: publisher, UTF-8.
pub const TLV_PUBLISHER: u16 = 0x0006;
/// Meta TLV: 32-byte build id of the package's `main`.
pub const TLV_BUILD_ID: u16 = 0x0007;
/// Meta TLV: source dump name, UTF-8.
pub const TLV_SOURCE_DUMP: u16 = 0x0008;
/// Meta TLV: localized titles, see [`encode_localized`].
pub const TLV_LOCALIZED_TITLES: u16 = 0x0009;
/// Meta TLV: localized icons, see [`encode_localized`].
pub const TLV_LOCALIZED_ICONS: u16 = 0x000A;

/// Directories plus files in one container.
pub(super) const MAX_NODES: u64 = 1_000_000;
/// TOC bytes read into memory.
pub(super) const MAX_TOC_SIZE: u64 = 256 << 20;
/// Bytes of one package meta block.
pub(super) const MAX_META_SIZE: u32 = 64 << 20;
/// Bytes of all package meta blocks together, which readers may hold in
/// memory at once.
pub(super) const MAX_TOTAL_META_SIZE: u64 = 256 << 20;
/// Records of one localized TLV. The spec's languages are a small fixed
/// set (16 NACP languages), so this leaves room and bounds the work.
const MAX_LOCALIZED_RECORDS: usize = 64;
/// Sum of all resolved tree path lengths, which a deep tree can make far
/// larger than its TOC.
pub(super) const MAX_TREE_PATH_BYTES: u64 = 256 << 20;

/// Role of a package inside a NUP container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NupKind {
    /// The base game program.
    Base,
    /// A patch program for the base.
    Update,
    /// Add-on content with its own title id.
    Addon,
}

impl NupKind {
    pub(super) fn to_u8(self) -> u8 {
        match self {
            Self::Base => 0,
            Self::Update => 1,
            Self::Addon => 2,
        }
    }

    /// Kinds 3 (add-on update) and 4 (system) are reserved by the spec.
    pub(super) fn from_u8(kind: u8) -> NupResult<Self> {
        match kind {
            0 => Ok(Self::Base),
            1 => Ok(Self::Update),
            2 => Ok(Self::Addon),
            other => Err(NupError::UnsupportedKind(other)),
        }
    }
}

/// Checks the package set rules of the spec: at most one base, and the
/// standalone flag set on every update of a container without a base and
/// nowhere else.
pub(super) fn check_package_roles(
    roles: impl Iterator<Item = (NupKind, bool)> + Clone,
) -> NupResult<()> {
    let bases = roles
        .clone()
        .filter(|(kind, _)| *kind == NupKind::Base)
        .count();
    if bases > 1 {
        return Err(NupError::InvalidPackages("more than one base package"));
    }
    for (kind, standalone) in roles {
        let expected = kind == NupKind::Update && bases == 0;
        if standalone != expected {
            return Err(NupError::InvalidPackages(
                "the standalone flag belongs on every update without a base, and nowhere else",
            ));
        }
    }
    Ok(())
}

pub(super) fn align16(offset: u64) -> u64 {
    offset.next_multiple_of(EXTENT_ALIGN)
}

pub(super) fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn array<const N: usize>(bytes: &[u8], at: usize) -> [u8; N] {
    bytes[at..at + N].try_into().expect("slice has N bytes")
}

fn is_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| b == 0)
}

pub(super) struct Superblock {
    pub header_size: u16,
    pub header_version: u16,
    pub toc_offset: u64,
    pub toc_size: u64,
    pub toc_sha256: [u8; 32],
    pub blob_offset: u64,
    pub file_size: u64,
    pub package_count: u32,
    pub flags: u32,
    pub uuid: [u8; 16],
}

impl Superblock {
    pub fn encode(&self) -> [u8; SUPERBLOCK_SIZE] {
        let mut b = [0u8; SUPERBLOCK_SIZE];
        b[0..4].copy_from_slice(MAGIC);
        b[0x04..0x06].copy_from_slice(&self.header_size.to_le_bytes());
        b[0x06..0x08].copy_from_slice(&self.header_version.to_le_bytes());
        b[0x08..0x10].copy_from_slice(&self.toc_offset.to_le_bytes());
        b[0x10..0x18].copy_from_slice(&self.toc_size.to_le_bytes());
        b[0x18..0x38].copy_from_slice(&self.toc_sha256);
        b[0x38..0x40].copy_from_slice(&self.blob_offset.to_le_bytes());
        b[0x40..0x48].copy_from_slice(&self.file_size.to_le_bytes());
        b[0x48..0x4C].copy_from_slice(&self.package_count.to_le_bytes());
        b[0x4C..0x50].copy_from_slice(&self.flags.to_le_bytes());
        b[0x50..0x60].copy_from_slice(&self.uuid);
        b
    }

    pub fn decode(b: &[u8; SUPERBLOCK_SIZE]) -> NupResult<Self> {
        if &b[0..4] != MAGIC {
            return Err(NupError::NotNup);
        }
        if !is_zero(&b[0x60..]) {
            return Err(NupError::Malformed(
                "superblock reserved bytes are not zero",
            ));
        }
        Ok(Self {
            header_size: u16_le(b, 0x04),
            header_version: u16_le(b, 0x06),
            toc_offset: u64_le(b, 0x08),
            toc_size: u64_le(b, 0x10),
            toc_sha256: array(b, 0x18),
            blob_offset: u64_le(b, 0x38),
            file_size: u64_le(b, 0x40),
            package_count: u32_le(b, 0x48),
            flags: u32_le(b, 0x4C),
            uuid: array(b, 0x50),
        })
    }
}

pub(super) struct TocHeader {
    pub package_count: u32,
    pub dir_count: u64,
    pub file_count: u64,
    pub pool_offset: u64,
    pub pool_size: u64,
}

impl TocHeader {
    pub fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(TOC_MAGIC);
        out.extend_from_slice(&self.package_count.to_le_bytes());
        out.extend_from_slice(&self.dir_count.to_le_bytes());
        out.extend_from_slice(&self.file_count.to_le_bytes());
        out.extend_from_slice(&self.pool_offset.to_le_bytes());
        out.extend_from_slice(&self.pool_size.to_le_bytes());
        out.extend_from_slice(&0u64.to_le_bytes());
    }

    pub fn decode(b: &[u8]) -> NupResult<Self> {
        if &b[0..4] != TOC_MAGIC {
            return Err(NupError::Malformed("bad TOC magic"));
        }
        if u64_le(b, 0x28) != 0 {
            return Err(NupError::Malformed("TOC reserved field is not zero"));
        }
        Ok(Self {
            package_count: u32_le(b, 0x04),
            dir_count: u64_le(b, 0x08),
            file_count: u64_le(b, 0x10),
            pool_offset: u64_le(b, 0x18),
            pool_size: u64_le(b, 0x20),
        })
    }
}

pub(super) struct PackageRecord {
    pub title_id: u64,
    pub root_dir: u32,
    pub exefs_dir: u32,
    pub romfs_dir: u32,
    pub version: u32,
    pub kind: u8,
    pub flags: u8,
    pub meta_offset: u64,
    pub meta_size: u32,
}

impl PackageRecord {
    pub fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.title_id.to_le_bytes());
        out.extend_from_slice(&self.root_dir.to_le_bytes());
        out.extend_from_slice(&self.exefs_dir.to_le_bytes());
        out.extend_from_slice(&self.romfs_dir.to_le_bytes());
        out.extend_from_slice(&self.version.to_le_bytes());
        out.extend_from_slice(&[self.kind, self.flags, 0, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&self.meta_offset.to_le_bytes());
        out.extend_from_slice(&self.meta_size.to_le_bytes());
        out.extend_from_slice(&[0; 20]);
    }

    pub fn decode(b: &[u8]) -> NupResult<Self> {
        if !is_zero(&b[0x1A..0x20]) || !is_zero(&b[0x2C..PACKAGE_SIZE]) {
            return Err(NupError::Malformed("package reserved bytes are not zero"));
        }
        Ok(Self {
            title_id: u64_le(b, 0x00),
            root_dir: u32_le(b, 0x08),
            exefs_dir: u32_le(b, 0x0C),
            romfs_dir: u32_le(b, 0x10),
            version: u32_le(b, 0x14),
            kind: b[0x18],
            flags: b[0x19],
            meta_offset: u64_le(b, 0x20),
            meta_size: u32_le(b, 0x28),
        })
    }
}

pub(super) struct DirRecord {
    pub name_offset: u32,
    pub name_len: u32,
    pub first_child: u32,
    pub child_count: u32,
}

impl DirRecord {
    pub fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.name_offset.to_le_bytes());
        out.extend_from_slice(&self.name_len.to_le_bytes());
        out.extend_from_slice(&self.first_child.to_le_bytes());
        out.extend_from_slice(&self.child_count.to_le_bytes());
        out.extend_from_slice(&0u64.to_le_bytes());
    }

    pub fn decode(b: &[u8]) -> NupResult<Self> {
        if u64_le(b, 0x10) != 0 {
            return Err(NupError::Malformed("directory reserved bytes are not zero"));
        }
        Ok(Self {
            name_offset: u32_le(b, 0x00),
            name_len: u32_le(b, 0x04),
            first_child: u32_le(b, 0x08),
            child_count: u32_le(b, 0x0C),
        })
    }
}

pub(super) struct FileRecord {
    pub name_offset: u32,
    pub name_len: u32,
    pub size: u64,
    pub extent_offset: u64,
    pub extent_size: u64,
    pub sha256: [u8; 32],
    pub codec: u8,
}

impl FileRecord {
    pub fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.name_offset.to_le_bytes());
        out.extend_from_slice(&self.name_len.to_le_bytes());
        out.extend_from_slice(&self.size.to_le_bytes());
        out.extend_from_slice(&self.extent_offset.to_le_bytes());
        out.extend_from_slice(&self.extent_size.to_le_bytes());
        out.extend_from_slice(&self.sha256);
        out.push(self.codec);
        out.extend_from_slice(&[0; 15]);
    }

    pub fn decode(b: &[u8]) -> NupResult<Self> {
        if !is_zero(&b[0x41..FILE_SIZE]) {
            return Err(NupError::Malformed(
                "file codec flags or reserved bytes are not zero",
            ));
        }
        Ok(Self {
            name_offset: u32_le(b, 0x00),
            name_len: u32_le(b, 0x04),
            size: u64_le(b, 0x08),
            extent_offset: u64_le(b, 0x10),
            extent_size: u64_le(b, 0x18),
            sha256: array(b, 0x20),
            codec: b[0x40],
        })
    }
}

/// UUID of the spec: the first 16 bytes of SHA-256 over every package's
/// title id, version, and kind in TOC order.
pub(super) fn uuid(packages: &[PackageRecord]) -> [u8; 16] {
    let mut hasher = Sha256::new();
    for p in packages {
        hasher.update(p.title_id.to_le_bytes());
        hasher.update(p.version.to_le_bytes());
        hasher.update([p.kind]);
    }
    array(&hasher.finalize(), 0)
}

/// Serializes meta TLV records in the given order, without padding.
pub(super) fn encode_meta(records: &[(u16, Vec<u8>)]) -> NupResult<Vec<u8>> {
    let mut out = Vec::new();
    for (ty, payload) in records {
        let size = u32::try_from(payload.len())
            .map_err(|_| NupError::LimitExceeded("meta record larger than 4 GiB"))?;
        out.extend_from_slice(&ty.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(payload);
    }
    if out.len() as u64 > u64::from(MAX_META_SIZE) {
        return Err(NupError::LimitExceeded("package meta block"));
    }
    Ok(out)
}

/// Parses a meta block into spec numbering. Fewer than 8 trailing bytes
/// end the block, as the spec states.
pub(super) fn decode_meta(block: &[u8]) -> NupResult<Vec<(u16, Vec<u8>)>> {
    let mut records = Vec::new();
    let mut pos = 0;
    while pos + 8 <= block.len() {
        if u16_le(block, pos + 2) != 0 {
            return Err(NupError::InvalidMeta("TLV reserved field is not zero"));
        }
        let start = pos + 8;
        let end = start
            .checked_add(u32_le(block, pos + 4) as usize)
            .filter(|&end| end <= block.len())
            .ok_or(NupError::InvalidMeta("TLV runs past the meta block"))?;
        records.push((u16_le(block, pos), block[start..end].to_vec()));
        pos = end;
    }
    // Some writers number the types from 0 (NPDM = 0). A type-0 record, or a
    // build id that is not 32 bytes, marks such a block.
    let shifted = records
        .iter()
        .any(|(ty, payload)| *ty == 0 || *ty == TLV_BUILD_ID && payload.len() != 32);
    if shifted {
        for (ty, _) in &mut records {
            if *ty <= TLV_LOCALIZED_TITLES {
                *ty += 1;
            }
        }
    }
    Ok(records)
}

/// Encodes the payload of [`TLV_LOCALIZED_TITLES`] or
/// [`TLV_LOCALIZED_ICONS`]: one record per language tag, lowercased and
/// sorted.
///
/// # Errors
///
/// [`NupError::InvalidMeta`] when a tag is empty, longer than 255 bytes,
/// or repeated (case-insensitively), or a value exceeds 4 GiB.
pub fn encode_localized(entries: &[(String, Vec<u8>)]) -> NupResult<Vec<u8>> {
    let mut sorted: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(tag, data)| (tag.to_ascii_lowercase(), data.as_slice()))
        .collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = Vec::new();
    for (i, (tag, data)) in sorted.iter().enumerate() {
        let tag_len = u8::try_from(tag.len())
            .ok()
            .filter(|&len| len > 0)
            .ok_or(NupError::InvalidMeta("language tag is empty or too long"))?;
        if i > 0 && sorted[i - 1].0 == *tag {
            return Err(NupError::InvalidMeta("language tag is repeated"));
        }
        let data_len = u32::try_from(data.len())
            .map_err(|_| NupError::InvalidMeta("localized value larger than 4 GiB"))?;
        out.push(tag_len);
        out.extend_from_slice(tag.as_bytes());
        out.extend_from_slice(&data_len.to_le_bytes());
        out.extend_from_slice(data);
    }
    Ok(out)
}

/// Decodes the payload of [`TLV_LOCALIZED_TITLES`] or
/// [`TLV_LOCALIZED_ICONS`] into `(lowercase language tag, value)` pairs.
///
/// # Errors
///
/// [`NupError::InvalidMeta`] when a record overruns the payload, a tag is
/// empty or not UTF-8, or a tag repeats (case-insensitively), and
/// [`NupError::LimitExceeded`] for more than 64 records.
pub fn decode_localized(payload: &[u8]) -> NupResult<Vec<(String, Vec<u8>)>> {
    let overrun = || NupError::InvalidMeta("localized record runs past its TLV");
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    let mut pos = 0;
    while pos < payload.len() {
        if out.len() == MAX_LOCALIZED_RECORDS {
            return Err(NupError::LimitExceeded("localized records in one TLV"));
        }
        let tag_end = pos + 1 + payload[pos] as usize;
        let data_start = tag_end + 4;
        if data_start > payload.len() {
            return Err(overrun());
        }
        let tag = std::str::from_utf8(&payload[pos + 1..tag_end])
            .map_err(|_| NupError::InvalidMeta("language tag is not UTF-8"))?
            .to_ascii_lowercase();
        if tag.is_empty() {
            return Err(NupError::InvalidMeta("language tag is empty"));
        }
        if out.iter().any(|(seen, _)| *seen == tag) {
            return Err(NupError::InvalidMeta("language tag is repeated"));
        }
        let data_end = data_start
            .checked_add(u32_le(payload, tag_end) as usize)
            .filter(|&end| end <= payload.len())
            .ok_or_else(overrun)?;
        out.push((tag, payload[data_start..data_end].to_vec()));
        pos = data_end;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_round_trip_at_their_sizes() {
        let mut toc = Vec::new();
        TocHeader {
            package_count: 1,
            dir_count: 2,
            file_count: 3,
            pool_offset: 4,
            pool_size: 5,
        }
        .encode(&mut toc);
        assert_eq!(toc.len(), TOC_HEADER_SIZE);
        let head = TocHeader::decode(&toc).unwrap();
        assert_eq!((head.dir_count, head.pool_size), (2, 5));

        let mut pkg = Vec::new();
        PackageRecord {
            title_id: 0x0100_0000_0000_1000,
            root_dir: 1,
            exefs_dir: NO_DIR,
            romfs_dir: 2,
            version: 0x10000,
            kind: 1,
            flags: FLAG_STANDALONE_UPDATE,
            meta_offset: 0x1000,
            meta_size: 9,
        }
        .encode(&mut pkg);
        assert_eq!(pkg.len(), PACKAGE_SIZE);
        let p = PackageRecord::decode(&pkg).unwrap();
        assert_eq!(
            (p.exefs_dir, p.kind, p.flags, p.meta_size),
            (NO_DIR, 1, 1, 9)
        );

        let mut dir = Vec::new();
        DirRecord {
            name_offset: 1,
            name_len: 2,
            first_child: 3,
            child_count: 4,
        }
        .encode(&mut dir);
        assert_eq!(dir.len(), DIR_SIZE);

        let mut file = Vec::new();
        FileRecord {
            name_offset: 1,
            name_len: 2,
            size: 3,
            extent_offset: 16,
            extent_size: 3,
            sha256: [7; 32],
            codec: CODEC_ZSTD,
        }
        .encode(&mut file);
        assert_eq!(file.len(), FILE_SIZE);
        let f = FileRecord::decode(&file).unwrap();
        assert_eq!((f.sha256, f.codec), ([7; 32], CODEC_ZSTD));
        file[0x41] = 1;
        assert!(FileRecord::decode(&file).is_err());
    }

    #[test]
    fn meta_round_trips_and_rejects_overrun() {
        let records = vec![(TLV_TITLE_NAME, b"Game".to_vec()), (0x8001, Vec::new())];
        let block = encode_meta(&records).unwrap();
        assert_eq!(decode_meta(&block).unwrap(), records);
        let mut cut = block.clone();
        cut.truncate(10);
        assert!(matches!(decode_meta(&cut), Err(NupError::InvalidMeta(_))));
    }

    #[test]
    fn meta_keeps_spec_numbering() {
        let records = vec![
            (TLV_NPDM, b"npdm".to_vec()),
            (TLV_BUILD_ID, vec![7; 32]),
            (TLV_SOURCE_DUMP, b"dump".to_vec()),
            (TLV_LOCALIZED_ICONS, Vec::new()),
            (0x8000, b"vendor".to_vec()),
        ];
        let block = encode_meta(&records).unwrap();
        assert_eq!(decode_meta(&block).unwrap(), records);
    }

    #[test]
    fn meta_renumbers_zero_based_blocks() {
        let spec = vec![
            (TLV_NPDM, b"npdm".to_vec()),
            (TLV_BUILD_ID, vec![7; 32]),
            (TLV_SOURCE_DUMP, b"dump".to_vec()),
            (TLV_LOCALIZED_ICONS, Vec::new()),
            (0x8000, b"vendor".to_vec()),
        ];
        let shifted = |records: &[(u16, Vec<u8>)]| {
            let block: Vec<_> = records
                .iter()
                .map(|(ty, payload)| {
                    (
                        if *ty <= TLV_LOCALIZED_ICONS {
                            ty - 1
                        } else {
                            *ty
                        },
                        payload.clone(),
                    )
                })
                .collect();
            encode_meta(&block).unwrap()
        };
        assert_eq!(decode_meta(&shifted(&spec)).unwrap(), spec);
        // Without an NPDM, the source dump name read as a build id marks it.
        assert_eq!(decode_meta(&shifted(&spec[2..])).unwrap(), spec[2..]);
    }

    #[test]
    fn localized_records_round_trip_sorted_and_reject_bad_tags() {
        let entries = vec![
            ("JA".to_string(), "ゲーム".as_bytes().to_vec()),
            ("en-us".to_string(), b"Game".to_vec()),
        ];
        let payload = encode_localized(&entries).unwrap();
        assert_eq!(
            decode_localized(&payload).unwrap(),
            vec![
                ("en-us".to_string(), b"Game".to_vec()),
                ("ja".to_string(), "ゲーム".as_bytes().to_vec()),
            ]
        );
        assert!(encode_localized(&[(String::new(), vec![1])]).is_err());
        assert!(encode_localized(&[("en".into(), vec![]), ("EN".into(), vec![])]).is_err());
        let mut dup = payload.clone();
        dup.extend_from_slice(&payload);
        assert!(decode_localized(&dup).is_err());
        assert!(decode_localized(&payload[..payload.len() - 1]).is_err());
        assert!(decode_localized(&[0, 0, 0, 0, 0]).is_err());
    }

    #[test]
    fn localized_records_are_capped() {
        let entries: Vec<(String, Vec<u8>)> = (0..=MAX_LOCALIZED_RECORDS)
            .map(|i| (format!("x{i}"), Vec::new()))
            .collect();
        let over = encode_localized(&entries).unwrap();
        assert!(matches!(
            decode_localized(&over),
            Err(NupError::LimitExceeded(_))
        ));
        let at_cap = encode_localized(&entries[1..]).unwrap();
        assert_eq!(
            decode_localized(&at_cap).unwrap().len(),
            MAX_LOCALIZED_RECORDS
        );
    }

    #[test]
    fn uuid_uses_identity_fields_in_order() {
        let rec = |title_id, version, kind| PackageRecord {
            title_id,
            root_dir: 0,
            exefs_dir: NO_DIR,
            romfs_dir: NO_DIR,
            version,
            kind,
            flags: 0,
            meta_offset: 0,
            meta_size: 0,
        };
        let mut expected = Vec::new();
        expected.extend_from_slice(&5u64.to_le_bytes());
        expected.extend_from_slice(&6u32.to_le_bytes());
        expected.push(2);
        assert_eq!(uuid(&[rec(5, 6, 2)]), array(&sha256(&expected), 0));
        assert_ne!(uuid(&[rec(5, 6, 2)]), uuid(&[rec(5, 6, 1)]));
    }
}
