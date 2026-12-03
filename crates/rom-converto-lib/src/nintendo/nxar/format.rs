//! Wire constants and explicit little-endian encoding of every NX record
//! (spec sections 3 to 7). Decoding checks fixed values, flag bits, and
//! reserved bytes of one record; rules that span records live in the reader.

use super::error::{NxarError, NxarResult, format_err};

pub(crate) const MAGIC: &[u8; 4] = b"NXAR";
pub(crate) const PAGE_SIZE: u64 = 4096;
pub(crate) const HEADER_SIZE: usize = 256;
pub(crate) const DATA_OFFSET: u64 = 8192;
pub(crate) const CHECK_SIZE: u64 = 16384;
pub(crate) const NO_INDEX: u32 = u32::MAX;

pub(crate) const CATALOG_HEADER: u64 = 128;
pub(crate) const APP_ROW: u64 = 80;
pub(crate) const PROGRAM_ROW: u64 = 64;
pub(crate) const SNAPSHOT_ROW: u64 = 120;
pub(crate) const LOCALIZED_ROW: u64 = 24;
pub(crate) const DEPENDENCY_ROW: u64 = 56;
pub(crate) const EXTENSION_ROW: u64 = 32;
pub(crate) const MANIFEST_HEADER: u64 = 96;
pub(crate) const DIR_ROW: u64 = 16;
pub(crate) const FILE_ROW: u64 = 64;
pub(crate) const ENTRY_ROW: u64 = 24;
pub(crate) const REF_ROW: u64 = 4;
pub(crate) const MEDIA_HEADER: u64 = 32;
pub(crate) const MEDIA_ROW: u64 = 64;
pub(crate) const BLOCK_ROW: u64 = 24;

pub(crate) const EXT_HISTORY: u32 = 0x0001_0004;
pub(crate) const EXT_NATIVE_METADATA: u32 = 0x0001_0005;
pub(crate) const EXT_RECIPES: u32 = 0x0001_0006;
pub(crate) const EXT_SOURCE_RESOURCES: u32 = 0x0001_0008;
pub(crate) const EXT_EXTRA_FILES: u32 = 0x0001_0009;

pub(crate) const MAX_CATALOG: u64 = 16 << 20;
pub(crate) const MAX_APPS: u32 = 4096;
pub(crate) const MAX_PROGRAMS: u32 = 16384;
pub(crate) const MAX_SNAPSHOTS: u32 = 65536;
pub(crate) const MAX_LOCALIZED: u32 = 16384;
pub(crate) const MAX_DEPENDENCIES: u32 = 32768;
pub(crate) const MAX_EXTENSIONS: u32 = 4096;
pub(crate) const MAX_MEDIA: u32 = 65535;
pub(crate) const MAX_MEDIA_PAYLOAD: u64 = 64 << 20;
pub(crate) const MAX_MEDIA_REGION: u64 = 4 << 30;
pub(crate) const MAX_MANIFEST: u64 = 4 << 30;
/// Largest Manifest the writer emits and the reader loads into memory.
pub(crate) const MANIFEST_BUDGET: u64 = 128 << 20;
pub(crate) const MAX_DIRECTORIES: u32 = 16_777_216;
pub(crate) const MAX_FILES: u32 = 33_554_432;
pub(crate) const MAX_ENTRIES: u32 = 50_331_648;
pub(crate) const MAX_NAME: u32 = 4096;
pub(crate) const MAX_PATH_POOL: u64 = 2 << 30;
pub(crate) const MAX_BLOCKS: u64 = 1 << 32;
pub(crate) const MAX_DEPTH: usize = 256;
pub(crate) const MAX_BLOCK_LOGICAL: u32 = 1 << 20;
pub(crate) const MAX_BLOCK_STORED: u32 = (1 << 20) + (64 << 10);
pub(crate) const MAX_SOURCE_RESOURCES: usize = 4096;
pub(crate) const MAX_STRING: u32 = 4096;
pub(crate) const MAX_DISPLAY_VERSION: u32 = 256;
pub(crate) const MAX_LANGUAGE: u32 = 63;

pub(crate) const CODEC_RAW: u8 = 0;
pub(crate) const CODEC_ZSTD: u8 = 1;
pub(crate) const KIND_DIR: u8 = 1;
pub(crate) const KIND_FILE: u8 = 2;

