//! `info` extractor for 3DS (CTR) ROM containers.
//!
//! Detects CIA / NCSD / NCCH at the magic level and surfaces the same
//! per-format metadata the verify path exposes plus a parsed SMDH (and
//! its 48x48 icon as PNG) when one is available. CIA inputs without a
//! MetaData block fall back to ExeFS extraction from the boot content.

use crate::info::{ContentKind, Image};
use crate::keys::console::ConsoleKey;
use crate::nintendo::ctr::bundle::{BundleEntry, BundleKind, list_bundle};
use crate::nintendo::ctr::constants::{
    CTR_MEDIA_UNIT_SIZE, NCCH_FLAGS7_FIXED_KEY, NCCH_FLAGS7_SEED_CRYPTO, NCCH_MAGIC,
    NCCH_MAGIC_OFFSET, NCSD_PARTITION_COUNT, NCSD_PARTITION_ENTRY_SIZE,
    NCSD_PARTITION_TABLE_OFFSET, NCSD_TITLE_ID_OFFSET, TICKET_COMMON_KEY_IDX_OFFSET,
    TICKET_SIG_BODY_OFFSET, TICKET_TITLE_ID_OFFSET, TMD_CONTENT_COUNT_OFFSET,
    TMD_CONTENT_RECORD_SIZE, TMD_CONTENT_RECORDS_OFFSET, TMD_TITLE_VERSION_OFFSET,
    default_title_key_password,
};
use crate::nintendo::ctr::decrypt::util::{
    ContentReader, cbc_decrypt, derive_title_key_from_ticket, gen_iv,
};
use crate::nintendo::ctr::error::NintendoCTRError;
use crate::nintendo::ctr::exefs::read_icon_section;
use crate::nintendo::ctr::models::cia::{CIA_HEADER_SIZE, CiaHeader, CiaLayout, MetaData};
use crate::nintendo::ctr::models::ncch_header::NcchHeader;
use crate::nintendo::ctr::models::smdh::{AgeRating, SMDH_LARGE_ICON_DIM, SMDH_TOTAL_SIZE, Smdh};
use crate::nintendo::ctr::models::title_metadata::ContentChunkRecord;
use crate::nintendo::ctr::seed::SeedSource;
use crate::nintendo::ctr::title_key::error::TitleKeyError;
use crate::nintendo::ctr::title_key::generate_key;
use crate::nintendo::ctr::util::is_twl_title_id;
use crate::nintendo::ctr::z3ds::Z3dsReader;
use crate::nintendo::ctr::z3ds::models::{Z3DS_HEADER_SIZE, Z3DS_MAGIC, Z3dsHeader, Z3dsMetadata};
use crate::nintendo::ctr::{probe_cdn_title, read_tmd_title};
use crate::nintendo::ntr::info::{NtrBannerInfo, crc16, read_header_banner};
use crate::util::bytes::{cstr_ascii, u16_le};
use crate::util::embedded_keys::NoEmbeddedKeys;
use crate::util::extent_end;
use crate::util::pixel::{decode_rgb565_morton_tiled, encode_png};
use crate::util::positional_reader::PositionalReader;
use anyhow::{Context, Result, anyhow, bail};
use binrw::BinRead;
use byteorder::{BE, LE, ReadBytesExt};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufReader, Cursor, ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;

// Type erasure at the Z3DS recursion point so `read_info_from::<Z3dsReader<&mut dyn ReadSeek>>`
// is a fixed point instead of unbounded monomorphization.
pub(crate) trait ReadSeek: Read + Seek {}
impl<T: Read + Seek + ?Sized> ReadSeek for T {}

/// Metadata extracted from a CIA, NCSD, NCCH, or Z3DS-wrapped 3DS ROM.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct CtrInfo {
    pub format: CtrFormat,
    pub physical_bytes: u64,
    pub title_id: String,
    pub program_id: String,
    pub product_code: String,
    pub maker_code: String,
    pub maker_name: Option<String>,
    pub cartridge_size: Option<u64>,
    pub ncch_encrypted: bool,
    pub seed_crypto: bool,
    pub seed_found: Option<bool>,
    pub seed_keyy: Option<String>,
    /// Normalized Game/Update/DLC/Demo/System classification derived from
    /// `title_id`.
    #[serde(default)]
    pub content_kind: Option<ContentKind>,
    /// TMD title version of a CIA. `None` for other formats.
    #[serde(default)]
    pub title_version: Option<u16>,
    pub smdh: Option<CtrSmdhInfo>,
    pub icon: Option<Image>,
    pub small_icon: Option<Image>,
    #[serde(default)]
    pub compressed: bool,
    /// Z3DS container fields when the ROM is Z3DS compressed.
    #[serde(default)]
    pub z3ds: Option<CtrZ3dsInfo>,
    /// Key file entry of a missing key: `common1` and the like for a CIA's
    /// title key layer, `title key` for a CDN folder whose ticket is absent
    /// and whose forged title key does not fit, the title key secret and
    /// password entries when no key file or embedded key supplies them, or
    /// `slot0x2CKeyX` (or `3ds_fixed_system_key`) for the ExeFS icon of an
    /// encrypted NCCH.
    #[serde(default)]
    pub missing_key: Option<String>,
    /// True when the boot content of a CIA or CDN title stayed unread
    /// because its title key or its file is missing. The NCCH fields are
    /// then empty and `ncch_encrypted` is unknown.
    #[serde(default)]
    pub content_unread: bool,
    /// Banner of a DSiWare title's SRL, with its titles and icon. `None` for
    /// 3DS titles.
    #[serde(default)]
    pub srl_banner: Option<NtrBannerInfo>,
    /// NCSD partition table entries. Empty for non-NCSD inputs.
    #[serde(default)]
    pub ncsd_partitions: Vec<CtrPartitionEntry>,
    /// TMD content chunk entries. Empty for non-CIA inputs.
    #[serde(default)]
    pub cia_contents: Vec<CtrContentEntry>,
    /// Set when the input is an Azahar bundle archive (`.bcia`/`.bcci`/`.bcxi`);
    /// every other field describes the bootable member, not the container.
    #[serde(default)]
    pub bundle_kind: Option<BundleKind>,
    /// Every member title in archive order, up to the 50-member listing
    /// cap (`bundled_titles_truncated` reports more). Empty for non-bundle
    /// inputs.
    #[serde(default)]
    pub bundled_titles: Vec<CtrBundledTitle>,
    /// True when the bundle holds more members than the listing cap, so
    /// `bundled_titles` is truncated.
    #[serde(default)]
    pub bundled_titles_truncated: bool,
}

/// Which container format a ROM was detected as.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub enum CtrFormat {
    #[default]
    Unknown,
    Cia,
    Ncsd,
    Ncch,
    Threedsx,
    /// A CDN title folder: a TMD, an optional ticket and the content files.
    Cdn,
}

/// Fields of a parsed SMDH relevant to `info` output.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct CtrSmdhInfo {
    pub titles: Vec<CtrSmdhTitle>,
    pub region_lock: u32,
    pub region_names: Vec<String>,
    pub flags: u32,
    pub eula_version_major: u8,
    pub eula_version_minor: u8,
    pub age_ratings: Vec<CtrSmdhAgeRating>,
}

/// A single language entry from the SMDH title table.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct CtrSmdhTitle {
    pub language: String,
    pub short_description: String,
    pub long_description: String,
    pub publisher: String,
}

/// A single region's age rating from the SMDH age-rating block.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct CtrSmdhAgeRating {
    pub region: String,
    pub age: u8,
    pub pending: bool,
    pub banned: bool,
}

/// Header and metadata fields of a Z3DS container.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct CtrZ3dsInfo {
    /// Magic of the compressed ROM as the header names it: `CIA`, `NCSD`,
    /// `NCCH` or `3DSX`.
    pub underlying_magic: String,
    pub version: u8,
    /// Bytes of compressed ROM data.
    pub compressed_size: u64,
    /// Bytes of the original ROM.
    pub uncompressed_size: u64,
    /// Metadata items in file order, such as `compressor`, `date`,
    /// `maxframesize` and `zstdlevel`.
    pub metadata: Vec<CtrZ3dsMetadataItem>,
}

/// One item of a Z3DS metadata block, its value read as UTF-8.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct CtrZ3dsMetadataItem {
    pub name: String,
    pub value: String,
}

/// A single partition entry from an NCSD partition table.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct CtrPartitionEntry {
    pub index: u8,
    pub name: String,
    pub offset: u64,
    pub size: u64,
}

/// A single content entry from a CIA's TMD content chunk records.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct CtrContentEntry {
    pub index: u16,
    pub content_id: String,
    pub size: u64,
    pub encrypted: bool,
}

/// One member title bundled inside a `.bcia`/`.bcci`/`.bcxi` archive, in
/// archive order. A member the parser cannot read (unknown extension or
/// garbage bytes) still gets a row, as an `Unknown` format.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct CtrBundledTitle {
    pub name: String,
    pub size: u64,
    /// True for the bootable main: the CCI/3DS member of a `.bcci` or
    /// `.bcxi` bundle, or the CXI member of a `.bcxi` bundle. A `.bcia`, or
    /// a bundle with no CCI/3DS/CXI member, has no main.
    pub main: bool,
    pub format: CtrFormat,
    pub compressed: bool,
    pub encrypted: bool,
    pub title_id: String,
    pub content_kind: Option<ContentKind>,
    /// English SMDH long description when the member carries one.
    pub title: Option<String>,
    /// Z3DS container fields of a compressed member.
    #[serde(default)]
    pub z3ds: Option<CtrZ3dsInfo>,
    /// TMD title version of a CIA member.
    #[serde(default)]
    pub title_version: Option<u16>,
    /// NCCH product code, or the SRL game code of a DSiWare CIA.
    #[serde(default)]
    pub product_code: String,
    /// SMDH region names when the member carries an SMDH.
    #[serde(default)]
    pub region_names: Vec<String>,
    /// TMD content chunk entries of a CIA member.
    #[serde(default)]
    pub cia_contents: Vec<CtrContentEntry>,
}

/// Detects the ROM format at `path` and extracts its [`CtrInfo`] metadata,
/// checking a seed-crypto title's seed against the local databases of
/// `seeds`. A folder is read as a CDN title by [`read_cdn_info`], Azahar
/// bundle extensions are routed to [`read_bundle_info`], and everything
/// else is parsed in place.
pub fn read_info(path: &Path, seeds: &SeedSource) -> Result<CtrInfo> {
    if path.is_dir() {
        return read_cdn_info(path, seeds).with_context(|| format!("ctr info: {}", path.display()));
    }
    let physical_bytes = std::fs::metadata(path)
        .with_context(|| format!("ctr info: stat {}", path.display()))?
        .len();

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    if let Some(kind) = ext.as_deref().and_then(BundleKind::from_ext) {
        return read_bundle_info(path, kind, seeds);
    }
    let mut reader = BufReader::new(File::open(path)?);
    let mut info = read_info_from(&mut reader, seeds)
        .with_context(|| format!("ctr info: {}", path.display()))?;
    info.physical_bytes = physical_bytes;
    Ok(info)
}

/// Reads [`CtrInfo`] from any reader positioned at the start of a CIA, NCSD,
/// NCCH, 3DSX, or Z3DS image. `physical_bytes` is left at 0; callers that
/// know the container's on-disk size set it afterwards.
pub fn read_info_from<R: Read + Seek>(reader: &mut R, seeds: &SeedSource) -> Result<CtrInfo> {
    // Read may return short (Z3dsReader stops at frame boundaries), so
    // fill the probe until it is full or the source ends.
    let mut probe = [0u8; 0x104];
    let mut n = 0;
    while n < probe.len() {
        let k = reader.read(&mut probe[n..])?;
        if k == 0 {
            break;
        }
        n += k;
    }
    reader.seek(SeekFrom::Start(0))?;

    if n < 4 {
        return Err(anyhow!("ctr info: file is too small"));
    }

    if &probe[0..4] == Z3DS_MAGIC.as_slice() {
        return read_z3ds_info(reader, seeds);
    }

    if &probe[0..4] == b"3DSX" {
        return read_3dsx_info(reader);
    }

    // NCSD / NCCH have magic at 0x100; CIA has a 4-byte header_size at 0.
    if n >= 0x104 {
        let magic = &probe[0x100..0x104];
        if magic == NCCH_MAGIC.as_bytes() {
            return read_ncch_info(reader, seeds);
        }
        if magic == b"NCSD" {
            return read_ncsd_info(reader, seeds);
        }
    }
    let cia_hdr = u32::from_le_bytes(probe[0..4].try_into()?);
    if cia_hdr == CIA_HEADER_SIZE {
        return read_cia_info(reader, seeds);
    }

    Err(anyhow!("ctr info: unrecognized format"))
}