pub(crate) const MEDIA_PNG: u16 = 1;
pub(crate) const MEDIA_JPEG: u16 = 2;
pub(crate) const MEDIA_NPDM: u16 = 3;
pub(crate) const MEDIA_NACP: u16 = 4;
pub(crate) const MEDIA_OPAQUE: u16 = 5;

/// Snapshot flag bit 0: `build_id` is nonzero.
pub(crate) const SNAP_BUILD_ID: u8 = 1;
/// Snapshot flag bit 1: `content_id` holds an add-on title ID.
pub(crate) const SNAP_ADDON: u8 = 2;
pub(crate) const APP_HAS_BASE: u8 = 1;
pub(crate) const APP_HAS_DLC: u8 = 2;

/// CRC-32C (Castagnoli), the header and integrity-table checksum.
pub(crate) static CRC32C: crc::Crc<u32, crc::Table<16>> =
    crc::Crc::<u32, crc::Table<16>>::new(&crc::CRC_32_ISCSI);

pub(crate) fn rd16(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

pub(crate) fn rd32(b: &[u8], at: usize) -> u32 {
    let mut a = [0u8; 4];
    a.copy_from_slice(&b[at..at + 4]);
    u32::from_le_bytes(a)
}

pub(crate) fn rd64(b: &[u8], at: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(a)
}

pub(crate) fn rd_array<const N: usize>(b: &[u8], at: usize) -> [u8; N] {
    let mut a = [0u8; N];
    a.copy_from_slice(&b[at..at + N]);
    a
}

pub(crate) fn wr16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}

pub(crate) fn wr32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

pub(crate) fn wr64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

pub(crate) fn is_zero(b: &[u8]) -> bool {
    b.iter().all(|&x| x == 0)
}

pub(crate) fn align_up(v: u64, a: u64) -> Option<u64> {
    v.checked_next_multiple_of(a)
}