/// Reads an Azahar bundle archive (plain tar of decrypted members). The
/// result describes the bootable CCI/3DS or CXI member, or the first CIA
/// when the bundle has none; every member is listed in
/// [`CtrInfo::bundled_titles`] in archive order.
fn read_bundle_info(path: &Path, kind: BundleKind, seeds: &SeedSource) -> Result<CtrInfo> {
    let listing = list_bundle(path)?;
    let entries = &listing.entries;
    let truncated = listing.truncated;

    // The first entry ending .cci/.zcci/.3ds mirrors Azahar's
    // AutoOpenNCCHNCSD, which opens a CCI/3DS main over a CXI or CIA; the
    // CXI-then-CIA fallbacks below are rom-converto's own descriptive
    // choice for a bundle with no CCI/3DS main (a .bcia is handled by
    // Azahar's AM CIA path instead). Only a .bcxi boots a CXI, so the CXI
    // fallback is a main only there; the CIA fallback describes the file
    // but boots nothing.
    let bootable = entries.iter().position(|e| {
        [".cci", ".zcci", ".3ds"]
            .iter()
            .any(|ext| e.name.ends_with(ext))
    });
    let (primary_idx, primary_is_main) = bootable
        .map(|idx| (idx, true))
        .or_else(|| {
            entries
                .iter()
                .position(|e| [".cxi", ".zcxi"].iter().any(|ext| e.name.ends_with(ext)))
                .map(|idx| (idx, kind == BundleKind::Cxi))
        })
        .or_else(|| {
            entries
                .iter()
                .position(|e| [".cia", ".zcia"].iter().any(|ext| e.name.ends_with(ext)))
                .map(|idx| (idx, false))
        })
        .ok_or_else(|| anyhow!("ctr info: bundle contains no 3DS ROM at {}", path.display()))?;

    let physical_bytes = std::fs::metadata(path)?.len();
    // A .bcia has no main even when it holds a CCI or CXI, and a .bcci
    // never boots a CXI; a primary is a main only when the bundle kind
    // boots it.
    let has_main = kind != BundleKind::Cia && primary_is_main;
    let mut bundled_titles = Vec::with_capacity(entries.len());
    let mut primary_info = None;
    for (idx, entry) in entries.iter().enumerate() {
        let is_primary = idx == primary_idx;
        let is_main = has_main && is_primary;
        match read_bundle_member(path, entry, seeds) {
            Ok(info) => {
                let row = bundled_title_row(&info, entry, is_main);
                if is_primary {
                    primary_info = Some(info);
                }
                bundled_titles.push(row);
            }
            // The bootable member must parse; anything else (unknown
            // extension, garbage bytes) degrades to an Unknown row.
            Err(e) if is_primary => {
                return Err(e)
                    .with_context(|| format!("ctr info: {} in {}", entry.name, path.display()));
            }
            Err(_) => bundled_titles.push(unknown_bundled_title(entry)),
        }
    }
    let mut info = primary_info.expect("primary member parse failure returns early");
    info.physical_bytes = physical_bytes;
    info.bundle_kind = Some(kind);
    info.bundled_titles = bundled_titles;
    info.bundled_titles_truncated = truncated;
    Ok(info)
}

fn read_bundle_member(path: &Path, entry: &BundleEntry, seeds: &SeedSource) -> Result<CtrInfo> {
    let file = File::open(path)?;
    let mut reader = BufReader::new(PositionalReader::new(file, entry.offset, entry.size));
    read_info_from(&mut reader, seeds)
}

/// Reads the title ID and, for a CIA, the TMD title version from the headers
/// of the CIA, NCSD, NCCH, or Z3DS-wrapped ROM at `path`. An NCSD or NCCH
/// carries no title version, so its version is `None`.
///
/// # Errors
/// Returns an error for an unreadable file, an unrecognized format, a
/// malformed header, or a CIA whose TMD is not a 3DS title.
pub(crate) fn read_title_version(path: &Path) -> Result<(u64, Option<u16>)> {
    let mut reader = BufReader::new(File::open(path)?);
    read_title_version_from(&mut reader).with_context(|| format!("ctr title: {}", path.display()))
}

/// [`read_title_version`] for the member `entry` of the bundle at `bundle`.
///
/// # Errors
/// As [`read_title_version`].
pub(crate) fn read_bundle_entry_title_version(
    bundle: &Path,
    entry: &BundleEntry,
) -> Result<(u64, Option<u16>)> {
    let file = File::open(bundle)?;
    let mut reader = BufReader::new(PositionalReader::new(file, entry.offset, entry.size));
    read_title_version_from(&mut reader)
        .with_context(|| format!("ctr title: {} in {}", entry.name, bundle.display()))
}

fn read_title_version_from(mut reader: &mut dyn ReadSeek) -> Result<(u64, Option<u16>)> {
    let mut probe = [0u8; NCCH_MAGIC_OFFSET + 4];
    let mut n = 0;
    while n < probe.len() {
        let k = reader.read(&mut probe[n..])?;
        if k == 0 {
            break;
        }
        n += k;
    }
    reader.seek(SeekFrom::Start(0))?;
    if n < 4 {
        bail!("file is too small");
    }

    if &probe[0..4] == Z3DS_MAGIC.as_slice() {
        let mut header_buf = [0u8; Z3DS_HEADER_SIZE as usize];
        reader.read_exact(&mut header_buf)?;
        let header =
            Z3dsHeader::read(&mut Cursor::new(&header_buf)).context("parse Z3DS header")?;
        let payload_offset = u64::from(header.header_size) + u64::from(header.metadata_size);
        let mut z = Z3dsReader::open(reader, payload_offset, header.compressed_size)
            .context("Z3DS seek table")?;
        if z.len() != header.uncompressed_size {
            bail!("Z3DS seek table disagrees with header size");
        }
        refuse_nested_z3ds(&mut z)?;
        return read_title_version_from(&mut z);
    }

    // The title ID comes from the boot NCCH, as `read_info` reports it.
    if n == probe.len() {
        let magic = &probe[NCCH_MAGIC_OFFSET..];
        if magic == b"NCSD" || magic == NCCH_MAGIC.as_bytes() {
            let ncch_start = if magic == b"NCSD" {
                reader.seek(SeekFrom::Start(NCSD_PARTITION_TABLE_OFFSET as u64))?;
                let offset_mu = reader.read_u32::<LE>()?;
                if offset_mu == 0 {
                    bail!("NCSD has no boot partition");
                }
                u64::from(offset_mu) * u64::from(CTR_MEDIA_UNIT_SIZE)
            } else {
                0
            };
            reader.seek(SeekFrom::Start(ncch_start))?;
            let title_id = u64::from_le_bytes(read_ncch_header_at(&mut reader)?.titleid);
            return Ok((title_id, None));
        }
    }

    if u32::from_le_bytes(probe[0..4].try_into()?) == CIA_HEADER_SIZE {
        let mut header_buf = vec![0u8; CIA_HEADER_SIZE as usize];
        reader.read_exact(&mut header_buf)?;
        let cia_header =
            CiaHeader::read_le(&mut Cursor::new(&header_buf)).context("parse CIA header")?;
        reader.seek(SeekFrom::Start(cia_header.layout().tmd_start))?;
        let tmd = read_tmd_title(reader)?.ok_or_else(|| anyhow!("CIA TMD is not a 3DS title"))?;
        return Ok((tmd.title_id, Some(tmd.version)));
    }

    bail!("unrecognized format")
}

fn bundled_title_row(info: &CtrInfo, entry: &BundleEntry, is_main: bool) -> CtrBundledTitle {
    let title = info.smdh.as_ref().and_then(|smdh| {
        smdh.titles
            .iter()
            .find(|t| t.language == "English")
            .map(|t| t.long_description.clone())
            .filter(|t| !t.is_empty())
    });
    CtrBundledTitle {
        name: entry.name.clone(),
        size: entry.size,
        main: is_main,
        format: info.format,
        compressed: info.compressed,
        encrypted: info.ncch_encrypted || info.cia_contents.iter().any(|c| c.encrypted),
        title_id: info.title_id.clone(),
        content_kind: info.content_kind,
        title,
        z3ds: info.z3ds.clone(),
        title_version: info.title_version,
        product_code: info.product_code.clone(),
        region_names: info
            .smdh
            .as_ref()
            .map(|smdh| smdh.region_names.clone())
            .unwrap_or_default(),
        cia_contents: info.cia_contents.clone(),
    }
}

fn unknown_bundled_title(entry: &BundleEntry) -> CtrBundledTitle {
    CtrBundledTitle {
        name: entry.name.clone(),
        size: entry.size,
        main: false,
        format: CtrFormat::Unknown,
        compressed: false,
        encrypted: false,
        title_id: String::new(),
        content_kind: None,
        title: None,
        z3ds: None,
        title_version: None,
        product_code: String::new(),
        region_names: Vec::new(),
        cia_contents: Vec::new(),
    }
}

fn read_z3ds_info(reader: &mut dyn ReadSeek, seeds: &SeedSource) -> Result<CtrInfo> {
    let mut header_buf = vec![0u8; Z3DS_HEADER_SIZE as usize];
    reader.read_exact(&mut header_buf)?;
    let header =
        Z3dsHeader::read(&mut Cursor::new(&header_buf)).context("ctr info: parse Z3DS header")?;

    // Every item's data is under 64 KiB, so a block past the cap is
    // crafted; reading only the cap keeps its claimed size off the heap.
    reader.seek(SeekFrom::Start(u64::from(header.header_size)))?;
    let mut metadata = Vec::new();
    Read::take(
        &mut *reader,
        u64::from(header.metadata_size).min(Z3DS_METADATA_READ_CAP),
    )
    .read_to_end(&mut metadata)?;
    let z3ds = CtrZ3dsInfo {
        underlying_magic: cstr_ascii(&header.underlying_magic),
        version: header.version,
        compressed_size: header.compressed_size,
        uncompressed_size: header.uncompressed_size,
        metadata: Z3dsMetadata::from_bytes(&metadata)
            .into_iter()
            .map(|item| CtrZ3dsMetadataItem {
                name: item.name,
                value: String::from_utf8_lossy(&item.data).into_owned(),
            })
            .collect(),
    };

    let payload_offset = header.header_size as u64 + header.metadata_size as u64;
    let mut z = Z3dsReader::open(reader, payload_offset, header.compressed_size)
        .context("ctr info: Z3DS seek table")?;
    if z.len() != header.uncompressed_size {
        bail!("ctr info: Z3DS seek table disagrees with header size");
    }
    refuse_nested_z3ds(&mut z).context("ctr info")?;
    let mut result = read_info_from(&mut z, seeds)?;
    result.compressed = true;
    result.z3ds = Some(z3ds);
    Ok(result)
}

/// Largest Z3DS metadata block `info` reads.
const Z3DS_METADATA_READ_CAP: u64 = 0x10000;

/// Refuses a Z3DS payload that is Z3DS again. No image nests, and every
/// level read would stack one more decoder over an untrusted file.
fn refuse_nested_z3ds<R: Read + Seek>(payload: &mut R) -> Result<()> {
    let mut magic = Vec::with_capacity(Z3DS_MAGIC.len());
    payload
        .by_ref()
        .take(Z3DS_MAGIC.len() as u64)
        .read_to_end(&mut magic)?;
    payload.seek(SeekFrom::Start(0))?;
    if magic == Z3DS_MAGIC {
        bail!("Z3DS payload is itself Z3DS");
    }
    Ok(())
}

fn read_cia_info<R: Read + Seek>(reader: &mut R, seeds: &SeedSource) -> Result<CtrInfo> {
    let mut header_buf = vec![0u8; CIA_HEADER_SIZE as usize];
    reader.read_exact(&mut header_buf)?;
    let cia_header =
        CiaHeader::read_le(&mut Cursor::new(&header_buf)).context("ctr info: parse CIA header")?;

    let CiaLayout {
        ticket_start,
        tmd_start,
        content_start,
        meta_start,
        ..
    } = cia_header.layout();

    let first_chunk = read_first_content_chunk(reader, tmd_start)?;
    let cia_contents = read_cia_contents(reader, tmd_start)?;
    reader.seek(SeekFrom::Start(tmd_start + TMD_TITLE_VERSION_OFFSET))?;
    let title_version = reader.read_u16::<BE>()?;
    let ticket_title_id = read_ticket_title_id(reader, ticket_start)?;

    let smdh = if cia_header.meta_size > 0 {
        if cia_header.meta_size < MetaData::SERIALIZED_LEN as u32 {
            bail!("ctr info: CIA metadata is shorter than its required fields");
        }
        let file_len = reader.seek(SeekFrom::End(0))?;
        if extent_end(meta_start, u64::from(cia_header.meta_size), file_len).is_none() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "CIA metadata overruns file",
            )
            .into());
        }
        reader.seek(SeekFrom::Start(meta_start))?;
        let mut meta_buf = [0u8; MetaData::SERIALIZED_LEN];
        reader.read_exact(&mut meta_buf)?;
        let meta = MetaData::read_le(&mut Cursor::new(&meta_buf))
            .context("ctr info: parse CIA metadata")?;
        Smdh::parse(&meta.icon_data).ok()
    } else {
        None
    };

    let title_key = if first_chunk.content_type.is_encrypted() {
        ticket_title_key(reader, ticket_start)?.map(Some)
    } else {
        Ok(None)
    };
    let content = title_key
        .map(|title_key| {
            ContentReader::new(
                &mut *reader,
                content_start,
                first_chunk.content_size,
                title_key,
                first_chunk.content_index,
            )
        })
        .map_err(Some);
    let mut info = read_title_content(content, ticket_title_id, smdh, seeds)?;
    info.format = CtrFormat::Cia;
    info.title_version = Some(title_version);
    info.cia_contents = cia_contents;
    Ok(info)
}