/// Lowercase ASCII BCP 47 tag: 1 to 63 bytes of `-`-separated segments of
/// 1 to 8 `[a-z0-9]`.
pub(crate) fn valid_language(tag: &[u8]) -> bool {
    !tag.is_empty()
        && tag.len() <= MAX_LANGUAGE as usize
        && tag.split(|&c| c == b'-').all(|seg| {
            (1..=8).contains(&seg.len())
                && seg
                    .iter()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

/// Catalog string bytes: UTF-8 without NUL.
pub(crate) fn valid_text(b: &[u8]) -> bool {
    !b.contains(&0) && std::str::from_utf8(b).is_ok()
}

fn reserved(b: &[u8], what: &str) -> NxarResult<()> {
    if is_zero(b) {
        Ok(())
    } else {
        Err(format_err(format!("nonzero reserved bytes in {what}")))
    }
}

/// Places consecutive tables after a section header: every present table
/// starts at the next multiple of its alignment, empty tables get offset
/// zero. Returns each offset and the end of the last table, or `None` on
/// overflow.
pub(crate) fn table_layout(start: u64, tables: &[(u64, u64, u64)]) -> Option<(Vec<u64>, u64)> {
    let mut cursor = start;
    let mut offsets = Vec::with_capacity(tables.len());
    for &(count, width, align) in tables {
        if count == 0 {
            offsets.push(0);
            continue;
        }
        cursor = align_up(cursor, align)?;
        offsets.push(cursor);
        cursor = cursor.checked_add(count.checked_mul(width)?)?;
    }
    Some((offsets, cursor))
}

/// `NxStringRef`: a Catalog string-pool range, or absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StrRef {
    pub off: u32,
    pub len: u32,
}

impl StrRef {
    pub const ABSENT: Self = Self {
        off: NO_INDEX,
        len: 0,
    };

    fn read(b: &[u8], at: usize) -> Self {
        Self {
            off: rd32(b, at),
            len: rd32(b, at + 4),
        }
    }

    fn write(self, b: &mut [u8], at: usize) {
        wr32(b, at, self.off);
        wr32(b, at + 4, self.len);
    }
}

/// `NxHeader`, one 256-byte slot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Header {
    pub minor: u16,
    pub archive_size: u64,
    pub catalog_offset: u64,
    pub catalog_size: u64,
    pub media_offset: u64,
    pub media_size: u64,
    pub data_offset: u64,
    pub data_size: u64,
    pub manifest_offset: u64,
    pub manifest_size: u64,
    pub index_offset: u64,
    pub block_count: u64,
    pub integrity_offset: u64,
    pub integrity_size: u64,
    pub catalog_sha256: [u8; 32],
    pub manifest_sha256: [u8; 32],
    pub index_sha256: [u8; 32],
    pub generation: u64,
}

impl Header {
    pub fn encode(&self) -> [u8; HEADER_SIZE] {
        let mut b = [0u8; HEADER_SIZE];
        b[0..4].copy_from_slice(MAGIC);
        wr16(&mut b, 6, self.minor);
        wr32(&mut b, 8, HEADER_SIZE as u32);
        wr16(&mut b, 12, 1);
        wr64(&mut b, 16, self.archive_size);
        wr64(&mut b, 24, self.catalog_offset);
        wr64(&mut b, 32, self.catalog_size);
        wr64(&mut b, 40, self.media_offset);
        wr64(&mut b, 48, self.media_size);
        wr64(&mut b, 56, self.data_offset);
        wr64(&mut b, 64, self.data_size);
        wr64(&mut b, 72, self.manifest_offset);
        wr64(&mut b, 80, self.manifest_size);
        wr64(&mut b, 88, self.index_offset);
        wr64(&mut b, 96, self.block_count);
        wr64(&mut b, 104, self.integrity_offset);
        wr64(&mut b, 112, self.integrity_size);
        b[120..152].copy_from_slice(&self.catalog_sha256);
        b[152..184].copy_from_slice(&self.manifest_sha256);
        b[184..216].copy_from_slice(&self.index_sha256);
        wr64(&mut b, 216, self.generation);
        wr32(&mut b, 224, CHECK_SIZE as u32);
        let crc = CRC32C.checksum(&b[..252]);
        wr32(&mut b, 252, crc);
        b
    }

    /// Decodes a slot whose magic and CRC were already checked.
    pub fn decode(b: &[u8]) -> NxarResult<Self> {
        let minor = rd16(b, 6);
        if rd16(b, 4) != 0 || !(2..=3).contains(&minor) || rd32(b, 8) != HEADER_SIZE as u32 {
            return Err(NxarError::Unsupported(format!(
                "header version {}.{minor}",
                rd16(b, 4)
            )));
        }
        if rd16(b, 12) != 1 || rd16(b, 14) != 0 {
            return Err(NxarError::Unsupported("unknown header feature bits".into()));
        }
        if u64::from(rd32(b, 224)) != CHECK_SIZE {
            return Err(format_err("header check size is not 16384"));
        }
        reserved(&b[228..252], "NxHeader")?;
        Ok(Self {
            minor,
            archive_size: rd64(b, 16),
            catalog_offset: rd64(b, 24),
            catalog_size: rd64(b, 32),
            media_offset: rd64(b, 40),
            media_size: rd64(b, 48),
            data_offset: rd64(b, 56),
            data_size: rd64(b, 64),
            manifest_offset: rd64(b, 72),
            manifest_size: rd64(b, 80),
            index_offset: rd64(b, 88),
            block_count: rd64(b, 96),
            integrity_offset: rd64(b, 104),
            integrity_size: rd64(b, 112),
            catalog_sha256: rd_array(b, 120),
            manifest_sha256: rd_array(b, 152),
            index_sha256: rd_array(b, 184),
            generation: rd64(b, 216),
        })
    }
}

/// `NxCatalogHeader`. Table order: application, program, snapshot,
/// localized entry, dependency, extension.
#[derive(Debug, Clone, Default)]
pub(crate) struct CatalogHeader {
    pub total_size: u64,
    pub counts: [u32; 6],
    pub offsets: [u64; 6],
    pub string_offset: u64,
    pub string_size: u64,
}

pub(crate) const CATALOG_WIDTHS: [u64; 6] = [
    APP_ROW,
    PROGRAM_ROW,
    SNAPSHOT_ROW,
    LOCALIZED_ROW,
    DEPENDENCY_ROW,
    EXTENSION_ROW,
];

impl CatalogHeader {
    pub fn encode(&self, b: &mut [u8]) {
        b[0..4].copy_from_slice(b"NXCT");
        wr16(b, 4, 1);
        wr16(b, 6, CATALOG_HEADER as u16);
        wr64(b, 8, self.total_size);
        for i in 0..6 {
            wr32(b, 20 + 4 * i, self.counts[i]);
            wr64(b, 48 + 8 * i, self.offsets[i]);
        }
        wr64(b, 96, self.string_offset);
        wr64(b, 104, self.string_size);
    }

    pub fn decode(b: &[u8]) -> NxarResult<Self> {
        if &b[0..4] != b"NXCT" || rd16(b, 4) != 1 || u64::from(rd16(b, 6)) != CATALOG_HEADER {
            return Err(format_err("bad NxCatalogHeader identity"));
        }
        if rd32(b, 16) != 0 {
            return Err(format_err("nonzero Catalog flags"));
        }
        reserved(&b[44..48], "NxCatalogHeader")?;
        reserved(&b[112..128], "NxCatalogHeader")?;
        let mut h = Self {
            total_size: rd64(b, 8),
            string_offset: rd64(b, 96),
            string_size: rd64(b, 104),
            ..Self::default()
        };
        for i in 0..6 {
            h.counts[i] = rd32(b, 20 + 4 * i);
            h.offsets[i] = rd64(b, 48 + 8 * i);
        }
        Ok(h)
    }
}

/// `NxApplication`.
#[derive(Debug, Clone)]
pub(crate) struct AppRow {
    pub id: u64,
    pub platform: u8,
    pub flags: u8,
    pub first_program: u32,
    pub program_count: u32,
    pub first_snapshot: u32,
    pub snapshot_count: u32,
    pub title: StrRef,
    pub publisher: StrRef,
    pub icon: u32,
    pub first_localized: u32,
    pub localized_count: u32,
    pub nacp: u32,
    pub first_opaque: u32,
    pub opaque_count: u32,
    pub metadata_snapshot: u32,
}

impl AppRow {
    pub fn encode(&self, b: &mut [u8]) {
        wr64(b, 0, self.id);
        b[8] = self.platform;
        b[9] = self.flags;
        wr32(b, 12, self.first_program);
        wr32(b, 16, self.program_count);
        wr32(b, 20, self.first_snapshot);
        wr32(b, 24, self.snapshot_count);
        self.title.write(b, 28);
        self.publisher.write(b, 36);
        wr32(b, 44, self.icon);
        wr32(b, 48, self.first_localized);
        wr32(b, 52, self.localized_count);
        wr32(b, 56, self.nacp);
        wr32(b, 60, self.first_opaque);
        wr32(b, 64, self.opaque_count);
        wr32(b, 68, self.metadata_snapshot);
    }

    pub fn decode(b: &[u8]) -> NxarResult<Self> {
        reserved(&b[10..12], "NxApplication")?;
        reserved(&b[72..80], "NxApplication")?;
        Ok(Self {
            id: rd64(b, 0),
            platform: b[8],
            flags: b[9],
            first_program: rd32(b, 12),
            program_count: rd32(b, 16),
            first_snapshot: rd32(b, 20),
            snapshot_count: rd32(b, 24),
            title: StrRef::read(b, 28),
            publisher: StrRef::read(b, 36),
            icon: rd32(b, 44),
            first_localized: rd32(b, 48),
            localized_count: rd32(b, 52),
            nacp: rd32(b, 56),
            first_opaque: rd32(b, 60),
            opaque_count: rd32(b, 64),
            metadata_snapshot: rd32(b, 68),
        })
    }
}

/// `NxProgram`.
#[derive(Debug, Clone)]
pub(crate) struct ProgramRow {
    pub id: u64,
    pub app_index: u32,
    pub kind: u8,
    pub flags: u8,
    pub content_id: [u8; 16],
    pub first_snapshot: u32,
    pub snapshot_count: u32,
    pub npdm: u32,
}

impl ProgramRow {
    pub fn encode(&self, b: &mut [u8]) {
        wr64(b, 0, self.id);
        wr32(b, 8, self.app_index);
        b[12] = self.kind;
        b[13] = self.flags;
        b[16..32].copy_from_slice(&self.content_id);
        wr32(b, 32, self.first_snapshot);
        wr32(b, 36, self.snapshot_count);
        wr32(b, 40, self.npdm);
    }

    pub fn decode(b: &[u8]) -> NxarResult<Self> {
        reserved(&b[14..16], "NxProgram")?;
        reserved(&b[44..64], "NxProgram")?;
        Ok(Self {
            id: rd64(b, 0),
            app_index: rd32(b, 8),
            kind: b[12],
            flags: b[13],
            content_id: rd_array(b, 16),
            first_snapshot: rd32(b, 32),
            snapshot_count: rd32(b, 36),
            npdm: rd32(b, 40),
        })
    }
}

/// `NxSnapshot`.
#[derive(Debug, Clone)]
pub(crate) struct SnapshotRow {
    pub program_index: u32,
    pub kind: u8,
    pub flags: u8,
    pub version: u32,
    pub root_dir: u32,
    pub logical_size: u64,
    pub display_version: StrRef,
    pub content_id: [u8; 16],
    pub first_dependency: u32,
    pub dependency_count: u32,
    pub identity: [u8; 32],
    pub build_id: [u8; 32],
}

impl SnapshotRow {
    pub fn encode(&self, b: &mut [u8]) {
        wr32(b, 0, self.program_index);
        b[4] = self.kind;
        b[5] = self.flags;
        wr32(b, 8, self.version);
        wr32(b, 12, self.root_dir);
        wr64(b, 16, self.logical_size);
        self.display_version.write(b, 24);
        b[32..48].copy_from_slice(&self.content_id);
        wr32(b, 48, self.first_dependency);
        wr32(b, 52, self.dependency_count);
        b[56..88].copy_from_slice(&self.identity);
        b[88..120].copy_from_slice(&self.build_id);
    }

    pub fn decode(b: &[u8]) -> NxarResult<Self> {
        reserved(&b[6..8], "NxSnapshot")?;
        Ok(Self {
            program_index: rd32(b, 0),
            kind: b[4],
            flags: b[5],
            version: rd32(b, 8),
            root_dir: rd32(b, 12),
            logical_size: rd64(b, 16),
            display_version: StrRef::read(b, 24),
            content_id: rd_array(b, 32),
            first_dependency: rd32(b, 48),
            dependency_count: rd32(b, 52),
            identity: rd_array(b, 56),
            build_id: rd_array(b, 88),
        })
    }
}

/// `NxLocalizedEntry`; the layout is shared with the history extension.
#[derive(Debug, Clone)]
pub(crate) struct LocalizedRow {
    pub language: StrRef,
    pub title: StrRef,
    pub icon: u32,
}

impl LocalizedRow {
    pub fn encode(&self, b: &mut [u8]) {
        self.language.write(b, 0);
        self.title.write(b, 8);
        wr32(b, 16, self.icon);
    }

    pub fn decode(b: &[u8]) -> NxarResult<Self> {
        if rd32(b, 20) != 0 {
            return Err(format_err("nonzero localized entry flags"));
        }
        Ok(Self {
            language: StrRef::read(b, 0),
            title: StrRef::read(b, 8),
            icon: rd32(b, 16),
        })
    }
}

/// `NxDependency`.
#[derive(Debug, Clone)]
pub(crate) struct DependencyRow {
    pub kind: u8,
    pub content_id: Option<[u8; 16]>,
    pub target: [u8; 32],
}

impl DependencyRow {
    pub fn encode(&self, b: &mut [u8]) {
        b[0] = self.kind;
        if let Some(id) = self.content_id {
            b[1] = 1;
            b[4..20].copy_from_slice(&id);
        }
        b[20..52].copy_from_slice(&self.target);
    }

    pub fn decode(b: &[u8]) -> NxarResult<Self> {
        reserved(&b[2..4], "NxDependency")?;
        reserved(&b[52..56], "NxDependency")?;
        let flags = b[1];
        let content_id: [u8; 16] = rd_array(b, 4);
        if flags & !1 != 0 || (flags & 1 != 0) == is_zero(&content_id) {
            return Err(format_err(
                "dependency content ID flag disagrees with its value",
            ));
        }
        Ok(Self {
            kind: b[0],
            content_id: (flags & 1 != 0).then_some(content_id),
            target: rd_array(b, 20),
        })
    }
}

/// `NxExtension`.
#[derive(Debug, Clone)]
pub(crate) struct ExtensionRow {
    pub ty: u32,
    pub flags: u32,
    pub owner_kind: u16,
    pub owner_index: u32,
    pub data_offset: u64,
    pub data_size: u64,
}

impl ExtensionRow {
    pub fn encode(&self, b: &mut [u8]) {
        wr32(b, 0, self.ty);
        wr32(b, 4, self.flags);
        wr16(b, 8, self.owner_kind);
        wr32(b, 12, self.owner_index);
        wr64(b, 16, self.data_offset);
        wr64(b, 24, self.data_size);
    }

    pub fn decode(b: &[u8]) -> NxarResult<Self> {
        reserved(&b[10..12], "NxExtension")?;
        Ok(Self {
            ty: rd32(b, 0),
            flags: rd32(b, 4),
            owner_kind: rd16(b, 8),
            owner_index: rd32(b, 12),
            data_offset: rd64(b, 16),
            data_size: rd64(b, 24),
        })
    }
}

/// `NxMediaRegionHeader`.
#[derive(Debug, Clone)]
pub(crate) struct MediaHeader {
    pub total_size: u64,
    pub count: u32,
    pub payload_offset: u32,
}

impl MediaHeader {
    pub fn encode(&self, b: &mut [u8]) {
        b[0..4].copy_from_slice(b"NXMD");
        wr16(b, 4, 1);
        wr16(b, 6, MEDIA_HEADER as u16);
        wr64(b, 8, self.total_size);
        wr32(b, 16, self.count);
        wr16(b, 20, MEDIA_ROW as u16);
        wr32(b, 24, MEDIA_HEADER as u32);
        wr32(b, 28, self.payload_offset);
    }

    pub fn decode(b: &[u8]) -> NxarResult<Self> {
        if &b[0..4] != b"NXMD"
            || rd16(b, 4) != 1
            || u64::from(rd16(b, 6)) != MEDIA_HEADER
            || u64::from(rd16(b, 20)) != MEDIA_ROW
            || u64::from(rd32(b, 24)) != MEDIA_HEADER
        {
            return Err(format_err("bad NxMediaRegionHeader"));
        }
        reserved(&b[22..24], "NxMediaRegionHeader")?;
        Ok(Self {
            total_size: rd64(b, 8),
            count: rd32(b, 16),
            payload_offset: rd32(b, 28),
        })
    }
}

/// `NxMediaRecord`.
#[derive(Debug, Clone)]
pub(crate) struct MediaRow {
    pub kind: u16,
    pub size: u64,
    pub offset: u64,
    pub sha256: [u8; 32],
}

impl MediaRow {
    pub fn encode(&self, b: &mut [u8]) {
        wr16(b, 0, self.kind);
        wr64(b, 4, self.size);
        wr64(b, 12, self.size);
        wr64(b, 20, self.offset);
        b[28..60].copy_from_slice(&self.sha256);
    }

    pub fn decode(b: &[u8]) -> NxarResult<Self> {
        reserved(&b[60..64], "NxMediaRecord")?;
        if b[2] != 0 || b[3] != 0 || rd64(b, 4) != rd64(b, 12) {
            return Err(format_err("media record codec, flags or sizes are invalid"));
        }
        Ok(Self {
            kind: rd16(b, 0),
            size: rd64(b, 4),
            offset: rd64(b, 20),
            sha256: rd_array(b, 28),
        })
    }
}

/// `NxManifestHeader`. Table order: directory, file, entry, block reference.
#[derive(Debug, Clone, Default)]
pub(crate) struct ManifestHeader {
    pub total_size: u64,
    pub counts: [u32; 4],
    pub offsets: [u64; 4],
    pub pool_offset: u64,
    pub pool_size: u64,
}

pub(crate) const MANIFEST_TABLES: [(u64, u64); 4] =
    [(DIR_ROW, 8), (FILE_ROW, 8), (ENTRY_ROW, 8), (REF_ROW, 4)];

impl ManifestHeader {
    pub fn encode(&self, b: &mut [u8]) {
        b[0..4].copy_from_slice(b"NXMF");
        wr16(b, 4, 1);
        wr16(b, 6, MANIFEST_HEADER as u16);
        wr64(b, 8, self.total_size);
        for i in 0..4 {
            wr32(b, 16 + 4 * i, self.counts[i]);
            wr64(b, 32 + 8 * i, self.offsets[i]);
        }
        wr64(b, 64, self.pool_offset);
        wr64(b, 72, self.pool_size);
    }

    pub fn decode(b: &[u8]) -> NxarResult<Self> {
        if &b[0..4] != b"NXMF" || rd16(b, 4) != 1 || u64::from(rd16(b, 6)) != MANIFEST_HEADER {
            return Err(format_err("bad NxManifestHeader identity"));
        }
        reserved(&b[80..96], "NxManifestHeader")?;
        let mut h = Self {
            total_size: rd64(b, 8),
            pool_offset: rd64(b, 64),
            pool_size: rd64(b, 72),
            ..Self::default()
        };
        for i in 0..4 {
            h.counts[i] = rd32(b, 16 + 4 * i);
            h.offsets[i] = rd64(b, 32 + 8 * i);
        }
        Ok(h)
    }
}

/// `NxDirectory`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct DirRow {
    pub first: u32,
    pub count: u32,
}