/// Reads the CDN title folder `dir` as [`read_cia_info`] reads the CIA
/// `ctr cdn-to-cia` writes from it, taking the title key from the folder's
/// ticket, or without one the key a forged ticket carries. A folder missing
/// its boot content shows its TMD fields only. `physical_bytes` is the size
/// of the TMD, ticket and content files.
fn read_cdn_info(dir: &Path, seeds: &SeedSource) -> Result<CtrInfo> {
    let title = probe_cdn_title(dir)?.ok_or_else(|| anyhow!("folder holds no 3DS TMD"))?;
    let mut tmd = BufReader::new(File::open(&title.tmd_path)?);
    let first_chunk = read_first_content_chunk(&mut tmd, 0)?;
    let cia_contents = read_cia_contents(&mut tmd, 0)?;

    let path = dir.join(format!("{:08x}", first_chunk.content_id));
    let content = match File::open(&path) {
        Ok(file) => {
            let mut file = BufReader::new(file);
            let title_key = match (&title.ticket_path, first_chunk.content_type.is_encrypted()) {
                (_, false) => Ok(None),
                (Some(ticket), true) => {
                    ticket_title_key(&mut BufReader::new(File::open(ticket)?), 0)?.map(Some)
                }
                (None, true) => {
                    forged_title_key(&mut file, title.title_id, first_chunk.content_index)?
                        .map(Some)
                }
            };
            title_key
                .map(|title_key| {
                    ContentReader::new(
                        file,
                        0,
                        first_chunk.content_size,
                        title_key,
                        first_chunk.content_index,
                    )
                })
                .map_err(Some)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Err(None),
        Err(err) => return Err(err).with_context(|| format!("open {}", path.display())),
    };
    let mut info = read_title_content(content, title.title_id, None, seeds)?;
    info.format = CtrFormat::Cdn;
    info.title_version = Some(title.version);
    info.cia_contents = cia_contents;
    info.physical_bytes = std::iter::once(&title.tmd_path)
        .chain(&title.ticket_path)
        .chain(&title.content_paths)
        .map(|path| Ok(std::fs::metadata(path)?.len()))
        .sum::<Result<u64>>()?;
    Ok(info)
}

/// The title key a ticket forged by `ctr cdn-to-cia --ensure-ticket-exists`
/// carries for `title_id`, kept only when it decrypts the first block of
/// `content` to an NCCH header, or for a DSiWare title to an SRL header
/// whose CRC matches. The inner `Err` names what is missing: `title key`
/// when the forged key does not fit, or the key file entries of the title
/// key secret and password when no key file or embedded key supplies them.
fn forged_title_key<R: Read>(
    content: &mut R,
    title_id: u64,
    content_index: u16,
) -> Result<Result<[u8; 16], String>> {
    let key = match default_title_key_password()
        .map_err(TitleKeyError::from)
        .and_then(|password| generate_key(&format!("{title_id:016X}"), &password))
    {
        Ok(key) => key,
        Err(TitleKeyError::NoEmbeddedKeys(_)) => {
            return Ok(Err(format!(
                "{}, {}",
                ConsoleKey::CtrTitleKeySecret.name(),
                ConsoleKey::CtrTitleKeyPassword.name()
            )));
        }
        Err(err) => return Err(err.into()),
    };
    let key: [u8; 16] = hex::decode(key)?
        .try_into()
        .map_err(|_| anyhow!("derived title key is not 16 bytes"))?;
    let mut block = [0u8; 0x200];
    let fits = match content.read_exact(&mut block) {
        Ok(()) => {
            cbc_decrypt(&key, &gen_iv(content_index), &mut block)?;
            if is_twl_title_id(title_id) {
                crc16(&block[..0x15E]) == u16_le(&block, 0x15E)
            } else {
                &block[NCCH_MAGIC_OFFSET..NCCH_MAGIC_OFFSET + 4] == NCCH_MAGIC.as_bytes()
            }
        }
        // A content shorter than a header cannot hold one.
        Err(err) if err.kind() == ErrorKind::UnexpectedEof => false,
        Err(err) => return Err(err.into()),
    };
    Ok(if fits {
        Ok(key)
    } else {
        Err("title key".to_string())
    })
}

/// Decrypts the title key in the ticket at `ticket_start`. The inner `Err`
/// names the common key the ticket needs, as its key file entry (`common0`
/// to `common5`), when no key file or embedded key supplies it.
fn ticket_title_key<R: Read + Seek>(
    reader: &mut R,
    ticket_start: u64,
) -> Result<Result<[u8; 16], String>> {
    reader.seek(SeekFrom::Start(
        ticket_start + TICKET_SIG_BODY_OFFSET + TICKET_COMMON_KEY_IDX_OFFSET,
    ))?;
    let index = reader.read_u8()?;
    match derive_title_key_from_ticket(reader, ticket_start) {
        Ok(key) => Ok(Ok(key)),
        Err(err)
            if matches!(
                err.downcast_ref(),
                Some(
                    NintendoCTRError::NoEmbeddedKeys(_) | NintendoCTRError::TicketCommonKeyIndex(_)
                )
            ) =>
        {
            Ok(Err(format!("common{index}")))
        }
        Err(err) => Err(err),
    }
}

/// Builds the [`CtrInfo`] of the CIA or CDN title `title_id` from its boot
/// `content`: the SRL header of a DSiWare title, else the NCCH header and,
/// when `smdh` is `None`, the SMDH in the NCCH's ExeFS. When `content` is
/// unreadable, only `title_id`, `smdh` and [`CtrInfo::missing_key`] are
/// filled, the key being the one that would decrypt it, or `None` for an
/// absent content file.
fn read_title_content<R: Read + Seek>(
    content: Result<ContentReader<R>, Option<String>>,
    title_id: u64,
    smdh: Option<Smdh>,
    seeds: &SeedSource,
) -> Result<CtrInfo> {
    let mut content = match content {
        Ok(content) => content,
        Err(missing_key) => {
            let title_id = hex::encode_upper(title_id.to_be_bytes());
            let (icon, small_icon) = smdh.as_ref().map_or((None, None), decode_smdh_icons);
            return Ok(CtrInfo {
                content_kind: content_kind_from_title_id(&title_id),
                title_id,
                smdh: smdh.map(smdh_to_info),
                icon,
                small_icon,
                missing_key,
                content_unread: true,
                ..Default::default()
            });
        }
    };
    let mut block = [0u8; 0x200];
    content.read_exact(&mut block)?;

    let mut missing_key = None;
    let (summary, smdh, srl_banner, (seed_crypto, seed_found, seed_keyy)) =
        if is_twl_title_id(title_id) {
            (
                info_from_srl_header(&block, title_id),
                smdh,
                read_header_banner(&mut content, &block),
                (false, None, None),
            )
        } else {
            let ncch_hdr = NcchHeader::read(&mut Cursor::new(&block))
                .context("ctr info: parse NCCH header")?;
            let smdh = match smdh {
                Some(smdh) => Some(smdh),
                None => {
                    let (smdh, icon_key) = read_ncch_smdh(&mut content, &ncch_hdr, 0);
                    missing_key = icon_key;
                    smdh
                }
            };
            (
                info_from_ncch_header(&ncch_hdr),
                smdh,
                None,
                seed_fields(&ncch_hdr, seeds),
            )
        };

    let (icon, small_icon) = match &smdh {
        Some(s) => decode_smdh_icons(s),
        None => (None, None),
    };
    Ok(CtrInfo {
        content_kind: content_kind_from_title_id(&summary.title_id),
        title_id: summary.title_id,
        program_id: summary.program_id,
        product_code: summary.product_code,
        maker_name: crate::util::maker_codes::lookup_maker(&summary.maker_code)
            .map(|s| s.to_string()),
        maker_code: summary.maker_code,
        ncch_encrypted: summary.encrypted,
        seed_crypto,
        seed_found,
        seed_keyy,
        smdh: smdh.map(smdh_to_info),
        icon,
        small_icon,
        missing_key,
        srl_banner,
        ..Default::default()
    })
}

fn read_ncsd_info<R: Read + Seek>(reader: &mut R, seeds: &SeedSource) -> Result<CtrInfo> {
    let mut title_id = [0u8; 8];
    reader.seek(SeekFrom::Start(NCSD_TITLE_ID_OFFSET))?;
    reader.read_exact(&mut title_id)?;

    reader.seek(SeekFrom::Start(NCSD_PARTITION_TABLE_OFFSET as u64))?;
    let mut table = [0u8; NCSD_PARTITION_COUNT * NCSD_PARTITION_ENTRY_SIZE];
    reader.read_exact(&mut table)?;

    let first_offset_mu = u32::from_le_bytes(table[0..4].try_into()?);
    if first_offset_mu == 0 {
        return Err(anyhow!("ctr info: NCSD has no boot partition"));
    }
    let first_offset = first_offset_mu as u64 * CTR_MEDIA_UNIT_SIZE as u64;

    let ncsd_partitions = parse_ncsd_partition_table(&table);

    reader.seek(SeekFrom::Start(first_offset))?;
    let ncch_hdr = read_ncch_header_at(reader)?;
    let info_from_ncch = info_from_ncch_header(&ncch_hdr);
    let (seed_crypto, seed_found, seed_keyy) = seed_fields(&ncch_hdr, seeds);

    let cartridge_size = read_ncsd_image_size(reader).ok();

    let (smdh, missing_key) = read_ncch_smdh(reader, &ncch_hdr, first_offset);

    let (icon, small_icon) = match &smdh {
        Some(s) => decode_smdh_icons(s),
        None => (None, None),
    };
    let smdh_info = smdh.map(smdh_to_info);
    let content_kind = content_kind_from_title_id(&info_from_ncch.title_id);

    Ok(CtrInfo {
        format: CtrFormat::Ncsd,
        compressed: false,
        z3ds: None,
        missing_key,
        content_unread: false,
        srl_banner: None,
        physical_bytes: 0,
        bundle_kind: None,
        bundled_titles: Vec::new(),
        bundled_titles_truncated: false,
        title_id: info_from_ncch.title_id,
        program_id: info_from_ncch.program_id,
        product_code: info_from_ncch.product_code,
        maker_name: crate::util::maker_codes::lookup_maker(&info_from_ncch.maker_code)
            .map(|s| s.to_string()),
        maker_code: info_from_ncch.maker_code,
        cartridge_size,
        ncch_encrypted: info_from_ncch.encrypted,
        seed_crypto,
        seed_found,
        seed_keyy,
        content_kind,
        title_version: None,
        smdh: smdh_info,
        icon,
        small_icon,
        ncsd_partitions,
        cia_contents: Vec::new(),
    })
}

fn read_ncch_info<R: Read + Seek>(reader: &mut R, seeds: &SeedSource) -> Result<CtrInfo> {
    let ncch_hdr = read_ncch_header_at(reader)?;
    let info_from_ncch = info_from_ncch_header(&ncch_hdr);
    let (seed_crypto, seed_found, seed_keyy) = seed_fields(&ncch_hdr, seeds);

    let (smdh, missing_key) = read_ncch_smdh(reader, &ncch_hdr, 0);

    let (icon, small_icon) = match &smdh {
        Some(s) => decode_smdh_icons(s),
        None => (None, None),
    };
    let smdh_info = smdh.map(smdh_to_info);
    let content_kind = content_kind_from_title_id(&info_from_ncch.title_id);

    Ok(CtrInfo {
        format: CtrFormat::Ncch,
        compressed: false,
        z3ds: None,
        missing_key,
        content_unread: false,
        srl_banner: None,
        physical_bytes: 0,
        bundle_kind: None,
        bundled_titles: Vec::new(),
        bundled_titles_truncated: false,
        title_id: info_from_ncch.title_id,
        program_id: info_from_ncch.program_id,
        product_code: info_from_ncch.product_code,
        maker_name: crate::util::maker_codes::lookup_maker(&info_from_ncch.maker_code)
            .map(|s| s.to_string()),
        maker_code: info_from_ncch.maker_code,
        cartridge_size: None,
        ncch_encrypted: info_from_ncch.encrypted,
        seed_crypto,
        seed_found,
        seed_keyy,
        content_kind,
        title_version: None,
        smdh: smdh_info,
        icon,
        small_icon,
        ncsd_partitions: Vec::new(),
        cia_contents: Vec::new(),
    })
}

/// Reads a 3DSX homebrew executable's optional embedded SMDH.
///
/// 3DSX files have no title id, so [`CtrInfo::content_kind`] is always
/// `None` and title/program/product/maker fields stay empty.
fn read_3dsx_info<R: Read + Seek>(reader: &mut R) -> Result<CtrInfo> {
    let mut magic = [0u8; 4];
    reader.read_exact(&mut magic)?;
    if magic != *b"3DSX" {
        return Err(anyhow!("ctr info: not a 3DSX file"));
    }
    let header_size = reader.read_u16::<LE>()?;

    let smdh = if header_size >= 0x2C {
        reader.seek(SeekFrom::Start(0x20))?;
        let smdh_offset = reader.read_u32::<LE>()?;
        let smdh_size = reader.read_u32::<LE>()?;
        if smdh_size as usize == SMDH_TOTAL_SIZE {
            let mut buf = vec![0u8; SMDH_TOTAL_SIZE];
            reader
                .seek(SeekFrom::Start(smdh_offset as u64))
                .ok()
                .and_then(|_| reader.read_exact(&mut buf).ok())
                .and_then(|()| Smdh::parse(&buf).ok())
        } else {
            None
        }
    } else {
        None
    };

    let (icon, small_icon) = match &smdh {
        Some(s) => decode_smdh_icons(s),
        None => (None, None),
    };
    let smdh_info = smdh.map(smdh_to_info);

    Ok(CtrInfo {
        format: CtrFormat::Threedsx,
        compressed: false,
        z3ds: None,
        missing_key: None,
        content_unread: false,
        srl_banner: None,
        physical_bytes: 0,
        bundle_kind: None,
        bundled_titles: Vec::new(),
        bundled_titles_truncated: false,
        title_id: String::new(),
        program_id: String::new(),
        product_code: String::new(),
        maker_code: String::new(),
        maker_name: None,
        cartridge_size: None,
        ncch_encrypted: false,
        seed_crypto: false,
        seed_found: None,
        seed_keyy: None,
        content_kind: None,
        title_version: None,
        smdh: smdh_info,
        icon,
        small_icon,
        ncsd_partitions: Vec::new(),
        cia_contents: Vec::new(),
    })
}

/// Derives the shared Game/Update/DLC classification from the first 8 hex
/// chars of a CTR title id (title type + category), matching the ids the
/// title-id-based content routes already use.
pub(crate) fn content_kind_from_title_id(title_id: &str) -> Option<ContentKind> {
    let prefix = title_id.get(0..8)?;
    match prefix.to_ascii_lowercase().as_str() {
        "00040000" => Some(ContentKind::Game),
        "0004000e" => Some(ContentKind::Update),
        "0004008c" => Some(ContentKind::Dlc),
        "00040010" | "00040030" => Some(ContentKind::System),
        _ => None,
    }
}

struct NcchSummary {
    title_id: String,
    program_id: String,
    product_code: String,
    maker_code: String,
    encrypted: bool,
}

/// Detect NCCH seed-crypto and, when present, resolve the seed from the
/// local databases of `seeds` (offline). Returns
/// `(seed_crypto, seed_found, derived_keyy)`.
fn seed_fields(hdr: &NcchHeader, seeds: &SeedSource) -> (bool, Option<bool>, Option<String>) {
    if (hdr.flags[7] & NCCH_FLAGS7_SEED_CRYPTO) == 0 {
        return (false, None, None);
    }
    let res = crate::nintendo::ctr::seed::resolve_seed_offline(hdr, seeds);
    let keyy = res.derived_key_y.map(|k| format!("{k:032X}"));
    (true, Some(res.found), keyy)
}

fn info_from_ncch_header(hdr: &NcchHeader) -> NcchSummary {
    let mut tid_be = hdr.titleid;
    tid_be.reverse();
    let mut pid_be = hdr.programid;
    pid_be.reverse();
    let product_code = cstr_ascii(&hdr.productcode);
    let maker_code = format!(
        "{}{}",
        ascii_or_dot((hdr.makercode & 0xFF) as u8),
        ascii_or_dot(((hdr.makercode >> 8) & 0xFF) as u8)
    );
    NcchSummary {
        title_id: hex::encode_upper(tid_be),
        program_id: hex::encode_upper(pid_be),
        product_code,
        maker_code,
        encrypted: hdr.is_encrypted(),
    }
}

/// Build title info from a DSiWare (TWL) content's SRL cart header. `title_id`
/// is the authoritative id from the TMD/ticket; the NCCH crypto/seed fields
/// don't apply since the content isn't an NCCH.
fn info_from_srl_header(block: &[u8; 0x200], title_id: u64) -> NcchSummary {
    let title_id_hex = hex::encode_upper(title_id.to_be_bytes());
    NcchSummary {
        title_id: title_id_hex.clone(),
        program_id: title_id_hex,
        product_code: cstr_ascii(&block[0x0C..0x10]),
        maker_code: cstr_ascii(&block[0x10..0x12]),
        encrypted: false,
    }
}

/// Reads the big-endian 8-byte title id from a ticket's signed body.
fn read_ticket_title_id<R: Read + Seek>(reader: &mut R, ticket_offset: u64) -> Result<u64> {
    reader.seek(SeekFrom::Start(
        ticket_offset + TICKET_SIG_BODY_OFFSET + TICKET_TITLE_ID_OFFSET,
    ))?;
    let mut buf = [0u8; 8];
    reader.read_exact(&mut buf)?;
    Ok(u64::from_be_bytes(buf))
}

fn ascii_or_dot(b: u8) -> char {
    if b.is_ascii_graphic() { b as char } else { '.' }
}

fn read_ncch_header_at<R: Read + Seek>(reader: &mut R) -> Result<NcchHeader> {
    let mut buf = [0u8; 0x200];
    reader.read_exact(&mut buf)?;
    let hdr = NcchHeader::read(&mut Cursor::new(&buf)).context("ctr info: parse NCCH header")?;
    Ok(hdr)
}

fn read_first_content_chunk<R: Read + Seek>(
    reader: &mut R,
    tmd_start: u64,
) -> Result<ContentChunkRecord> {
    reader.seek(SeekFrom::Start(tmd_start + TMD_CONTENT_RECORDS_OFFSET))?;
    let mut buf = vec![0u8; TMD_CONTENT_RECORD_SIZE as usize];
    reader.read_exact(&mut buf)?;
    ContentChunkRecord::read_be(&mut Cursor::new(&buf))
        .context("ctr info: parse first TMD content record")
}

/// Reads every TMD content chunk record (capped at 64) for a CIA's `cia_contents`.
///
/// A bogus `content_count` is bounded by what's actually left in the file so
/// it can't read past a truncated TMD; a short or failed record read just
/// stops the scan instead of failing the whole info read.
fn read_cia_contents<R: Read + Seek>(
    reader: &mut R,
    tmd_start: u64,
) -> Result<Vec<CtrContentEntry>> {
    reader.seek(SeekFrom::Start(tmd_start + TMD_CONTENT_COUNT_OFFSET))?;
    let content_count = reader.read_u16::<BE>()? as usize;
    let count = content_count.min(64);

    let records_start = tmd_start + TMD_CONTENT_RECORDS_OFFSET;
    let file_len = reader.seek(SeekFrom::End(0))?;
    let available = file_len.saturating_sub(records_start) / TMD_CONTENT_RECORD_SIZE;
    let count = count.min(available as usize);

    reader.seek(SeekFrom::Start(records_start))?;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let mut buf = vec![0u8; TMD_CONTENT_RECORD_SIZE as usize];
        if reader.read_exact(&mut buf).is_err() {
            break;
        }
        let Ok(rec) = ContentChunkRecord::read_be(&mut Cursor::new(&buf)) else {
            break;
        };
        out.push(CtrContentEntry {
            index: rec.content_index,
            content_id: format!("{:08x}", rec.content_id),
            size: rec.content_size,
            encrypted: rec.content_type.is_encrypted(),
        });
    }
    Ok(out)
}

/// Parses an NCSD partition table into non-empty [`CtrPartitionEntry`] rows.
fn parse_ncsd_partition_table(table: &[u8]) -> Vec<CtrPartitionEntry> {
    (0..NCSD_PARTITION_COUNT)
        .filter_map(|i| {
            let base = i * NCSD_PARTITION_ENTRY_SIZE;
            let offset_mu =
                u32::from_le_bytes(table[base..base + 4].try_into().expect("4-byte slice"));
            let size_mu =
                u32::from_le_bytes(table[base + 4..base + 8].try_into().expect("4-byte slice"));
            if size_mu == 0 {
                return None;
            }
            Some(CtrPartitionEntry {
                index: i as u8,
                name: ncsd_partition_name(i as u8),
                offset: offset_mu as u64 * CTR_MEDIA_UNIT_SIZE as u64,
                size: size_mu as u64 * CTR_MEDIA_UNIT_SIZE as u64,
            })
        })
        .collect()
}

fn ncsd_partition_name(index: u8) -> String {
    match index {
        0 => "Application (CXI)".to_string(),
        1 => "Manual".to_string(),
        2 => "Download Play".to_string(),
        6 => "N3DS Update".to_string(),
        7 => "Update".to_string(),
        n => format!("Partition {n}"),
    }
}

fn read_ncsd_image_size<R: Read + Seek>(reader: &mut R) -> Result<u64> {
    // NCSD image_size field is at offset 0x104 (just after the magic
    // at 0x100); units of media (0x200 bytes).
    reader.seek(SeekFrom::Start(NCCH_MAGIC_OFFSET as u64 + 4))?;
    let media_units = reader.read_u32::<LE>()? as u64;
    Ok(media_units * CTR_MEDIA_UNIT_SIZE as u64)
}

/// The SMDH in the ExeFS `icon` of the NCCH whose header `hdr` sits at
/// `ncch_start` in `reader`, and the key file entry of the NCCH key the
/// icon needs when no key file or embedded key supplies it. The SMDH is
/// `None` when the NCCH has no ExeFS or the read fails, since an
/// unreadable icon must not fail the info read.
fn read_ncch_smdh<R: Read + Seek>(
    reader: &mut R,
    hdr: &NcchHeader,
    ncch_start: u64,
) -> (Option<Smdh>, Option<String>) {
    if hdr.exefssize == 0 {
        return (None, None);
    }
    let exefs_abs = ncch_start + u64::from(hdr.exefsoffset) * u64::from(CTR_MEDIA_UNIT_SIZE);
    match read_icon_section(reader, hdr, exefs_abs).and_then(|icon| Smdh::parse(&icon)) {
        Ok(smdh) => (Some(smdh), None),
        // Only a fixed-key system title uses a fixed key that is not zero.
        Err(e) if e.is::<NoEmbeddedKeys>() => {
            let key = if hdr.flags[7] & NCCH_FLAGS7_FIXED_KEY != 0 {
                ConsoleKey::CtrFixedSystemKey
            } else {
                ConsoleKey::CtrKeyX2C
            };
            (None, Some(key.name().to_string()))
        }
        Err(e) => {
            log::debug!("ctr info: ExeFS read skipped ({e})");
            (None, None)
        }
    }
}

fn smdh_to_info(s: Smdh) -> CtrSmdhInfo {
    let titles = s
        .titles
        .iter()
        .map(|t| CtrSmdhTitle {
            language: format!("{:?}", t.language),
            short_description: t.short_description.clone(),
            long_description: t.long_description.clone(),
            publisher: t.publisher.clone(),
        })
        .collect();

    let region_names = region_lock_names(s.region_lock);
    let age_ratings: Vec<CtrSmdhAgeRating> = s
        .enabled_age_ratings()
        .into_iter()
        .map(|r: AgeRating| CtrSmdhAgeRating {
            region: format!("{:?}", r.region),
            age: r.age,
            pending: r.pending,
            banned: r.banned,
        })
        .collect();

    CtrSmdhInfo {
        titles,
        region_lock: s.region_lock,
        region_names,
        flags: s.flags,
        eula_version_major: s.eula_version_major,
        eula_version_minor: s.eula_version_minor,
        age_ratings,
    }
}

fn region_lock_names(mask: u32) -> Vec<String> {
    if mask == 0x7FFFFFFF {
        return vec!["RegionFree".to_string()];
    }
    let mut out = Vec::new();
    if mask & 0x01 != 0 {
        out.push("Japan".to_string());
    }
    if mask & 0x02 != 0 {
        out.push("NorthAmerica".to_string());
    }
    if mask & 0x04 != 0 {
        out.push("Europe".to_string());
    }
    if mask & 0x08 != 0 {
        out.push("Australia".to_string());
    }
    if mask & 0x10 != 0 {
        out.push("China".to_string());
    }
    if mask & 0x20 != 0 {
        out.push("Korea".to_string());
    }
    if mask & 0x40 != 0 {
        out.push("Taiwan".to_string());
    }
    out
}