impl DirRow {
    pub fn encode(&self, b: &mut [u8]) {
        wr32(b, 0, self.first);
        wr32(b, 4, self.count);
    }

    pub fn decode(b: &[u8]) -> NxarResult<Self> {
        reserved(&b[8..16], "NxDirectory")?;
        Ok(Self {
            first: rd32(b, 0),
            count: rd32(b, 4),
        })
    }
}

/// `NxDirectoryEntry`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct EntryRow {
    pub name_offset: u64,
    pub name_len: u32,
    pub target: u32,
    pub kind: u8,
}

impl EntryRow {
    pub fn encode(&self, b: &mut [u8]) {
        wr64(b, 0, self.name_offset);
        wr32(b, 8, self.name_len);
        wr32(b, 12, self.target);
        b[16] = self.kind;
    }

    pub fn decode(b: &[u8]) -> NxarResult<Self> {
        reserved(&b[17..24], "NxDirectoryEntry")?;
        Ok(Self {
            name_offset: rd64(b, 0),
            name_len: rd32(b, 8),
            target: rd32(b, 12),
            kind: b[16],
        })
    }
}

/// `NxFile`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FileRow {
    pub size: u64,
    pub first_ref: u32,
    pub block_count: u32,
    pub chunk_log2: u8,
    pub sha256: [u8; 32],
}

impl FileRow {
    pub fn encode(&self, b: &mut [u8]) {
        wr64(b, 0, self.size);
        wr32(b, 8, self.first_ref);
        wr32(b, 12, self.block_count);
        b[16] = self.chunk_log2;
        b[20..52].copy_from_slice(&self.sha256);
    }

    pub fn decode(b: &[u8]) -> NxarResult<Self> {
        reserved(&b[17..20], "NxFile")?;
        reserved(&b[52..64], "NxFile")?;
        Ok(Self {
            size: rd64(b, 0),
            first_ref: rd32(b, 8),
            block_count: rd32(b, 12),
            chunk_log2: b[16],
            sha256: rd_array(b, 20),
        })
    }
}

/// `NxBlock`, one hot block index row.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BlockRow {
    pub offset: u64,
    pub stored: u32,
    pub logical: u32,
    pub codec: u8,
    pub first_check: u32,
}

impl BlockRow {
    pub fn encode(&self, b: &mut [u8]) {
        wr64(b, 0, self.offset);
        wr32(b, 8, self.stored);
        wr32(b, 12, self.logical);
        b[16] = self.codec;
        wr32(b, 20, self.first_check);
    }

    pub fn decode(b: &[u8]) -> NxarResult<Self> {
        reserved(&b[17..20], "NxBlock")?;
        Ok(Self {
            offset: rd64(b, 0),
            stored: rd32(b, 8),
            logical: rd32(b, 12),
            codec: b[16],
            first_check: rd32(b, 20),
        })
    }