fn decode_smdh_icons(s: &Smdh) -> (Option<Image>, Option<Image>) {
    let large = decode_rgb565_morton_tiled(&s.large_icon, SMDH_LARGE_ICON_DIM, SMDH_LARGE_ICON_DIM)
        .ok()
        .and_then(|rgba| encode_png(&rgba, SMDH_LARGE_ICON_DIM, SMDH_LARGE_ICON_DIM).ok())
        .map(|png| Image::new(png, SMDH_LARGE_ICON_DIM, SMDH_LARGE_ICON_DIM));

    let small_dim = 24;
    let small = decode_rgb565_morton_tiled(&s.small_icon, small_dim, small_dim)
        .ok()
        .and_then(|rgba| encode_png(&rgba, small_dim, small_dim).ok())
        .map(|png| Image::new(png, small_dim, small_dim));

    (large, small)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nintendo::ctr::constants::{
        NCCH_FLAGS_OFFSET, NCCH_FLAGS7_NOCRYPTO, NCCH_MAGIC_OFFSET,
    };
    use crate::nintendo::ctr::z3ds::compress_rom;
    use crate::nintendo::ctr::z3ds::models::underlying_magic;
    use crate::util::CancelToken;
    use crate::util::NoProgress;

    fn make_fake_decrypted_cxi(size: usize) -> Vec<u8> {
        let size = size.max(0x200);
        let mut data = vec![0u8; size];
        data[NCCH_MAGIC_OFFSET..NCCH_MAGIC_OFFSET + 4].copy_from_slice(&underlying_magic::NCCH);
        data[NCCH_FLAGS_OFFSET + 7] = NCCH_FLAGS7_NOCRYPTO;
        for (i, b) in data.iter_mut().enumerate().skip(0x200) {
            *b = (i % 251) as u8;
        }
        data
    }

    #[tokio::test]
    async fn read_info_on_compressed_cxi_returns_ncch_compressed() {
        let dir = tempfile::tempdir().unwrap();
        let cxi_path = dir.path().join("game.cxi");
        let zcxi_path = dir.path().join("game.zcxi");

        std::fs::write(&cxi_path, make_fake_decrypted_cxi(64 * 1024)).unwrap();
        compress_rom(
            &cxi_path,
            &zcxi_path,
            None,
            false,
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();

        let info = read_info(&zcxi_path, &SeedSource::default()).unwrap();
        assert_eq!(info.format, CtrFormat::Ncch);
        assert!(info.compressed);
    }

    #[test]
    fn read_info_on_dsiware_cia_uses_tmd_title_id_and_srl_header() {
        use crate::nintendo::ctr::test_fixtures::synth_cia_with_content;
        use sha2::{Digest, Sha256};

        let title_id = 0x0004800400000000u64;

        // SRL cart header: gamecode at 0x0C, makercode at 0x10.
        let mut content = vec![0u8; 0x200];
        content[0x0C..0x10].copy_from_slice(b"ABCD");
        content[0x10..0x12].copy_from_slice(b"01");

        let content_hash = {
            let mut h = Sha256::new();
            h.update(&content);
            let d = h.finalize();
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&d);
            arr
        };

        let (_tmp, cia_path) = synth_cia_with_content(
            title_id,
            vec![(0, 0, content.clone(), content_hash)],
            content,
            false,
        );

        let info = read_info(&cia_path, &SeedSource::default()).unwrap();
        assert_eq!(info.format, CtrFormat::Cia);
        assert_eq!(info.title_id, "0004800400000000");
        assert_eq!(info.product_code, "ABCD");
        assert_eq!(info.maker_code, "01");
        assert!(!info.ncch_encrypted);
        assert!(!info.seed_crypto);
        assert_eq!(info.cia_contents.len(), 1);
        assert_eq!(info.cia_contents[0].index, 0);
        assert_eq!(info.cia_contents[0].content_id, "00000000");
        assert_eq!(info.cia_contents[0].size, 0x200);
        assert!(!info.cia_contents[0].encrypted);
    }

    #[test]
    fn dsiware_cia_reads_the_banner_of_its_srl() {
        use crate::nintendo::ctr::test_fixtures::synth_cia_with_content;
        use crate::nintendo::ntr::test_fixtures::build_info_banner;
        use sha2::Digest;

        let mut content = vec![0u8; 0x200];
        content[0x0C..0x10].copy_from_slice(b"KARE");
        content[0x68..0x6C].copy_from_slice(&0x200u32.to_le_bytes());
        content.extend(build_info_banner(3, "DSi Game\nPublisher"));
        content.resize(content.len().next_multiple_of(0x200), 0);
        let hash = sha2::Sha256::digest(&content).into();
        let (_tmp, cia_path) = synth_cia_with_content(
            0x0004_8004_4B41_5245,
            vec![(0, 0, content.clone(), hash)],
            content,
            false,
        );

        let info = read_info(&cia_path, &SeedSource::default()).unwrap();
        assert_eq!(info.product_code, "KARE");
        let banner = info.srl_banner.expect("SRL banner");
        assert_eq!(banner.titles.primary(), Some("DSi Game\nPublisher"));
        assert!(banner.banner_crc16_valid);
        assert_eq!((banner.icon.width, banner.icon.height), (32, 32));
    }

    /// Everything but the format label and the on-disk size, which differ
    /// between a CDN folder and its CIA.
    #[cfg(feature = "embedded-keys")]
    fn comparable(info: &CtrInfo) -> serde_json::Value {
        let mut value = serde_json::to_value(info).unwrap();
        value["format"] = serde_json::Value::Null;
        value["physical_bytes"] = serde_json::Value::Null;
        value
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_folder_reads_like_the_cia_cdn_to_cia_writes_from_it() {
        use crate::nintendo::ctr::test_fixtures::write_encrypted_cdn_title_from;
        use crate::nintendo::ctr::{CdnToCiaOptions, convert_cdn_to_cia};

        let dir = tempfile::tempdir().unwrap();
        let cdn = dir.path().join("title");
        let cia = dir.path().join("title.cia");
        let title_id = 0x0004_000E_0003_0000;
        let ncch = make_ncch_with_icon(title_id, &smdh_with_icon("Update", "Publisher"));
        write_encrypted_cdn_title_from(&cdn, title_id, 0x0412, true, ncch);
        convert_cdn_to_cia(
            CdnToCiaOptions {
                cdn_dir: cdn.clone(),
                output: Some(cia.clone()),
                cleanup: false,
                recursive: false,
                ensure_ticket_exists: false,
                decrypt: false,
                compress: false,
                output_dir: None,
                on_conflict: crate::util::ConflictPolicy::Error,
                seeds: SeedSource::default(),
                tmd_path: None,
                ticket_path: None,
                forge_ticket_in_scratch: false,
            },
            &NoProgress,
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();

        let from_cdn = read_info(&cdn, &SeedSource::default()).unwrap();
        let from_cia = read_info(&cia, &SeedSource::default()).unwrap();
        assert_eq!(from_cdn.format, CtrFormat::Cdn);
        // The NCCH header parsed, so the content decrypted.
        assert!(from_cdn.missing_key.is_none());
        assert_eq!(from_cdn.title_id, "0004000E00030000");
        assert_eq!(from_cdn.title_version, Some(0x0412));
        let title = Some(("Update".to_string(), "Publisher".to_string()));
        assert_eq!(english_title(&from_cdn), title);
        assert_eq!(english_title(&from_cia), title);
        assert_eq!(comparable(&from_cdn), comparable(&from_cia));
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn cdn_folder_without_a_ticket_reads_with_the_forged_title_key_that_fits() {
        use crate::nintendo::ctr::test_fixtures::write_encrypted_cdn_title_from;
        use crate::nintendo::ntr::info::crc16;

        let dir = tempfile::tempdir().unwrap();
        let game_id = 0x0004_0000_0003_0000;
        let game = dir.path().join("game");
        let ncch = make_ncch_with_icon(game_id, &smdh_with_icon("Game", "Publisher"));
        write_encrypted_cdn_title_from(&game, game_id, 0, false, ncch);
        let info = read_info(&game, &SeedSource::default()).unwrap();
        assert!(info.missing_key.is_none());
        assert_eq!(info.product_code, "CTR-P-TEST");
        assert_eq!(
            english_title(&info),
            Some(("Game".to_string(), "Publisher".to_string()))
        );

        let mut srl = vec![0u8; 0x200];
        srl[0x0C..0x10].copy_from_slice(b"KARE");
        let crc = crc16(&srl[..0x15E]);
        srl[0x15E..0x160].copy_from_slice(&crc.to_le_bytes());
        let dsiware = dir.path().join("dsiware");
        write_encrypted_cdn_title_from(&dsiware, 0x0004_8004_4B41_5245, 0, false, srl);
        let info = read_info(&dsiware, &SeedSource::default()).unwrap();
        assert!(info.missing_key.is_none());
        assert_eq!(info.product_code, "KARE");
    }

    #[test]
    fn cdn_folder_without_its_boot_content_shows_its_tmd_fields() {
        use crate::nintendo::ctr::test_fixtures::write_cdn_title;

        let dir = tempfile::tempdir().unwrap();
        write_cdn_title(dir.path(), 0x0004_000E_0003_0000);
        std::fs::remove_file(dir.path().join("00000000")).unwrap();

        let info = read_info(dir.path(), &SeedSource::default()).unwrap();
        assert_eq!(info.format, CtrFormat::Cdn);
        assert_eq!(info.title_id, "0004000E00030000");
        assert_eq!(info.content_kind, Some(ContentKind::Update));
        assert_eq!(info.title_version, Some(0x0100));
        assert_eq!(info.cia_contents.len(), 1);
        assert!(info.missing_key.is_none());
        assert!(info.content_unread);
        assert!(info.product_code.is_empty());
    }

    /// A content shorter than a header cannot fit the forged title key, so
    /// the folder still shows its TMD fields.
    #[cfg(feature = "embedded-keys")]
    #[test]
    fn cdn_folder_without_a_ticket_and_a_short_content_names_the_title_key() {
        let dir = tempfile::tempdir().unwrap();
        write_ticketless_cdn(dir.path(), &[0x5A; 0x100]);

        let info = read_info(dir.path(), &SeedSource::default()).unwrap();
        assert_eq!(info.missing_key.as_deref(), Some("title key"));
        assert_eq!(info.title_version, Some(0x0410));
    }

    #[cfg(not(feature = "embedded-keys"))]
    #[test]
    fn keyless_cdn_folder_without_a_ticket_names_the_title_key_secret_and_password() {
        let dir = tempfile::tempdir().unwrap();
        write_ticketless_cdn(dir.path(), &[0x5A; 0x200]);

        let info = read_info(dir.path(), &SeedSource::default()).unwrap();
        assert_eq!(
            info.missing_key.as_deref(),
            Some("3ds_title_key_secret, 3ds_title_key_password")
        );
        assert_eq!(info.title_version, Some(0x0410));
    }

    #[cfg(not(feature = "embedded-keys"))]
    #[test]
    fn keyless_cci_and_cxi_name_the_key_their_icon_needs() {
        let dir = tempfile::tempdir().unwrap();
        let title_id = 0x0004_0000_0003_0000;
        let mut ncch = make_ncch_with_icon(title_id, &smdh_with_icon("Game", "Publisher"));
        // Clear NoCrypto, so the ExeFS needs the slot 0x2C key.
        ncch[0x18F] = 0;
        let cxi = dir.path().join("game.cxi");
        std::fs::write(&cxi, &ncch).unwrap();
        let cci = dir.path().join("game.cci");
        std::fs::write(&cci, make_ncsd_around(&ncch, title_id)).unwrap();

        for path in [cxi, cci] {
            let info = read_info(&path, &SeedSource::default()).unwrap();
            assert!(info.ncch_encrypted, "{}", path.display());
            assert_eq!(
                info.missing_key.as_deref(),
                Some("slot0x2CKeyX"),
                "{}",
                path.display()
            );
        }
    }

    /// A keyless build without a key file cannot decrypt the ExeFS of an
    /// encrypted NCCH, so a CIA without a meta block names that key.
    #[cfg(not(feature = "embedded-keys"))]
    #[test]
    fn keyless_cia_without_meta_names_the_key_its_icon_needs() {
        use crate::nintendo::ctr::test_fixtures::synth_cia_with_content;
        use sha2::Digest;

        let title_id = 0x0004_0000_0003_0000;
        let mut ncch = make_ncch_with_icon(title_id, &smdh_with_icon("Game", "Publisher"));
        // Clear NoCrypto, so the ExeFS needs the slot 0x2C key.
        ncch[0x18F] = 0;
        let hash = sha2::Sha256::digest(&ncch).into();
        let (_tmp, cia) =
            synth_cia_with_content(title_id, vec![(0, 0, ncch.clone(), hash)], ncch, false);

        let info = read_info(&cia, &SeedSource::default()).unwrap();
        assert!(info.ncch_encrypted);
        assert!(info.smdh.is_none());
        assert_eq!(info.missing_key.as_deref(), Some("slot0x2CKeyX"));
    }

    /// Writes a ticketless CDN folder of game title 0004000000030000,
    /// version 0x0410, whose one encrypted content is `content`, and returns
    /// the TMD bytes.
    fn write_ticketless_cdn(dir: &Path, content: &[u8]) -> Vec<u8> {
        use crate::nintendo::ctr::test_fixtures::{append_be, make_cert, make_tmd};
        use sha2::Digest;

        let hash = sha2::Sha256::digest(content).into();
        std::fs::write(dir.join("00000000"), content).unwrap();
        let mut tmd = make_tmd(
            0x0004_0000_0003_0000,
            vec![(0, 0, content.to_vec(), hash)],
            true,
        );
        tmd.header.title_version = 0x0410;
        let mut tmd_bytes = Vec::new();
        append_be(&mut tmd_bytes, &tmd);
        append_be(&mut tmd_bytes, &make_cert(b"CP0000000b", 0xBB));
        std::fs::write(dir.join("tmd"), &tmd_bytes).unwrap();
        tmd_bytes
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn cdn_folder_without_a_ticket_shows_its_tmd_and_names_the_title_key() {
        let dir = tempfile::tempdir().unwrap();
        let content = vec![0x5A; 0x200];
        let tmd_bytes = write_ticketless_cdn(dir.path(), &content);

        let info = read_info(dir.path(), &SeedSource::default()).unwrap();
        assert_eq!(info.format, CtrFormat::Cdn);
        assert_eq!(info.missing_key.as_deref(), Some("title key"));
        assert!(info.content_unread);
        assert_eq!(info.title_id, "0004000000030000");
        assert_eq!(info.content_kind, Some(ContentKind::Game));
        assert_eq!(info.title_version, Some(0x0410));
        assert_eq!(info.cia_contents.len(), 1);
        assert!(info.cia_contents[0].encrypted);
        assert_eq!(
            info.physical_bytes,
            (tmd_bytes.len() + content.len()) as u64
        );
    }

    #[test]
    fn cia_info_rejects_metadata_extent_past_eof() {
        use crate::nintendo::ctr::test_fixtures::{make_meta, synth_cia_with_meta};

        let (_tmp, cia_path, _, _) = synth_cia_with_meta(make_meta(0));
        let mut cia = std::fs::read(&cia_path).unwrap();
        cia[0x14..0x18].copy_from_slice(&u32::MAX.to_le_bytes());
        std::fs::write(&cia_path, cia).unwrap();

        assert!(read_info(&cia_path, &SeedSource::default()).is_err());
    }

    #[test]
    fn cia_info_reads_real_sized_metadata_title_and_icon() {
        use crate::nintendo::ctr::test_fixtures::{make_meta, synth_cia_with_meta};

        let mut meta = make_meta(0);
        meta.icon_data = build_minimal_smdh("Homebrew", "Author");
        let (_tmp, cia_path, _, _) = synth_cia_with_meta(meta);

        let info = read_info(&cia_path, &SeedSource::default()).unwrap();
        let smdh = info.smdh.expect("CIA metadata SMDH");
        let title = smdh
            .titles
            .iter()
            .find(|title| title.language == "English")
            .expect("English title");
        assert_eq!(title.short_description, "Homebrew");
        assert_eq!(title.publisher, "Author");
        assert!(info.icon.is_some());
    }

    #[test]
    fn read_info_on_ncsd_lists_boot_partition() {
        use crate::nintendo::ctr::test_fixtures::{SYNTH_CIA_TITLE_ID, make_fake_ncsd};

        let dir = tempfile::tempdir().unwrap();
        let ncsd_path = dir.path().join("game.3ds");
        std::fs::write(&ncsd_path, make_fake_ncsd(SYNTH_CIA_TITLE_ID)).unwrap();

        let info = read_info(&ncsd_path, &SeedSource::default()).unwrap();
        assert_eq!(info.format, CtrFormat::Ncsd);
        assert!(!info.ncsd_partitions.is_empty());
        let boot = &info.ncsd_partitions[0];
        assert_eq!(boot.index, 0);
        assert_eq!(boot.name, "Application (CXI)");
        assert!(boot.size > 0);
    }

    /// Builds a minimal 0x36C0-byte SMDH with an English title and a
    /// zero-filled (but correctly sized) icon pair, matching the fixture
    /// style in `models::smdh::tests::build_minimal_smdh`.
    fn build_minimal_smdh(short: &str, publisher: &str) -> Vec<u8> {
        use crate::nintendo::ctr::models::smdh::{
            SMDH_MAGIC, SMDH_REGION_LOCK_OFFSET, SMDH_TITLE_ENTRY_SIZE, SMDH_TITLES_OFFSET,
            SMDH_TOTAL_SIZE,
        };

        let mut buf = vec![0u8; SMDH_TOTAL_SIZE];
        buf[0..4].copy_from_slice(&SMDH_MAGIC);
        let entry_off = SMDH_TITLES_OFFSET + SMDH_TITLE_ENTRY_SIZE; // English slot
        for (i, u) in short.encode_utf16().enumerate() {
            let off = entry_off + i * 2;
            buf[off..off + 2].copy_from_slice(&u.to_le_bytes());
        }
        for (i, u) in publisher.encode_utf16().enumerate() {
            let off = entry_off + 0x180 + i * 2;
            buf[off..off + 2].copy_from_slice(&u.to_le_bytes());
        }
        buf[SMDH_REGION_LOCK_OFFSET..SMDH_REGION_LOCK_OFFSET + 4]
            .copy_from_slice(&0x7FFF_FFFFu32.to_le_bytes());
        buf
    }

    /// [`build_minimal_smdh`] with a patterned large icon, so a wrong icon
    /// read shows in a compare.
    fn smdh_with_icon(short: &str, publisher: &str) -> Vec<u8> {
        use crate::nintendo::ctr::models::smdh::{SMDH_LARGE_ICON_BYTES, SMDH_LARGE_ICON_OFFSET};

        let mut smdh = build_minimal_smdh(short, publisher);
        for (i, b) in smdh[SMDH_LARGE_ICON_OFFSET..][..SMDH_LARGE_ICON_BYTES]
            .iter_mut()
            .enumerate()
        {
            *b = (i % 251) as u8;
        }
        smdh
    }

    /// A NoCrypto NCCH of `title_id` with a 0x400-byte ExHeader and an
    /// ExeFS whose `icon` holds `smdh`, laid out as a cartridge CXI.
    fn make_ncch_with_icon(title_id: u64, smdh: &[u8]) -> Vec<u8> {
        use crate::nintendo::ctr::constants::EXEFS_HEADER_SIZE;
        use crate::nintendo::ctr::test_fixtures::make_ncch_header_bytes;

        let exefs_offset = 0xA00;
        let exefs_len = (EXEFS_HEADER_SIZE + smdh.len()).next_multiple_of(0x200);
        let mut ncch = make_ncch_header_bytes(title_id);
        ncch.resize(exefs_offset + exefs_len, 0);
        ncch[0x150..0x15A].copy_from_slice(b"CTR-P-TEST");
        ncch[0x180..0x184].copy_from_slice(&0x400u32.to_le_bytes());
        ncch[0x1A0..0x1A4].copy_from_slice(&(exefs_offset as u32 / 0x200).to_le_bytes());
        ncch[0x1A4..0x1A8].copy_from_slice(&(exefs_len as u32 / 0x200).to_le_bytes());
        let exefs = &mut ncch[exefs_offset..];
        exefs[0..4].copy_from_slice(b"icon");
        exefs[12..16].copy_from_slice(&(smdh.len() as u32).to_le_bytes());
        exefs[EXEFS_HEADER_SIZE..EXEFS_HEADER_SIZE + smdh.len()].copy_from_slice(smdh);
        ncch
    }

    /// A CCI holding `ncch` as its only partition, at the usual 0x4000.
    fn make_ncsd_around(ncch: &[u8], title_id: u64) -> Vec<u8> {
        let mut data = vec![0u8; 0x4000];
        data[0x100..0x104].copy_from_slice(b"NCSD");
        let total_mu = ((data.len() + ncch.len()) / 0x200) as u32;
        data[0x104..0x108].copy_from_slice(&total_mu.to_le_bytes());
        data[0x108..0x110].copy_from_slice(&title_id.to_le_bytes());
        data[0x120..0x124].copy_from_slice(&(0x4000u32 / 0x200).to_le_bytes());
        data[0x124..0x128].copy_from_slice(&(ncch.len() as u32 / 0x200).to_le_bytes());
        data.extend_from_slice(ncch);
        data
    }

    /// English short title and publisher of `info`'s SMDH.
    fn english_title(info: &CtrInfo) -> Option<(String, String)> {
        let title = info
            .smdh
            .as_ref()?
            .titles
            .iter()
            .find(|t| t.language == "English")?;
        Some((title.short_description.clone(), title.publisher.clone()))
    }

    #[tokio::test]
    async fn cia_converted_from_a_cci_reads_the_smdh_from_its_exefs() {
        use crate::nintendo::ctr::convert::cci_to_cia;

        let title_id = 0x0004_0000_0003_0000;
        let dir = tempfile::tempdir().unwrap();
        let cci = dir.path().join("game.cci");
        let ncch = make_ncch_with_icon(title_id, &smdh_with_icon("Homebrew", "Author"));
        std::fs::write(&cci, make_ncsd_around(&ncch, title_id)).unwrap();
        let cia = dir.path().join("game.cia");
        cci_to_cia(&cci, &cia, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        let from_cci = read_info(&cci, &SeedSource::default()).unwrap();
        let from_cia = read_info(&cia, &SeedSource::default()).unwrap();
        assert_eq!(from_cia.format, CtrFormat::Cia);
        assert_eq!(
            english_title(&from_cia),
            Some(("Homebrew".to_string(), "Author".to_string()))
        );
        assert_eq!(english_title(&from_cia), english_title(&from_cci));
        let icon = |info: &CtrInfo| info.icon.as_ref().map(|i| i.png_bytes.clone());
        assert!(icon(&from_cia).is_some());
        assert_eq!(icon(&from_cia), icon(&from_cci));
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn encrypted_cia_without_meta_reads_the_smdh_through_the_title_key() {
        use crate::nintendo::ctr::test_fixtures::write_encrypted_cia_from;

        let title_id = 0x0004_0000_0003_0000;
        let dir = tempfile::tempdir().unwrap();
        let ncch = make_ncch_with_icon(title_id, &smdh_with_icon("Homebrew", "Author"));
        let cia = write_encrypted_cia_from(dir.path(), "game.cia", title_id, ncch);

        let info = read_info(&cia, &SeedSource::default()).unwrap();
        assert_eq!(info.product_code, "CTR-P-TEST");
        assert_eq!(
            english_title(&info),
            Some(("Homebrew".to_string(), "Author".to_string()))
        );
        assert!(info.icon.is_some());
    }

    /// [`make_ncch_with_icon`] flagged for seed crypto, with the seed check
    /// of `seed`, written as `game.cxi` next to a `seeddb.bin` holding it.
    fn write_seed_crypto_cxi(
        dir: &Path,
        title_id: u64,
        seed: [u8; 16],
        flags7: u8,
    ) -> (std::path::PathBuf, SeedSource) {
        use crate::nintendo::ctr::seed::seedcheck_value;
        use crate::nintendo::ctr::test_fixtures::make_seeddb;

        let mut ncch = make_ncch_with_icon(title_id, &smdh_with_icon("Seeded", "Author"));
        ncch[0x188 + 7] = flags7;
        ncch[0x114..0x118]
            .copy_from_slice(&seedcheck_value(&seed, &title_id.to_le_bytes()).to_be_bytes());
        let cxi = dir.join("game.cxi");
        std::fs::write(&cxi, ncch).unwrap();
        let seeddb = dir.join("seeddb.bin");
        std::fs::write(&seeddb, make_seeddb(&[(title_id, seed)])).unwrap();
        let seeds = SeedSource::new(&cxi, Some(seeddb)).unwrap();
        (cxi, seeds)
    }

    /// A CIA whose ticket asks for a common key no key file or build
    /// supplies still shows its ticket and TMD fields and names the key.
    #[test]
    fn cia_without_its_common_key_shows_ticket_and_tmd_and_names_the_key() {
        use crate::nintendo::ctr::test_fixtures::synth_cia_with_content;
        use sha2::Digest;

        let title_id = 0x0004_000E_0003_0000;
        let content = vec![0x5A; 0x200];
        let hash = sha2::Sha256::digest(&content).into();
        let (_tmp, cia_path) =
            synth_cia_with_content(title_id, vec![(0, 0, content.clone(), hash)], content, true);
        let mut cia = std::fs::read(&cia_path).unwrap();
        let header = CiaHeader::read_le(&mut Cursor::new(&cia)).unwrap();
        let index_at =
            header.layout().ticket_start + TICKET_SIG_BODY_OFFSET + TICKET_COMMON_KEY_IDX_OFFSET;
        cia[index_at as usize] = 9;
        std::fs::write(&cia_path, cia).unwrap();

        let info = read_info(&cia_path, &SeedSource::default()).unwrap();
        assert_eq!(info.missing_key.as_deref(), Some("common9"));
        assert!(info.content_unread);
        assert_eq!(info.format, CtrFormat::Cia);
        assert_eq!(info.title_id, "0004000E00030000");
        assert_eq!(info.content_kind, Some(ContentKind::Update));
        assert_eq!(info.title_version, Some(0x0100));
        assert_eq!(info.cia_contents.len(), 1);
        assert!(info.cia_contents[0].encrypted);
        assert!(info.product_code.is_empty());
    }

    #[test]
    fn seed_crypto_ncch_shows_its_smdh() {
        use crate::nintendo::ctr::constants::{NCCH_FLAGS7_NOCRYPTO, NCCH_FLAGS7_SEED_CRYPTO};

        let title_id = 0x0004_0000_0012_3400;
        let dir = tempfile::tempdir().unwrap();
        let (cxi, seeds) = write_seed_crypto_cxi(
            dir.path(),
            title_id,
            [0x11; 16],
            NCCH_FLAGS7_NOCRYPTO | NCCH_FLAGS7_SEED_CRYPTO,
        );

        let info = read_info(&cxi, &seeds).unwrap();
        assert!(info.seed_crypto);
        assert_eq!(info.seed_found, Some(true));
        assert_eq!(
            english_title(&info),
            Some(("Seeded".to_string(), "Author".to_string()))
        );
        assert!(info.icon.is_some());
    }

    /// The ExeFS header and icon use the primary key under seed crypto, so
    /// the SMDH reads with or without the seed.
    #[cfg(feature = "embedded-keys")]
    #[test]
    fn encrypted_seed_crypto_ncch_reads_its_icon_with_the_primary_key() {
        use crate::nintendo::ctr::constants::{NCCH_FLAGS7_SEED_CRYPTO, key_x};
        use crate::nintendo::ctr::decrypt::cia::{Aes128Ctr, derive_ctr_key, get_ncch_aes_counter};
        use crate::nintendo::ctr::decrypt::model::NcchSection;
        use aes::cipher::{KeyIvInit, StreamCipher};

        let title_id = 0x0004_0000_0012_3400;
        let dir = tempfile::tempdir().unwrap();
        let (cxi, seeds) =
            write_seed_crypto_cxi(dir.path(), title_id, [0x11; 16], NCCH_FLAGS7_SEED_CRYPTO);
        let mut ncch = std::fs::read(&cxi).unwrap();
        let header = NcchHeader::read(&mut Cursor::new(&ncch)).unwrap();
        let key = derive_ctr_key(
            key_x(0).unwrap(),
            u128::from_be_bytes(header.signature[..16].try_into().unwrap()),
        )
        .unwrap();
        Aes128Ctr::new_from_slices(&key, &get_ncch_aes_counter(&header, NcchSection::ExeFS))
            .unwrap()
            .apply_keystream(&mut ncch[0xA00..]);
        std::fs::write(&cxi, ncch).unwrap();

        for seeds in [seeds, SeedSource::default()] {
            let info = read_info(&cxi, &seeds).unwrap();
            assert!(info.ncch_encrypted);
            assert_eq!(
                english_title(&info),
                Some(("Seeded".to_string(), "Author".to_string()))
            );
        }
    }

    /// Builds a minimal 3DSX file with an extended header and an embedded
    /// SMDH placed right after the header.
    fn build_minimal_3dsx_with_smdh(smdh: &[u8]) -> Vec<u8> {
        const HEADER_SIZE: u16 = 0x2C;
        let mut data = vec![0u8; HEADER_SIZE as usize];
        data[0..4].copy_from_slice(b"3DSX");
        data[0x04..0x06].copy_from_slice(&HEADER_SIZE.to_le_bytes());
        let smdh_offset = HEADER_SIZE as u32;
        let smdh_size = smdh.len() as u32;
        data[0x20..0x24].copy_from_slice(&smdh_offset.to_le_bytes());
        data[0x24..0x28].copy_from_slice(&smdh_size.to_le_bytes());
        data.extend_from_slice(smdh);
        data
    }

    #[test]
    fn read_info_on_3dsx_decodes_embedded_smdh() {
        let smdh = build_minimal_smdh("Homebrew", "Author");
        let data = build_minimal_3dsx_with_smdh(&smdh);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.3dsx");
        std::fs::write(&path, &data).unwrap();

        let info = read_info(&path, &SeedSource::default()).unwrap();
        assert_eq!(info.format, CtrFormat::Threedsx);
        assert!(!info.compressed);
        assert_eq!(info.content_kind, None);
        let smdh_info = info.smdh.expect("smdh should be decoded");
        let title = smdh_info
            .titles
            .iter()
            .find(|t| t.language == "English")
            .expect("english title");
        assert_eq!(title.short_description, "Homebrew");
        assert_eq!(title.publisher, "Author");
        assert!(info.icon.is_some());
    }

    #[tokio::test]
    async fn read_info_on_z3dsx_decompresses_and_reports_compressed() {
        let smdh = build_minimal_smdh("Homebrew", "Author");
        let data = build_minimal_3dsx_with_smdh(&smdh);

        let dir = tempfile::tempdir().unwrap();
        let dsx_path = dir.path().join("game.3dsx");
        let z3dsx_path = dir.path().join("game.z3dsx");
        std::fs::write(&dsx_path, &data).unwrap();

        compress_rom(
            &dsx_path,
            &z3dsx_path,
            None,
            false,
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();

        let info = read_info(&z3dsx_path, &SeedSource::default()).unwrap();
        assert_eq!(info.format, CtrFormat::Threedsx);
        assert!(info.compressed);
        assert!(info.smdh.is_some());
    }

    #[tokio::test]
    async fn read_info_on_zcci_reports_the_z3ds_header_and_metadata() {
        use crate::nintendo::ctr::test_fixtures::{SYNTH_CIA_TITLE_ID, make_fake_ncsd};

        let dir = tempfile::tempdir().unwrap();
        let cci = dir.path().join("game.cci");
        let zcci = dir.path().join("game.zcci");
        let image = make_fake_ncsd(SYNTH_CIA_TITLE_ID);
        std::fs::write(&cci, &image).unwrap();
        compress_rom(&cci, &zcci, Some(7), false, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        let info = read_info(&zcci, &SeedSource::default()).unwrap();
        let z3ds = info.z3ds.expect("Z3DS fields");
        assert_eq!(z3ds.underlying_magic, "NCSD");
        assert_eq!(z3ds.version, 1);
        assert_eq!(z3ds.uncompressed_size, image.len() as u64);
        assert!(z3ds.compressed_size > 0);
        let names: Vec<_> = z3ds.metadata.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["compressor", "date", "maxframesize", "zstdlevel"]);
        assert_eq!(z3ds.metadata[3].value, "7");
        assert!(
            read_info(&cci, &SeedSource::default())
                .unwrap()
                .z3ds
                .is_none()
        );
    }

    #[tokio::test]
    async fn a_z3ds_inside_a_z3ds_is_refused() {
        let (dir, zcxi) = zcxi_with_frames(64 * 1024).await;
        let inner = dir.path().join("inner.cxi");
        std::fs::copy(&zcxi, &inner).unwrap();
        let nested = dir.path().join("nested.zcxi");
        compress_rom(&inner, &nested, None, true, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        assert!(read_title_version(&zcxi).is_ok());
        let err = read_title_version(&nested).unwrap_err();
        assert!(format!("{err:#}").contains("itself Z3DS"), "{err:#}");
        let err = read_info(&nested, &SeedSource::default()).unwrap_err();
        assert!(format!("{err:#}").contains("itself Z3DS"), "{err:#}");
    }

    /// Compresses a synthetic CXI into `game.zcxi` inside a fresh tempdir.
    async fn zcxi_with_frames(size: usize) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let cxi_path = dir.path().join("game.cxi");
        let zcxi_path = dir.path().join("game.zcxi");
        std::fs::write(&cxi_path, make_fake_decrypted_cxi(size)).unwrap();
        compress_rom(
            &cxi_path,
            &zcxi_path,
            None,
            false,
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();
        (dir, zcxi_path)
    }

    /// Number of zstd frames in the `game.zcxi` payload per its seek table.
    fn zcxi_frame_count(zcxi_path: &std::path::Path) -> usize {
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(zcxi_path)
            .unwrap();
        let mut header_buf = [0u8; 0x20];
        file.read_exact(&mut header_buf).unwrap();
        let header = Z3dsHeader::read(&mut Cursor::new(&header_buf)).unwrap();
        let payload_offset = header.header_size as u64 + header.metadata_size as u64;
        crate::nintendo::ctr::z3ds::plan_decompress_work(
            &file,
            payload_offset,
            header.compressed_size,
        )
        .unwrap()
        .len()
    }

    /// Zeroes the first 4 bytes (zstd frame magic) of the seek-table frame
    /// at `index`, so decoding that frame fails deterministically.
    fn corrupt_zstd_frame_magic(zcxi_path: &std::path::Path, index: usize) {
        use std::io::Write;

        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(zcxi_path)
            .unwrap();
        let mut header_buf = [0u8; 0x20];
        file.read_exact(&mut header_buf).unwrap();
        let header = Z3dsHeader::read(&mut Cursor::new(&header_buf)).unwrap();
        let payload_offset = header.header_size as u64 + header.metadata_size as u64;
        let frames = crate::nintendo::ctr::z3ds::plan_decompress_work(
            &file,
            payload_offset,
            header.compressed_size,
        )
        .unwrap();
        let frame = &frames[index];
        file.seek(SeekFrom::Start(frame.file_offset)).unwrap();
        file.write_all(&[0u8; 4]).unwrap();
    }

    #[tokio::test]
    async fn read_info_on_z3ds_reads_only_the_frames_it_needs() {
        let (_dir, zcxi_path) = zcxi_with_frames(3 * 256 * 1024).await;
        let count = zcxi_frame_count(&zcxi_path);
        assert!(count >= 2);
        corrupt_zstd_frame_magic(&zcxi_path, count - 1);

        let info = read_info(&zcxi_path, &SeedSource::default()).unwrap();
        assert_eq!(info.format, CtrFormat::Ncch);
        assert!(info.compressed);
    }

    #[tokio::test]
    async fn read_info_on_z3ds_with_corrupt_first_frame_errors() {
        let (_dir, zcxi_path) = zcxi_with_frames(3 * 256 * 1024).await;
        corrupt_zstd_frame_magic(&zcxi_path, 0);

        assert!(read_info(&zcxi_path, &SeedSource::default()).is_err());
    }

    #[test]
    fn read_info_on_3dsx_without_smdh_still_succeeds() {
        // header_size below 0x2C means no extended header / no SMDH fields.
        let data = vec![b'3', b'D', b'S', b'X', 0x20, 0x00, 0, 0];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.3dsx");
        std::fs::write(&path, &data).unwrap();

        let info = read_info(&path, &SeedSource::default()).unwrap();
        assert_eq!(info.format, CtrFormat::Threedsx);
        assert!(info.smdh.is_none());
        assert!(info.icon.is_none());
    }

    #[test]
    fn read_info_on_3dsx_with_bogus_smdh_size_still_succeeds() {
        // A header claiming a huge smdh_size (not matching SMDH_TOTAL_SIZE)
        // must not be trusted for an allocation; the read still succeeds,
        // just without a decoded SMDH.
        let smdh = build_minimal_smdh("Homebrew", "Author");
        let mut data = build_minimal_3dsx_with_smdh(&smdh);
        data[0x24..0x28].copy_from_slice(&u32::MAX.to_le_bytes());

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.3dsx");
        std::fs::write(&path, &data).unwrap();

        let info = read_info(&path, &SeedSource::default()).unwrap();
        assert_eq!(info.format, CtrFormat::Threedsx);
        assert!(info.smdh.is_none());
        assert!(info.icon.is_none());
    }

    fn cia_with_title_id(title_id: u64) -> (tempfile::TempDir, std::path::PathBuf) {
        use crate::nintendo::ctr::test_fixtures::{make_ncch_header_bytes, synth_cia_with_content};
        use sha2::{Digest, Sha256};

        let content = make_ncch_header_bytes(title_id);
        let content_hash = {
            let mut h = Sha256::new();
            h.update(&content);
            let d = h.finalize();
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&d);
            arr
        };
        synth_cia_with_content(
            title_id,
            vec![(0, 0, content.clone(), content_hash)],
            content,
            false,
        )
    }

    #[test]
    fn content_kind_maps_update_title_id() {
        let (_tmp, cia_path) = cia_with_title_id(0x0004000E_12345678u64);
        let info = read_info(&cia_path, &SeedSource::default()).unwrap();
        assert_eq!(info.title_id, "0004000E12345678");
        assert_eq!(info.content_kind, Some(ContentKind::Update));
    }

    #[test]
    fn title_version_comes_from_a_cia_tmd_and_is_none_for_a_cart() {
        use crate::nintendo::ctr::test_fixtures::{make_fake_ncsd, write_synth_cia};

        let dir = tempfile::tempdir().unwrap();
        let cia = write_synth_cia(dir.path(), "update.cia", 0x0004_000E_0003_0000, 0x0412);
        let info = read_info(&cia, &SeedSource::default()).unwrap();
        assert_eq!(info.title_version, Some(0x0412));

        let cci = dir.path().join("game.cci");
        std::fs::write(&cci, make_fake_ncsd(0x0004_0000_0003_0000)).unwrap();
        let info = read_info(&cci, &SeedSource::default()).unwrap();
        assert_eq!(info.title_version, None);
    }

    #[test]
    fn content_kind_maps_system_title_id() {
        for title_id in [0x0004001000030000u64, 0x0004003000030000u64] {
            let (_tmp, cia_path) = cia_with_title_id(title_id);
            let info = read_info(&cia_path, &SeedSource::default()).unwrap();
            assert_eq!(info.content_kind, Some(ContentKind::System));
        }
    }

    /// Persists `bytes` as `name` inside `dir` and appends it to `builder`
    /// under that exact archive name.
    fn tar_append(builder: &mut tar::Builder<std::fs::File>, dir: &Path, name: &str, bytes: &[u8]) {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        builder.append_path_with_name(&path, name).unwrap();
    }

    #[test]
    fn read_info_on_bcci_reports_primary_ncsd_and_member_rows() {
        use crate::nintendo::ctr::bundle::BundleKind;
        use crate::nintendo::ctr::test_fixtures::{SYNTH_CIA_TITLE_ID, make_fake_ncsd, synth_cia};

        let dir = tempfile::tempdir().unwrap();
        let (_cia_tmp, cia_path, _) = synth_cia(SYNTH_CIA_TITLE_ID, 0x400);

        let bundle_path = dir.path().join("game.bcci");
        let mut builder = tar::Builder::new(std::fs::File::create(&bundle_path).unwrap());
        tar_append(
            &mut builder,
            dir.path(),
            "game.cci",
            &make_fake_ncsd(SYNTH_CIA_TITLE_ID),
        );
        std::fs::copy(&cia_path, dir.path().join("update.cia")).unwrap();
        builder
            .append_path_with_name(dir.path().join("update.cia"), "update.cia")
            .unwrap();
        builder.finish().unwrap();
        let bundle_size = std::fs::metadata(&bundle_path).unwrap().len();

        let info = read_info(&bundle_path, &SeedSource::default()).unwrap();
        assert_eq!(info.format, CtrFormat::Ncsd);
        assert_eq!(info.bundle_kind, Some(BundleKind::Cci));
        assert_eq!(info.physical_bytes, bundle_size);
        assert_eq!(info.bundled_titles.len(), 2);
        assert!(info.bundled_titles[0].main);
        assert_eq!(info.bundled_titles[0].name, "game.cci");
        assert!(!info.bundled_titles[0].compressed);
        assert!(!info.bundled_titles[1].main);
        assert_eq!(info.bundled_titles[1].format, CtrFormat::Cia);
        assert!(!info.bundled_titles[1].title_id.is_empty());
    }

    #[test]
    fn read_info_reports_a_listing_capped_at_the_member_limit() {
        use crate::nintendo::ctr::bundle::MAX_MEMBERS;
        use crate::nintendo::ctr::test_fixtures::{SYNTH_CIA_TITLE_ID, synth_cia};

        let dir = tempfile::tempdir().unwrap();
        let (_cia_tmp, cia_path, _) = synth_cia(SYNTH_CIA_TITLE_ID, 0x400);
        let bundle_path = dir.path().join("big.bcia");
        let mut builder = tar::Builder::new(std::fs::File::create(&bundle_path).unwrap());
        for i in 0..MAX_MEMBERS + 3 {
            builder
                .append_path_with_name(&cia_path, format!("m{i}.cia"))
                .unwrap();
        }
        builder.finish().unwrap();

        let info = read_info(&bundle_path, &SeedSource::default()).unwrap();
        assert_eq!(info.bundled_titles.len(), MAX_MEMBERS);
        assert!(info.bundled_titles_truncated);
    }

    #[test]
    fn read_info_on_bcia_picks_first_cia_as_primary() {
        use crate::nintendo::ctr::bundle::BundleKind;
        use crate::nintendo::ctr::test_fixtures::{make_ncch_header_bytes, synth_cia_with_content};
        use sha2::Digest;

        let dir = tempfile::tempdir().unwrap();
        let synth = |title_id: u64, name: &str| {
            let content = make_ncch_header_bytes(title_id);
            let content_hash = {
                let mut h = sha2::Sha256::new();
                h.update(&content);
                let mut arr = [0u8; 32];
                arr.copy_from_slice(&h.finalize());
                arr
            };
            let (_tmp, path) = synth_cia_with_content(
                title_id,
                vec![(0, 0, content.clone(), content_hash)],
                content,
                false,
            );
            let dest = dir.path().join(name);
            std::fs::copy(&path, &dest).unwrap();
            dest
        };
        let first = synth(0x00040000_00000001, "game.cia");
        let second = synth(0x0004000E_00000002, "update.cia");

        let bundle_path = dir.path().join("titles.bcia");
        let mut builder = tar::Builder::new(std::fs::File::create(&bundle_path).unwrap());
        builder.append_path_with_name(&first, "game.cia").unwrap();
        builder
            .append_path_with_name(&second, "update.cia")
            .unwrap();
        builder.finish().unwrap();

        let info = read_info(&bundle_path, &SeedSource::default()).unwrap();
        assert_eq!(info.bundle_kind, Some(BundleKind::Cia));
        assert_eq!(info.format, CtrFormat::Cia);
        assert_eq!(info.title_id, "0004000000000001");
        assert_eq!(info.bundled_titles.len(), 2);
        // A CIA bundle has no bootable main, so neither row claims it.
        assert!(!info.bundled_titles[0].main);
        assert_eq!(info.bundled_titles[0].title_id, "0004000000000001");
        assert!(!info.bundled_titles[1].main);
        assert_eq!(info.bundled_titles[1].title_id, "0004000E00000002");
    }

    #[test]
    fn read_info_on_bcci_without_a_bootable_member_has_no_main() {
        use crate::nintendo::ctr::bundle::BundleKind;
        use crate::nintendo::ctr::test_fixtures::synth_cia_with_content;
        use sha2::{Digest, Sha256};

        let dir = tempfile::tempdir().unwrap();
        let synth = |title_id: u64, name: &str| {
            let content = vec![0u8; 0x200];
            let hash: [u8; 32] = Sha256::digest(&content).into();
            let (path, cia_path) = synth_cia_with_content(
                title_id,
                vec![(0, 0, content.clone(), hash)],
                content,
                false,
            );
            let dest = dir.path().join(name);
            std::fs::copy(&cia_path, &dest).unwrap();
            drop(path);
            dest
        };
        let first = synth(0x00040000_00000001, "game.cia");
        let second = synth(0x0004000E_00000002, "update.cia");

        let bundle_path = dir.path().join("only-cias.bcci");
        let mut builder = tar::Builder::new(std::fs::File::create(&bundle_path).unwrap());
        builder.append_path_with_name(&first, "game.cia").unwrap();
        builder
            .append_path_with_name(&second, "update.cia")
            .unwrap();
        builder.finish().unwrap();

        let info = read_info(&bundle_path, &SeedSource::default()).unwrap();
        assert_eq!(info.bundle_kind, Some(BundleKind::Cci));
        assert!(!info.bundled_titles.iter().any(|t| t.main));
        assert_eq!(info.format, CtrFormat::Cia);
    }

    #[test]
    fn read_info_on_bcia_with_only_a_main_member_describes_it() {
        use crate::nintendo::ctr::bundle::BundleKind;
        use crate::nintendo::ctr::test_fixtures::{SYNTH_CIA_TITLE_ID, make_fake_ncsd};

        let dir = tempfile::tempdir().unwrap();
        let bundle_path = dir.path().join("odd.bcia");
        let mut builder = tar::Builder::new(std::fs::File::create(&bundle_path).unwrap());
        tar_append(
            &mut builder,
            dir.path(),
            "game.cci",
            &make_fake_ncsd(SYNTH_CIA_TITLE_ID),
        );
        builder.finish().unwrap();

        let info = read_info(&bundle_path, &SeedSource::default()).unwrap();
        assert_eq!(info.bundle_kind, Some(BundleKind::Cia));
        assert_eq!(info.format, CtrFormat::Ncsd);
        assert_eq!(info.bundled_titles.len(), 1);
        // A CIA bundle has no main, even around a CCI member.
        assert!(!info.bundled_titles[0].main);
        assert_eq!(info.bundled_titles[0].name, "game.cci");
    }

    #[test]
    fn read_info_on_bundle_lists_unknown_member_as_unknown_row() {
        use crate::nintendo::ctr::bundle::BundleKind;
        use crate::nintendo::ctr::test_fixtures::{SYNTH_CIA_TITLE_ID, synth_cia};

        let dir = tempfile::tempdir().unwrap();
        let (_cia_tmp, cia_path, _) = synth_cia(SYNTH_CIA_TITLE_ID, 0x400);

        let bundle_path = dir.path().join("mixed.bcia");
        let mut builder = tar::Builder::new(std::fs::File::create(&bundle_path).unwrap());
        builder
            .append_path_with_name(&cia_path, "game.cia")
            .unwrap();
        tar_append(&mut builder, dir.path(), "notes.txt", b"not a rom at all");
        builder.finish().unwrap();

        let info = read_info(&bundle_path, &SeedSource::default()).unwrap();
        assert_eq!(info.bundle_kind, Some(BundleKind::Cia));
        assert_eq!(info.format, CtrFormat::Cia);
        assert_eq!(info.bundled_titles.len(), 2);
        assert!(!info.bundled_titles[0].main);
        assert!(!info.bundled_titles[1].main);
        assert_eq!(info.bundled_titles[1].format, CtrFormat::Unknown);
        assert!(info.bundled_titles[1].title_id.is_empty());
        assert_eq!(info.bundled_titles[1].name, "notes.txt");
    }

    #[test]
    fn bundle_members_carry_their_version_product_code_region_and_contents() {
        use crate::nintendo::ctr::test_fixtures::synth_cia_with_content;
        use sha2::Digest;

        let dir = tempfile::tempdir().unwrap();
        let members = [
            ("game.cia", 0x0004_0000_0003_0000u64, 0u16, b"CTR-P-AGME"),
            ("update.cia", 0x0004_000E_0003_0000, 0x0412, b"CTR-U-AGME"),
            ("dlc.cia", 0x0004_008C_0003_0000, 0x0008, b"CTR-M-AGME"),
        ];
        let bundle_path = dir.path().join("game.bcia");
        let mut builder = tar::Builder::new(std::fs::File::create(&bundle_path).unwrap());
        for (name, title_id, version, product_code) in members {
            let mut ncch = make_ncch_with_icon(title_id, &smdh_with_icon("Game", "Publisher"));
            ncch[0x150..0x15A].copy_from_slice(product_code);
            let hash = sha2::Sha256::digest(&ncch).into();
            let (_tmp, built) =
                synth_cia_with_content(title_id, vec![(0, 0, ncch.clone(), hash)], ncch, false);
            let mut cia = std::fs::read(built).unwrap();
            let header = CiaHeader::read_le(&mut Cursor::new(&cia)).unwrap();
            let at = (header.layout().tmd_start + TMD_TITLE_VERSION_OFFSET) as usize;
            cia[at..at + 2].copy_from_slice(&version.to_be_bytes());
            tar_append(&mut builder, dir.path(), name, &cia);
        }
        builder.finish().unwrap();

        let info = read_info(&bundle_path, &SeedSource::default()).unwrap();
        assert_eq!(info.bundled_titles.len(), members.len());
        for (member, (name, _, version, product_code)) in info.bundled_titles.iter().zip(members) {
            assert_eq!(member.name, name);
            assert_eq!(member.product_code.as_bytes(), product_code, "{name}");
            assert_eq!(member.title_version, Some(version), "{name}");
            assert_eq!(member.region_names, ["RegionFree"], "{name}");
            assert_eq!(member.cia_contents.len(), 1, "{name}");
        }
    }

    #[test]
    fn read_bundle_info_prefers_cci_over_cxi_and_cia_regardless_of_position() {
        use crate::nintendo::ctr::test_fixtures::{SYNTH_CIA_TITLE_ID, make_fake_ncsd, synth_cia};

        let dir = tempfile::tempdir().unwrap();
        let (_cia_tmp, cia_path, _) = synth_cia(SYNTH_CIA_TITLE_ID, 0x400);

        let bundle_path = dir.path().join("game.bcci");
        let mut builder = tar::Builder::new(std::fs::File::create(&bundle_path).unwrap());
        builder
            .append_path_with_name(&cia_path, "update.cia")
            .unwrap();
        tar_append(
            &mut builder,
            dir.path(),
            "game.cxi",
            &make_fake_decrypted_cxi(0x400),
        );
        tar_append(
            &mut builder,
            dir.path(),
            "game.cci",
            &make_fake_ncsd(SYNTH_CIA_TITLE_ID),
        );
        builder.finish().unwrap();

        let info = read_info(&bundle_path, &SeedSource::default()).unwrap();
        assert_eq!(info.bundled_titles.len(), 3);
        assert!(!info.bundled_titles[0].main);
        assert!(!info.bundled_titles[1].main);
        assert!(info.bundled_titles[2].main);
        assert_eq!(info.bundled_titles[2].name, "game.cci");
        assert_eq!(info.format, CtrFormat::Ncsd);
    }

    #[test]
    fn read_bundle_info_falls_back_to_cxi_when_no_cci_member() {
        use crate::nintendo::ctr::test_fixtures::{SYNTH_CIA_TITLE_ID, synth_cia};

        let dir = tempfile::tempdir().unwrap();
        let (_cia_tmp, cia_path, _) = synth_cia(SYNTH_CIA_TITLE_ID, 0x400);

        let bundle_path = dir.path().join("game.bcxi");
        let mut builder = tar::Builder::new(std::fs::File::create(&bundle_path).unwrap());
        builder
            .append_path_with_name(&cia_path, "update.cia")
            .unwrap();
        tar_append(
            &mut builder,
            dir.path(),
            "game.cxi",
            &make_fake_decrypted_cxi(0x400),
        );
        builder.finish().unwrap();

        let info = read_info(&bundle_path, &SeedSource::default()).unwrap();
        assert_eq!(info.bundled_titles.len(), 2);
        assert!(!info.bundled_titles[0].main);
        assert!(info.bundled_titles[1].main);
        assert_eq!(info.bundled_titles[1].name, "game.cxi");
        assert_eq!(info.format, CtrFormat::Ncch);
    }

    #[test]
    fn read_bundle_info_does_not_boot_a_cxi_member_in_a_bcci() {
        use crate::nintendo::ctr::test_fixtures::{SYNTH_CIA_TITLE_ID, synth_cia};

        let dir = tempfile::tempdir().unwrap();
        let (_cia_tmp, cia_path, _) = synth_cia(SYNTH_CIA_TITLE_ID, 0x400);

        let bundle_path = dir.path().join("game.bcci");
        let mut builder = tar::Builder::new(std::fs::File::create(&bundle_path).unwrap());
        builder
            .append_path_with_name(&cia_path, "update.cia")
            .unwrap();
        tar_append(
            &mut builder,
            dir.path(),
            "game.cxi",
            &make_fake_decrypted_cxi(0x400),
        );
        builder.finish().unwrap();

        let info = read_info(&bundle_path, &SeedSource::default()).unwrap();
        assert_eq!(info.bundled_titles.len(), 2);
        // Only a .bcxi boots a CXI, so the fallback member stays a plain
        // row even though it is the primary.
        assert!(!info.bundled_titles[0].main);
        assert!(!info.bundled_titles[1].main);
        assert_eq!(info.bundled_titles[1].name, "game.cxi");
        assert_eq!(info.format, CtrFormat::Ncch);
    }

    #[tokio::test]
    async fn title_version_reads_back_from_cia_zcia_and_bundle_entries() {
        use crate::nintendo::ctr::bundle::{bundle_async, plan_bundle};
        use crate::nintendo::ctr::test_fixtures::{make_fake_ncsd, write_synth_cia};

        let base = 0x0004_0000_0003_0000u64;
        let update = 0x0004_000E_0003_0000u64;
        let dir = tempfile::tempdir().unwrap();
        let cia = write_synth_cia(dir.path(), "update.cia", update, 0x0400);
        assert_eq!(read_title_version(&cia).unwrap(), (update, Some(0x0400)));

        let zcia = dir.path().join("update.zcia");
        compress_rom(&cia, &zcia, None, false, &NoProgress, CancelToken::new())
            .await
            .unwrap();
        assert_eq!(read_title_version(&zcia).unwrap(), (update, Some(0x0400)));

        let cci = dir.path().join("game.cci");
        std::fs::write(&cci, make_fake_ncsd(base)).unwrap();
        assert_eq!(read_title_version(&cci).unwrap(), (base, None));

        let bundle = dir.path().join("game.bcci");
        bundle_async(
            plan_bundle(&[cci, zcia]).unwrap(),
            bundle.clone(),
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();
        let read: Vec<_> = list_bundle(&bundle)
            .unwrap()
            .entries
            .iter()
            .map(|entry| read_bundle_entry_title_version(&bundle, entry).unwrap())
            .collect();
        assert_eq!(read, [(base, None), (update, Some(0x0400))]);
    }

    #[test]
    fn bundled_title_row_flags_encryption_from_cia_contents() {
        let entry = BundleEntry {
            name: "game.cia".to_string(),
            offset: 0,
            size: 0x400,
            regular: true,
        };
        let mut info = CtrInfo::default();
        assert!(!bundled_title_row(&info, &entry, false).encrypted);

        info.cia_contents.push(CtrContentEntry {
            index: 0,
            content_id: "00000000".to_string(),
            size: 0x200,
            encrypted: true,
        });
        // Title-key encryption lives in the TMD content flags, not the
        // NCCH header, so the row reports it from the content records.
        assert!(bundled_title_row(&info, &entry, false).encrypted);
    }

    /// An archived title stages a prefix of a large content 0 and still
    /// reads the SMDH near its start.
    #[cfg(feature = "embedded-keys")]
    #[test]
    fn archived_cdn_content_0_stages_a_prefix_and_keeps_the_smdh() {
        use crate::nintendo::cdn::{INFO_CONTENT_LIMIT, stage_title_for_info};
        use crate::nintendo::ctr::test_fixtures::write_encrypted_cdn_title_from;

        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("title");
        let title_id = 0x0004_0000_0012_3400;
        let ncch = make_ncch_with_icon(title_id, &smdh_with_icon("Game", "Publisher"));
        write_encrypted_cdn_title_from(&folder, title_id, 0, true, ncch);
        // Zeros past the end, so content 0 runs over the limit.
        let content0 = std::fs::OpenOptions::new()
            .write(true)
            .open(folder.join("00000000"))
            .unwrap();
        content0.set_len(INFO_CONTENT_LIMIT + (1 << 20)).unwrap();
        let zip_path = dir.path().join("title.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        for entry in std::fs::read_dir(&folder).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            zip.start_file(
                name,
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated),
            )
            .unwrap();
            std::io::copy(&mut std::fs::File::open(entry.path()).unwrap(), &mut zip).unwrap();
        }
        zip.finish().unwrap();

        let (staged, _) = stage_title_for_info(&zip_path, &CancelToken::new())
            .unwrap()
            .unwrap();
        assert_eq!(
            std::fs::metadata(staged.path().join("00000000"))
                .unwrap()
                .len(),
            INFO_CONTENT_LIMIT
        );
        let from_folder = read_info(&folder, &SeedSource::default()).unwrap();
        let from_staged = read_info(staged.path(), &SeedSource::default()).unwrap();
        assert_eq!(
            english_title(&from_staged),
            Some(("Game".to_string(), "Publisher".to_string()))
        );
        assert!(from_staged.icon.is_some());
        assert_eq!(
            serde_json::to_value((&from_staged.smdh, &from_staged.icon)).unwrap(),
            serde_json::to_value((&from_folder.smdh, &from_folder.icon)).unwrap()
        );
    }
}