    /// Number of 16 KiB integrity slices this block owns.
    pub fn checks(&self) -> u64 {
        u64::from(self.logical).div_ceil(CHECK_SIZE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32c_check_value() {
        assert_eq!(CRC32C.checksum(b"123456789"), 0xe306_9283);
    }

    #[test]
    fn header_round_trips_and_rejects_reserved_bytes() {
        let h = Header {
            minor: 2,
            archive_size: 9000,
            catalog_offset: 8192,
            catalog_size: 128,
            manifest_offset: 8320,
            manifest_size: 96,
            catalog_sha256: [7; 32],
            ..Header::default()
        };
        let mut b = h.encode();
        assert_eq!(Header::decode(&b).unwrap(), h);
        b[240] = 1;
        assert!(matches!(Header::decode(&b), Err(NxarError::Format(_))));
        let mut b = h.encode();
        b[14] = 1;
        assert!(matches!(Header::decode(&b), Err(NxarError::Unsupported(_))));
    }

    #[test]
    fn layout_skips_empty_tables_and_aligns() {
        let (offsets, end) =
            table_layout(96, &[(1, 16, 8), (0, 64, 8), (1, 24, 8), (3, 4, 4)]).unwrap();
        assert_eq!(offsets, vec![96, 0, 112, 136]);
        assert_eq!(end, 148);
    }
}
