//! Wii disc metadata extraction: the disc header, partition table, TMD,
//! and the decoded IMET banner icon, for the `rvl info` command.

use crate::info::{Image, MultilingualString};
use crate::keys::console::ConsoleKey;
use crate::nintendo::disc::input::DiscContainerDetails;
use crate::nintendo::disc::rvz::error::RvzError;
use crate::nintendo::disc::wbfs::reader::split_head;
use crate::nintendo::rvl::banner;
use crate::nintendo::rvl::constants::{
    WII_MAGIC, WII_MAGIC_OFFSET, WII_PARTITION_HEADER_TMD_SIZE_OFFSET,
    WII_TICKET_COMMON_KEY_INDEX_OFFSET,
};
use crate::nintendo::rvl::disc::{WiiPartitionEntry, decrypt_title_key, read_partition_table};
use crate::nintendo::rvl::fst::find_file;
use crate::nintendo::rvl::models::banner_bin::{maybe_decompress_lz77_ascii, strip_imd5};
use crate::nintendo::rvl::models::imet::ImetHeader;
use crate::nintendo::rvl::models::imet::{
    IMET_HEADER_OFFSET, IMET_MAGIC, IMET_NAMES_OFFSET, IMET_TOTAL_NAMES_BYTES,
};
use crate::nintendo::rvl::models::tmd::{WiiTmd, WiiTmdContent};
use crate::nintendo::rvl::models::u8_archive::U8Archive;
use crate::nintendo::rvl::partition::read_partition_info;
use crate::nintendo::rvl::partition_reader::PartitionPayloadReader;
use crate::nintendo::rvl::wad::{read_cdn_view, read_wad_view};
use crate::nintendo::wup::title_key_derive::derive_title_key;
use crate::util::aes::aes128_cbc_decrypt_nopad;
use crate::util::bytes::{cstr_ascii, cstr_shift_jis, cstr_windows_1252};
use crate::util::extent_end;
use crate::util::pixel::{
    decode_cmpr_tiled, decode_i4_tiled, decode_rgb5a3_tiled, decode_rgba32_tiled, encode_png,
};
use anyhow::{Context, Result, anyhow, bail};
use byteorder::BE as BE_;
use byteorder::{BE, ReadBytesExt};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::Path;

/// Metadata extracted from a Wii disc image: the disc header, partitions, TMD, and banner.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct RvlInfo {
    pub physical_bytes: u64,
    pub container: String,
    /// Header fields of a compressed or WBFS container; `None` for a plain image.
    pub container_details: Option<DiscContainerDetails>,
    pub game_id: String,
    pub maker_code: String,
    pub maker_name: Option<String>,
    pub disc_number: u8,
    pub disc_version: u8,
    pub game_name: String,
    pub region: String,
    pub partitions: Vec<RvlPartitionSummary>,
    pub tmd: Option<RvlTmdInfo>,
    pub imet_names: Option<MultilingualString>,
    pub image: Option<Image>,
}

/// One entry from the disc's partition table.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct RvlPartitionSummary {
    pub offset: u64,
    pub partition_type: u32,
    pub group: u8,
    pub kind: String,
}

/// Fields from the data partition's Title Metadata, surfaced for `rvl info`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct RvlTmdInfo {
    pub title_id: u64,
    /// [`Self::title_id`] formatted as 16 uppercase hex digits, so callers
    /// that need exact precision in JS/JSON (where `u64` loses precision
    /// above 2^53) can use this instead.
    #[serde(default)]
    pub title_id_hex: String,
    pub title_version: u16,
    pub system_version: u64,
    pub ios_slot: Option<u32>,
    pub region_name: String,
    pub content_count: u16,
    pub access_rights: u32,
}

/// Metadata of a Wii title in a `.wad` or a Wii CDN folder: its TMD and
/// ticket fields, plus the channel names and icon of the banner in
/// content 0 when the title key decrypts it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct WadInfo {
    /// Bytes of the `.wad`, or of the CDN files its `.wad` would hold.
    pub physical_bytes: u64,
    /// `WAD` or `CDN`.
    pub container: String,
    /// The title ID as 16 uppercase hex digits.
    pub title_id: String,
    pub title_version: u16,
    /// The IOS title ID the title runs on.
    pub system_version: u64,
    pub ios_slot: Option<u32>,
    pub region: String,
    /// The ticket's common key index (0 Wii, 1 Korean, 2 vWii); `None`
    /// for a CDN folder without a ticket, whose key derives from its title ID.
    pub common_key_index: Option<u8>,
    pub contents: Vec<WadContent>,
    pub imet_names: Option<MultilingualString>,
    pub image: Option<Image>,
    /// The key file entry the title key needs, when no key file or
    /// embedded key supplied it; the banner then stays unread.
    pub missing_key: Option<String>,
}

/// One content record of a WAD or CDN title's TMD.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct WadContent {
    /// The content ID as 8 uppercase hex digits.
    pub content_id: String,
    pub index: u16,
    pub content_type: u16,
    pub size: u64,
}

/// Largest content 0 decrypted to read its banner. A channel's banner,
/// icon and sound together stay far below it, so a larger content 0 holds
/// something else.
pub(crate) const MAX_BANNER_CONTENT: u64 = 16 << 20;

/// Reads the TMD and ticket of the `.wad` or Wii CDN folder at `path` and,
/// when the title key is available, the IMET banner in its content 0.
///
/// # Errors
/// Fails when the TMD or ticket cannot be read; a missing key or banner
/// only leaves the banner fields empty.
pub fn read_wad_info(path: &Path) -> Result<WadInfo> {
    let (title, container) = if path.is_dir() {
        (read_cdn_view(path), "CDN")
    } else {
        (read_wad_view(path), "WAD")
    };
    let title = title.with_context(|| format!("wad info: {}", path.display()))?;
    let tmd = &title.tmd;

    let key = match &title.ticket {
        Some(ticket) => decrypt_title_key(ticket).map_err(|err| match err {
            RvzError::NoEmbeddedKeys(_) => Some(
                match ticket[WII_TICKET_COMMON_KEY_INDEX_OFFSET] {
                    1 => ConsoleKey::WiiKoreanCommonKey,
                    2 => ConsoleKey::VwiiCommonKey,
                    _ => ConsoleKey::WiiCommonKey,
                }
                .name()
                .to_string(),
            ),
            _ => None,
        }),
        None => derive_title_key(tmd.title_id).map_err(|_| {
            Some(format!(
                "{}, {}",
                ConsoleKey::WiiUTitleKeySecret.name(),
                ConsoleKey::WiiUTitleKeyPassword.name()
            ))
        }),
    };
    let banner = match (&key, &title.content0) {
        (Ok(key), Some((content, file, offset))) => read_wad_banner(file, *offset, content, key)
            .map_err(|e| log::debug!("wad info: banner skipped ({})", e))
            .ok(),
        _ => None,
    };
    let (imet_names, image) = banner.as_ref().map(banner_extras).unwrap_or_default();

    Ok(WadInfo {
        physical_bytes: title.physical_bytes,
        container: container.to_string(),
        title_id: format!("{:016X}", tmd.title_id),
        title_version: tmd.title_version,
        system_version: tmd.system_version,
        ios_slot: tmd.ios_slot(),
        region: tmd.region_name().to_string(),
        common_key_index: title
            .ticket
            .map(|ticket| ticket[WII_TICKET_COMMON_KEY_INDEX_OFFSET]),
        contents: tmd
            .contents
            .iter()
            .map(|c| WadContent {
                content_id: format!("{:08X}", c.content_id),
                index: c.index,
                content_type: c.content_type,
                size: c.size,
            })
            .collect(),
        imet_names,
        image,
        missing_key: key.err().flatten(),
    })
}

/// Decrypts content 0 from `offset` in `file` and reads its IMET banner.
fn read_wad_banner(
    file: &Path,
    offset: u64,
    content: &WiiTmdContent,
    key: &[u8; 16],
) -> Result<OpeningBanner> {
    if content.size > MAX_BANNER_CONTENT {
        return Err(anyhow!("content 0 is too large for a banner"));
    }
    let mut plain = vec![0u8; usize::try_from(content.size.next_multiple_of(16))?];
    let mut f = File::open(file)?;
    f.seek(SeekFrom::Start(offset))?;
    f.read_exact(&mut plain)?;
    // Content 0's IV is its index, so all zero.
    aes128_cbc_decrypt_nopad(key, &[0; 16], &mut plain)
        .map_err(|e| anyhow!("decrypt content 0: {e}"))?;
    // A disc opening.bnr has its IMET tag at 0x40; a channel's content 0
    // puts another 0x40 bytes in front.
    let start = [0, 0x40]
        .into_iter()
        .find(|skip| {
            plain.get(skip + IMET_HEADER_OFFSET..skip + IMET_HEADER_OFFSET + 4)
                == Some(&IMET_MAGIC[..])
        })
        .ok_or_else(|| anyhow!("content 0 holds no IMET banner"))?;
    let imet = plain[start..]
        .iter()
        .take(IMET_NAMES_OFFSET + IMET_TOTAL_NAMES_BYTES)
        .copied()
        .collect();
    let members = read_outer_u8_members(&mut Cursor::new(&plain), 0, plain.len() as u64)
        .unwrap_or_else(|e| {
            log::warn!("wad info: banner image extraction failed: {}", e);
            Vec::new()
        });
    Ok(OpeningBanner { imet, members })
}

/// Reads disc header, partition table, TMD, and banner metadata from a Wii disc image.
/// A `.wbf1` .. `.wbf9` split part reads the whole set from its `.wbfs` head.
pub fn read_info(path: &Path) -> Result<RvlInfo> {
    let head = split_head(path);
    let path = match &head {
        Some(head) if !head.is_file() => bail!(
            "rvl info: {} is a split WBFS part, and its first part {} is missing",
            path.display(),
            head.display()
        ),
        Some(head) => head.as_path(),
        None => path,
    };

    let mut reader = crate::nintendo::disc::input::open_disc_input_with_lookahead(path, 1)
        .map_err(|e| anyhow!("rvl info: open input: {}", e))?;
    let container = reader.container_name().to_string();
    let container_details = reader.details();
    let physical_bytes = match reader.physical_size() {
        Some(bytes) => bytes,
        None => std::fs::metadata(path)
            .with_context(|| format!("rvl info: stat {}", path.display()))?
            .len(),
    };

    let disc_header = read_disc_header(&mut reader)?;

    let entries =
        read_partition_table(&mut reader).map_err(|e| anyhow!("partition table: {}", e))?;
    let partitions: Vec<RvlPartitionSummary> = entries
        .iter()
        .map(|e| RvlPartitionSummary {
            offset: e.offset,
            partition_type: e.partition_type,
            group: e.group,
            kind: partition_kind_name(e.partition_type).to_string(),
        })
        .collect();

    let data_partition = entries.iter().find(|e| e.partition_type == 0).copied();
    let (tmd, imet_names, image) = try_read_data_partition_extras(&mut reader, data_partition)
        .unwrap_or_else(|e| {
            log::debug!("rvl info: data partition extras skipped ({})", e);
            (None, None, None)
        });

    let maker_name =
        crate::util::maker_codes::lookup_maker(&disc_header.maker_code).map(|s| s.to_string());

    Ok(RvlInfo {
        physical_bytes,
        container,
        container_details,
        game_id: disc_header.game_id,
        maker_name,
        maker_code: disc_header.maker_code,
        disc_number: disc_header.disc_number,
        disc_version: disc_header.disc_version,
        game_name: disc_header.game_name,
        region: disc_header.region.to_string(),
        partitions,
        tmd,
        imet_names,
        image,
    })
}

struct DiscHeader {
    game_id: String,
    maker_code: String,
    disc_number: u8,
    disc_version: u8,
    game_name: String,
    region: WiiRegion,
}

#[derive(Debug, Clone, Copy)]
enum WiiRegion {
    Japan,
    Usa,
    Pal,
    Korea,
    RegionFree,
    Unknown(u32),
}

impl std::fmt::Display for WiiRegion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Japan => write!(f, "Japan"),
            Self::Usa => write!(f, "USA"),
            Self::Pal => write!(f, "PAL"),
            Self::Korea => write!(f, "Korea"),
            Self::RegionFree => write!(f, "RegionFree"),
            Self::Unknown(n) => write!(f, "Unknown({})", n),
        }
    }
}

/// The Wii disc header title field is 0x40 bytes; 0x60 and 0x61 are the
/// hash and encryption flags, not name bytes.
const WII_TITLE_LEN: usize = 0x40;

fn read_disc_header<R: Read + Seek>(reader: &mut R) -> Result<DiscHeader> {
    let mut id = [0u8; 6];
    reader.seek(SeekFrom::Start(0))?;
    reader.read_exact(&mut id)?;
    let game_id = cstr_ascii(&id);
    let maker_code = String::from_utf8_lossy(&id[4..6]).into_owned();

    reader.seek(SeekFrom::Start(0x06))?;
    let disc_number = reader.read_u8()?;
    let disc_version = reader.read_u8()?;

    reader.seek(SeekFrom::Start(WII_MAGIC_OFFSET as u64))?;
    let magic = reader.read_u32::<BE>()?;
    if magic != WII_MAGIC {
        return Err(anyhow!("rvl info: Wii magic missing (got 0x{:08x})", magic));
    }

    let mut name = [0u8; WII_TITLE_LEN];
    reader.seek(SeekFrom::Start(0x20))?;
    reader.read_exact(&mut name)?;

    reader.seek(SeekFrom::Start(0x4E000))?;
    let region_code = reader.read_u32::<BE>().unwrap_or(0xFFFF_FFFF);
    let region = match region_code {
        0 => WiiRegion::Japan,
        1 => WiiRegion::Usa,
        2 => WiiRegion::Pal,
        3 => WiiRegion::RegionFree,
        4 => WiiRegion::Korea,
        other => WiiRegion::Unknown(other),
    };

    let game_name = match region {
        WiiRegion::Japan => cstr_shift_jis(&name),
        _ => cstr_windows_1252(&name),
    };

    Ok(DiscHeader {
        game_id,
        maker_code,
        disc_number,
        disc_version,
        game_name,
        region,
    })
}

fn partition_kind_name(t: u32) -> &'static str {
    match t {
        0 => "data",
        1 => "update",
        2 => "channel",
        _ => "unknown",
    }
}

fn try_read_data_partition_extras<R: Read + Seek>(
    reader: &mut R,
    data: Option<WiiPartitionEntry>,
) -> Result<(
    Option<RvlTmdInfo>,
    Option<MultilingualString>,
    Option<Image>,
)> {
    let Some(data) = data else {
        return Ok((None, None, None));
    };
    let info = read_partition_info(reader, data.offset, data.group, data.partition_type)
        .map_err(|e| anyhow!("read partition info: {}", e))?;

    let tmd_info = read_tmd_at(reader, data.offset).ok();
    let payload_len = (info.data_size / crate::nintendo::rvl::constants::WII_SECTOR_SIZE as u64)
        .checked_mul(crate::nintendo::rvl::constants::WII_SECTOR_PAYLOAD_SIZE as u64)
        .ok_or_else(|| anyhow!("rvl info: partition payload size overflows"))?;
    let mut payload_reader = PartitionPayloadReader::new(&mut *reader, &info);
    let bnr = read_opening_bnr(&mut payload_reader, payload_len).ok();
    let (imet_names, image) = bnr.as_ref().map(banner_extras).unwrap_or_default();

    Ok((tmd_info, imet_names, image))
}

/// The IMET names and the rendered artwork of a banner.
fn banner_extras(bnr: &OpeningBanner) -> (Option<MultilingualString>, Option<Image>) {
    let imet_names = ImetHeader::parse(&bnr.imet).ok().map(|imet| {
        let entries = imet
            .names
            .into_iter()
            .map(|n| (map_imet_language(n.language), n.name))
            .collect::<Vec<_>>();
        MultilingualString::from_pairs(entries)
    });

    let payloads = bnr
        .members
        .iter()
        .map(|(label, bytes)| (label.as_str(), bytes.as_slice()))
        .collect::<Vec<_>>();
    let image = match extract_icon_payloads(&payloads) {
        Ok(img) => Some(img),
        Err(e) => {
            log::warn!("rvl info: banner image extraction failed: {}", e);
            None
        }
    };
    (imet_names, image)
}

struct OpeningBanner {
    imet: Vec<u8>,
    members: Vec<(String, Vec<u8>)>,
}

fn read_opening_bnr<R: Read + Seek>(reader: &mut R, payload_len: u64) -> Result<OpeningBanner> {
    reader.seek(SeekFrom::Start(0))?;
    let mut boot = [0u8; 0x440];
    reader.read_exact(&mut boot)?;

    let fst_offset_word = u32::from_be_bytes(boot[0x424..0x428].try_into()?) as u64;
    let fst_size_word = u32::from_be_bytes(boot[0x428..0x42C].try_into()?) as u64;
    let fst_offset = fst_offset_word << 2;
    let fst_size = fst_size_word << 2;
    if fst_offset == 0
        || fst_size == 0
        || fst_size > 0x100000
        || extent_end(fst_offset, fst_size, payload_len).is_none()
    {
        return Err(anyhow!("rvl info: implausible FST geometry"));
    }

    reader.seek(SeekFrom::Start(fst_offset))?;
    let mut fst_buf = vec![0u8; usize::try_from(fst_size)?];
    reader.read_exact(&mut fst_buf)?;
    let Some((bnr_off, bnr_size)) = find_file(&fst_buf, "opening.bnr")? else {
        return Err(anyhow!("rvl info: opening.bnr not found in FST"));
    };
    if bnr_size == 0 || extent_end(bnr_off, bnr_size, payload_len).is_none() {
        return Err(anyhow!(
            "rvl info: opening.bnr extent {bnr_off:#x}+{bnr_size:#x} exceeds partition geometry"
        ));
    }
    let imet_size = bnr_size.min((IMET_NAMES_OFFSET + IMET_TOTAL_NAMES_BYTES) as u64);
    reader.seek(SeekFrom::Start(bnr_off))?;
    let mut imet = vec![0; usize::try_from(imet_size)?];
    reader.read_exact(&mut imet)?;

    // IMET names stand on their own; a damaged U8 only costs the artwork.
    let members = read_outer_u8_members(reader, bnr_off, bnr_size).unwrap_or_else(|e| {
        log::warn!("rvl info: banner image extraction failed: {}", e);
        Vec::new()
    });
    Ok(OpeningBanner { imet, members })
}

/// Reads only the outer U8 node/string tables plus the banner.bin and
/// icon.bin payloads, so memory scales with the members used, not the
/// whole opening.bnr.
fn read_outer_u8_members<R: Read + Seek>(
    reader: &mut R,
    bnr_off: u64,
    bnr_size: u64,
) -> Result<Vec<(String, Vec<u8>)>> {
    let u8_offset = locate_outer_u8(reader, bnr_off, bnr_size)?;
    let remaining = bnr_size - u8_offset;
    let u8_start = bnr_off + u8_offset;
    reader.seek(SeekFrom::Start(u8_start))?;
    let mut header = [0u8; 0x20];
    reader.read_exact(&mut header)?;
    let node_offset = u64::from(u32::from_be_bytes(header[4..8].try_into()?));
    if extent_end(node_offset, 12, remaining).is_none() {
        return Err(anyhow!("rvl info: outer U8 root node is out of range"));
    }
    reader.seek(SeekFrom::Start(u8_start + node_offset))?;
    let mut root = [0u8; 12];
    reader.read_exact(&mut root)?;
    let node_bytes = u64::from(u32::from_be_bytes(root[8..12].try_into()?)) * 12;
    let node_table_end = extent_end(node_offset, node_bytes, remaining)
        .ok_or_else(|| anyhow!("rvl info: outer U8 node table is out of range"))?;
    // Node table plus a fixed string-table allowance. The declared
    // fst_size is untrusted and must not size the read.
    let tables_len = node_table_end.saturating_add(1024 * 1024).min(remaining);
    let mut tables = vec![0; usize::try_from(tables_len)?];
    reader.seek(SeekFrom::Start(u8_start))?;
    reader.read_exact(&mut tables)?;
    let outer = U8Archive::parse(&tables)
        .map_err(|e| anyhow!("parse outer U8 at offset 0x{:x}: {}", u8_offset, e))?;

    let mut members = Vec::new();
    for (label, exact, suffix) in [
        ("banner.bin", "meta/banner.bin", "/banner.bin"),
        ("icon.bin", "meta/icon.bin", "/icon.bin"),
    ] {
        // Same precedence as `U8Archive::find`: an exact match whose extent
        // lies outside the banner is skipped in favour of the suffix match.
        let in_banner = |&(start, size): &(usize, usize)| {
            extent_end(start as u64, size as u64, remaining).is_some()
        };
        let suffix_lower = suffix.to_ascii_lowercase();
        let Some((start, size)) = outer.locate(exact).filter(in_banner).or_else(|| {
            outer
                .list_extents()
                .into_iter()
                .map(|(path, start, size)| (path, (start, size)))
                .find(|(path, extent)| {
                    in_banner(extent) && path.to_ascii_lowercase().ends_with(&suffix_lower)
                })
                .map(|(_, extent)| extent)
        }) else {
            continue;
        };
        let (start, size) = (start as u64, size as u64);
        let mut bytes = vec![0; usize::try_from(size)?];
        reader.seek(SeekFrom::Start(u8_start + start))?;
        reader.read_exact(&mut bytes)?;
        members.push((label.to_string(), bytes));
    }
    Ok(members)
}

const U8_MAGIC_BYTES: [u8; 4] = [0x55, 0xAA, 0x38, 0x2D];

/// Other banner tools find the outer U8 at these offsets in opening.bnr:
/// disc opening.bnr puts the U8 at 0x600 (the IMET block is the leading
/// 0x600 bytes including padding), NAND 00000000.app at 0x640; the IMET tag
/// sits 0x40 into its block, so the U8 follows it by 0x5C0 on titles whose
/// padding diverges; finally any 0x20-aligned magic counts.
fn locate_outer_u8<R: Read + Seek>(reader: &mut R, bnr_off: u64, bnr_size: u64) -> Result<u64> {
    for offset in [0x600u64, 0x640, 0x680, 0x500, 0x80, 0x40, 0] {
        if offset + 4 <= bnr_size && read_u8_magic(reader, bnr_off + offset)? {
            return Ok(offset);
        }
    }
    if let Some(imet_at) = scan_banner(reader, bnr_off, bnr_size, 1, b"IMET")? {
        let candidate = imet_at + 0x5C0;
        if candidate + 4 <= bnr_size && read_u8_magic(reader, bnr_off + candidate)? {
            return Ok(candidate);
        }
    }
    scan_banner(reader, bnr_off, bnr_size, 0x20, &U8_MAGIC_BYTES)?
        .ok_or_else(|| anyhow!("rvl info: U8 archive magic not found in opening.bnr"))
}

fn read_u8_magic<R: Read + Seek>(reader: &mut R, offset: u64) -> Result<bool> {
    reader.seek(SeekFrom::Start(offset))?;
    let mut magic = [0; 4];
    reader.read_exact(&mut magic)?;
    Ok(magic == U8_MAGIC_BYTES)
}

/// First `step`-aligned offset within the banner whose four bytes equal
/// `needle`, scanning through a fixed 64 KiB window.
fn scan_banner<R: Read + Seek>(
    reader: &mut R,
    bnr_off: u64,
    bnr_size: u64,
    step: u64,
    needle: &[u8; 4],
) -> Result<Option<u64>> {
    const WINDOW: usize = 64 * 1024;
    let mut buffer = vec![0u8; WINDOW];
    let mut offset = 0u64;
    let mut carried = 0usize;
    while offset + (carried as u64) < bnr_size {
        let count = ((bnr_size - offset - carried as u64).min((WINDOW - carried) as u64)) as usize;
        reader.seek(SeekFrom::Start(bnr_off + offset + carried as u64))?;
        reader.read_exact(&mut buffer[carried..carried + count])?;
        let filled = carried + count;
        let hit = buffer[..filled]
            .windows(4)
            .enumerate()
            .find(|(i, window)| (offset + *i as u64).is_multiple_of(step) && *window == needle);
        if let Some((i, _)) = hit {
            return Ok(Some(offset + i as u64));
        }
        // Keep the last three bytes so a needle straddling windows is found.
        let keep = filled.min(3);
        buffer.copy_within(filled - keep..filled, 0);
        offset += (filled - keep) as u64;
        carried = keep;
    }
    Ok(None)
}

fn read_tmd_at<R: Read + Seek>(reader: &mut R, partition_offset: u64) -> Result<RvlTmdInfo> {
    reader.seek(SeekFrom::Start(
        partition_offset + WII_PARTITION_HEADER_TMD_SIZE_OFFSET as u64,
    ))?;
    let tmd_size_word = reader.read_u32::<BE>()? as u64;
    let tmd_offset_word = reader.read_u32::<BE>()? as u64;
    let tmd_offset = tmd_offset_word << 2;

    if tmd_size_word == 0 || tmd_size_word > 0x100000 {
        return Err(anyhow!("implausible TMD size: {}", tmd_size_word));
    }

    let mut buf = vec![0u8; tmd_size_word as usize];
    reader.seek(SeekFrom::Start(partition_offset + tmd_offset))?;
    reader.read_exact(&mut buf)?;

    let tmd = WiiTmd::parse(&buf)?;
    Ok(RvlTmdInfo {
        title_id: tmd.title_id,
        title_id_hex: format!("{:016X}", tmd.title_id),
        title_version: tmd.title_version,
        system_version: tmd.system_version,
        ios_slot: tmd.ios_slot(),
        region_name: tmd.region_name().to_string(),
        content_count: tmd.content_count,
        access_rights: tmd.access_rights,
    })
}

fn extract_icon_payloads(raw_payloads: &[(&str, &[u8])]) -> Result<Image> {
    if raw_payloads.is_empty() {
        return Err(anyhow!(
            "rvl info: neither banner.bin nor icon.bin found in opening.bnr U8"
        ));
    }

    // banner.bin is tried before icon.bin, decompressing each payload lazily
    // so a payload that never gets used is never decompressed.
    for &(label, raw) in raw_payloads {
        let payload = match unwrap_disc_banner_payload(raw) {
            Ok(payload) => payload,
            Err(e) => {
                log::debug!("rvl info: unwrap {} container failed: {}", label, e);
                continue;
            }
        };
        let inner = match U8Archive::parse(&payload) {
            Ok(inner) => inner,
            Err(e) => {
                log::debug!("rvl info: parse inner {} U8 failed: {}", label, e);
                continue;
            }
        };
        match banner::render_banner(&inner) {
            Ok((rgba, w, h)) => {
                if rgba.iter().skip(3).step_by(4).any(|&alpha| alpha != 0) {
                    return Ok(Image::new(encode_png(&rgba, w, h)?, w, h));
                }
                log::debug!(
                    "rvl info: {} layout rendered a fully transparent image, skipping",
                    label
                );
            }
            Err(e) => log::debug!("rvl info: {} layout render failed: {}", label, e),
        }
    }

    // No layout rendered anything visible; fall back to picking a single
    // texture, trying every payload before giving up.
    for &(label, raw) in raw_payloads {
        let payload = match unwrap_disc_banner_payload(raw) {
            Ok(payload) => payload,
            Err(_) => continue,
        };
        let inner = match U8Archive::parse(&payload) {
            Ok(inner) => inner,
            Err(_) => continue,
        };
        let Some(tpl_bytes) =
            select_banner_tpl(&inner).or_else(|| inner.find_path_ending_with(".tpl"))
        else {
            continue;
        };
        match decode_tpl(tpl_bytes) {
            Ok((rgba, w, h)) => return Ok(Image::new(encode_png(&rgba, w, h)?, w, h)),
            Err(e) => log::debug!("rvl info: {} tpl decode failed: {}", label, e),
        }
    }

    Err(anyhow!(
        "rvl info: no renderable .tpl found in banner.bin or icon.bin"
    ))
}

/// Last-resort pick when no layout renders: choose one texture out of the many
/// TPLs a real opening.bnr carries.
///
/// The banner is usually the game's title art, whose filename carries "title"
/// or "logo" (the sibling textures are small UI chrome, or oversized
/// decorative overlays like a full-screen cloud that a naive largest-area pick
/// would wrongly select). The largest title or logo texture that decodes is
/// chosen, falling back to the largest decodable texture of any name.
fn select_banner_tpl<'a>(inner: &U8Archive<'a>) -> Option<&'a [u8]> {
    let candidates: Vec<(String, u64, &'a [u8])> = inner
        .list_paths()
        .into_iter()
        .filter(|(path, _)| path.to_ascii_lowercase().ends_with(".tpl"))
        .filter_map(|(path, bytes)| {
            let header = parse_tpl_header(bytes).ok()?;
            if !is_decodable_tpl_format(header.format) {
                return None;
            }
            let area = header.width as u64 * header.height as u64;
            Some((path.to_ascii_lowercase(), area, bytes))
        })
        .collect();

    let largest_named = candidates
        .iter()
        .filter(|(name, _, _)| name.contains("title") || name.contains("logo"))
        .max_by_key(|(_, area, _)| *area);

    largest_named
        .or_else(|| candidates.iter().max_by_key(|(_, area, _)| *area))
        .map(|(_, _, bytes)| *bytes)
}

fn is_decodable_tpl_format(format: u32) -> bool {
    matches!(format, 0 | 5 | 6 | 14)
}

/// Strip the optional `"LZ77"`-magic LZSS wrapper from a disc
/// opening.bnr inner `.bin` file. Pass-through for the IMD5 form so
/// the same path also handles channel-style banners (the IMD5 prefix
/// gets dropped and processing falls through to the LZSS magic test).
fn unwrap_disc_banner_payload(bytes: &[u8]) -> Result<Vec<u8>> {
    let stripped = strip_imd5(bytes);
    maybe_decompress_lz77_ascii(stripped)
}

struct TplImageHeader {
    width: u32,
    height: u32,
    format: u32,
    data_offset: usize,
}

fn parse_tpl_header(tpl: &[u8]) -> Result<TplImageHeader> {
    use byteorder::ReadBytesExt;
    use std::io::Cursor;

    if tpl.len() < 0x10 {
        return Err(anyhow!("TPL too small"));
    }
    let mut cur = Cursor::new(tpl);
    let _magic = cur.read_u32::<BE_>()?;
    let _texture_count = cur.read_u32::<BE_>()?;
    let image_table_offset = cur.read_u32::<BE_>()? as usize;
    if image_table_offset + 8 > tpl.len() {
        return Err(anyhow!("TPL image table past end"));
    }
    let image_header_offset = u32::from_be_bytes(
        tpl[image_table_offset..image_table_offset + 4]
            .try_into()
            .map_err(|_| anyhow!("read image_header_offset"))?,
    ) as usize;
    if image_header_offset + 0x10 > tpl.len() {
        return Err(anyhow!("TPL image header past end"));
    }
    let height = u16::from_be_bytes(
        tpl[image_header_offset..image_header_offset + 2]
            .try_into()
            .expect("image_header_offset + 0x10 <= tpl.len() checked above"),
    ) as u32;
    let width = u16::from_be_bytes(
        tpl[image_header_offset + 2..image_header_offset + 4]
            .try_into()
            .expect("image_header_offset + 0x10 <= tpl.len() checked above"),
    ) as u32;
    let format = u32::from_be_bytes(
        tpl[image_header_offset + 4..image_header_offset + 8]
            .try_into()
            .expect("image_header_offset + 0x10 <= tpl.len() checked above"),
    );
    let data_offset = u32::from_be_bytes(
        tpl[image_header_offset + 8..image_header_offset + 12]
            .try_into()
            .expect("image_header_offset + 0x10 <= tpl.len() checked above"),
    ) as usize;

    Ok(TplImageHeader {
        width,
        height,
        format,
        data_offset,
    })
}

fn decode_tpl(tpl: &[u8]) -> Result<(Vec<u8>, u32, u32)> {
    let TplImageHeader {
        width,
        height,
        format,
        data_offset,
    } = parse_tpl_header(tpl)?;

    let rgba = match format {
        0 => {
            let padded_w = width.next_multiple_of(8) as usize;
            let padded_h = height.next_multiple_of(8) as usize;
            let size = padded_w * padded_h / 2;
            if data_offset + size > tpl.len() {
                return Err(anyhow!("TPL I4 data past end of buffer"));
            }
            decode_i4_tiled(&tpl[data_offset..data_offset + size], width, height)?
        }
        5 => {
            let size = (width as usize) * (height as usize) * 2;
            if data_offset + size > tpl.len() {
                return Err(anyhow!("TPL RGB5A3 data past end of buffer"));
            }
            decode_rgb5a3_tiled(&tpl[data_offset..data_offset + size], width, height)?
        }
        6 => {
            let size = (width as usize) * (height as usize) * 4;
            if data_offset + size > tpl.len() {
                return Err(anyhow!("TPL RGBA32 data past end of buffer"));
            }
            decode_rgba32_tiled(&tpl[data_offset..data_offset + size], width, height)?
        }
        14 => {
            let padded_w = width.next_multiple_of(8) as usize;
            let padded_h = height.next_multiple_of(8) as usize;
            let size = padded_w * padded_h / 2;
            if data_offset + size > tpl.len() {
                return Err(anyhow!("TPL CMPR data past end of buffer"));
            }
            decode_cmpr_tiled(&tpl[data_offset..data_offset + size], width, height)?
        }
        other => {
            return Err(anyhow!(
                "unsupported TPL pixel format {} (supports 0=I4, 5=RGB5A3, 6=RGBA32, 14=CMPR)",
                other
            ));
        }
    };
    Ok((rgba, width, height))
}

fn map_imet_language(
    lang: crate::nintendo::rvl::models::imet::ImetLanguage,
) -> crate::info::LanguageCode {
    use crate::info::LanguageCode;
    use crate::nintendo::rvl::models::imet::ImetLanguage;
    match lang {
        ImetLanguage::Japanese => LanguageCode::Japanese,
        ImetLanguage::English => LanguageCode::English,
        ImetLanguage::German => LanguageCode::German,
        ImetLanguage::French => LanguageCode::French,
        ImetLanguage::Spanish => LanguageCode::Spanish,
        ImetLanguage::Italian => LanguageCode::Italian,
        ImetLanguage::Dutch => LanguageCode::Dutch,
    }
}

#[cfg(test)]
mod banner_tests {
    use super::*;
    use crate::nintendo::rvl::banner::test_fixtures::{
        MaterialSpec, PaneSpec, build_brlyt, build_solid_tpl,
    };
    use crate::nintendo::rvl::test_fixtures::build_u8_archive;

    fn write_be_u32(buf: &mut [u8], v: u32) {
        buf[..4].copy_from_slice(&v.to_be_bytes());
    }

    fn build_test_tpl(width: u32, height: u32) -> (Vec<u8>, [u8; 4]) {
        const TPL_MAGIC: [u8; 4] = [0x00, 0x20, 0xAF, 0x30];
        let pixel_bytes = (width * height * 2) as usize;

        let tpl_header_off = 0usize;
        let imgtab_off = 0x0C;
        let img_header_off = 0x14;
        let data_off = 0x40;

        let mut tpl = vec![0u8; data_off + pixel_bytes];
        tpl[tpl_header_off..tpl_header_off + 4].copy_from_slice(&TPL_MAGIC);
        write_be_u32(&mut tpl[tpl_header_off + 4..], 1);
        write_be_u32(&mut tpl[tpl_header_off + 8..], imgtab_off as u32);

        write_be_u32(&mut tpl[imgtab_off..], img_header_off as u32);

        tpl[img_header_off..img_header_off + 2].copy_from_slice(&(height as u16).to_be_bytes());
        tpl[img_header_off + 2..img_header_off + 4].copy_from_slice(&(width as u16).to_be_bytes());
        write_be_u32(&mut tpl[img_header_off + 4..], 5);
        write_be_u32(&mut tpl[img_header_off + 8..], data_off as u32);

        // 0xFC00 = RGB5A3 opaque red (high bit + 0b11111 in the R5 field).
        let red_word = 0xFC00u16.to_be_bytes();
        for i in 0..(width * height) as usize {
            tpl[data_off + i * 2..data_off + i * 2 + 2].copy_from_slice(&red_word);
        }
        (tpl, [0xFF, 0, 0, 0xFF])
    }

    fn build_test_tpl_i4(width: u32, height: u32) -> Vec<u8> {
        const TPL_MAGIC: [u8; 4] = [0x00, 0x20, 0xAF, 0x30];
        let pixel_bytes = (width.next_multiple_of(8) * height.next_multiple_of(8) / 2) as usize;

        let imgtab_off = 0x0Cusize;
        let img_header_off = 0x14usize;
        let data_off = 0x40usize;

        let mut tpl = vec![0u8; data_off + pixel_bytes];
        tpl[0..4].copy_from_slice(&TPL_MAGIC);
        write_be_u32(&mut tpl[4..], 1);
        write_be_u32(&mut tpl[8..], imgtab_off as u32);

        write_be_u32(&mut tpl[imgtab_off..], img_header_off as u32);

        tpl[img_header_off..img_header_off + 2].copy_from_slice(&(height as u16).to_be_bytes());
        tpl[img_header_off + 2..img_header_off + 4].copy_from_slice(&(width as u16).to_be_bytes());
        write_be_u32(&mut tpl[img_header_off + 4..], 0);
        write_be_u32(&mut tpl[img_header_off + 8..], data_off as u32);

        for b in tpl[data_off..].iter_mut() {
            *b = 0xFF;
        }
        tpl
    }

    #[test]
    fn decode_tpl_i4_yields_white_opaque_pixels() {
        let tpl = build_test_tpl_i4(192, 64);
        let (rgba, width, height) = decode_tpl(&tpl).expect("I4 TPL must decode");
        assert_eq!(width, 192);
        assert_eq!(height, 64);
        assert_eq!(rgba.len(), (192 * 64 * 4) as usize);
        assert!(
            rgba.iter().all(|&b| b == 0xFF),
            "all-0xFF I4 data must decode to opaque white"
        );
    }

    #[test]
    fn decode_tpl_i4_handles_non_multiple_of_8_dimensions() {
        // PokePark 2 (S2LP01) banner is 220x22, neither axis a multiple of 8.
        let tpl = build_test_tpl_i4(220, 22);
        let (rgba, width, height) = decode_tpl(&tpl).expect("non-mult-of-8 I4 TPL must decode");
        assert_eq!(width, 220);
        assert_eq!(height, 22);
        assert_eq!(rgba.len(), (220 * 22 * 4) as usize);
        assert!(rgba.iter().all(|&b| b == 0xFF));
    }

    fn extract_icon_image(bnr: &[u8]) -> Result<Image> {
        let mut reader = std::io::Cursor::new(bnr);
        let members = read_outer_u8_members(&mut reader, 0, bnr.len() as u64)?;
        let payloads = members
            .iter()
            .map(|(label, bytes)| (label.as_str(), bytes.as_slice()))
            .collect::<Vec<_>>();
        extract_icon_payloads(&payloads)
    }

    fn build_synthetic_opening_bnr() -> Vec<u8> {
        let (tpl, _) = build_test_tpl(192, 64);
        let inner_u8 = build_u8_archive(&[("arc/timg/banner.tpl", tpl)]);
        let outer_u8 = build_u8_archive(&[("meta/banner.bin", inner_u8)]);

        let mut bnr = vec![0u8; 0x640];
        // Plant a fake "IMET" tag so the IMET fallback
        // doesn't accidentally help us reach the right answer.
        bnr[0x40..0x44].copy_from_slice(b"IMET");
        bnr.extend_from_slice(&outer_u8);
        bnr
    }

    #[test]
    fn extracts_192x64_banner_from_synthetic_opening_bnr() {
        let bnr = build_synthetic_opening_bnr();
        let image = extract_icon_image(&bnr).expect("banner extraction must succeed");
        assert_eq!(image.width, 192, "expected 192-wide banner");
        assert_eq!(image.height, 64, "expected 64-tall banner");
        assert!(!image.png_bytes.is_empty(), "PNG bytes should be non-empty");
        assert_eq!(&image.png_bytes[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    }

    #[test]
    fn extracts_artwork_from_large_opening_bnr_without_reading_padding() {
        let mut bnr = build_synthetic_opening_bnr();
        bnr.resize(16 * 1024 * 1024 + 1, 0);
        let image = extract_icon_image(&bnr).expect("large banner artwork must render");
        assert_eq!((image.width, image.height), (192, 64));
    }

    fn build_synthetic_opening_bnr_multi_tpl() -> Vec<u8> {
        let button = build_test_tpl_i4(8, 8);
        let (banner, _) = build_test_tpl(192, 64);
        // The small button TPL is planted first so a first-match selector
        // would wrongly pick it over the real 192x64 banner.
        let inner_u8 = build_u8_archive(&[
            ("arc/timg/aaa_button.tpl", button),
            ("arc/timg/zzz_banner.tpl", banner),
        ]);
        let outer_u8 = build_u8_archive(&[("meta/banner.bin", inner_u8)]);

        let mut bnr = vec![0u8; 0x640];
        bnr[0x40..0x44].copy_from_slice(b"IMET");
        bnr.extend_from_slice(&outer_u8);
        bnr
    }

    #[test]
    fn selects_largest_tpl_over_first_timg_entry() {
        let bnr = build_synthetic_opening_bnr_multi_tpl();
        let image = extract_icon_image(&bnr).expect("banner extraction must succeed");
        assert_eq!(image.width, 192, "must select the 192x64 banner texture");
        assert_eq!(image.height, 64, "must select the 192x64 banner texture");
    }

    #[test]
    fn renders_the_layout_instead_of_picking_a_texture() {
        // The layout's 96x48 canvas differs from the 192x64 texture the
        // heuristic would have picked, so the dimensions say which path ran.
        let brlyt = build_brlyt(
            96.0,
            48.0,
            &["tex.tpl"],
            &[MaterialSpec::default()],
            &[PaneSpec::picture("pic")],
        );
        let (banner_tpl, _) = build_test_tpl(192, 64);
        let inner_u8 = build_u8_archive(&[
            ("arc/blyt/banner.brlyt", brlyt),
            ("arc/timg/tex.tpl", build_solid_tpl(0xFC00)),
            ("arc/timg/zzz_title.tpl", banner_tpl),
        ]);
        let outer_u8 = build_u8_archive(&[("meta/banner.bin", inner_u8)]);
        let mut bnr = vec![0u8; 0x640];
        bnr[0x40..0x44].copy_from_slice(b"IMET");
        bnr.extend_from_slice(&outer_u8);

        let image = extract_icon_image(&bnr).expect("banner extraction must succeed");
        assert_eq!((image.width, image.height), (96, 48));
    }
}

#[cfg(test)]
mod container_tests {
    use super::*;
    #[cfg(feature = "embedded-keys")]
    use crate::nintendo::disc::wia::test_fixtures::make_wia;
    #[cfg(feature = "embedded-keys")]
    use crate::nintendo::rvl::test_fixtures::make_fake_wii_iso_with_partition;

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn info_reports_container() {
        let dir = tempfile::tempdir().unwrap();
        let original = make_fake_wii_iso_with_partition(2);

        let iso = dir.path().join("game.iso");
        std::fs::write(&iso, &original).unwrap();
        assert_eq!(read_info(&iso).unwrap().container, "ISO");

        let wia = dir.path().join("game.wia");
        std::fs::write(&wia, make_wia(&original, 3, 0x20_0000)).unwrap();
        assert_eq!(read_info(&wia).unwrap().container, "WIA");
    }

    #[test]
    fn tmd_title_id_hex_matches_u64_id() {
        const ID: u64 = 0x01AB_CDEF_0123_4801;
        let tmd = RvlTmdInfo {
            title_id: ID,
            title_id_hex: format!("{:016X}", ID),
            title_version: 0,
            system_version: 0,
            ios_slot: None,
            region_name: "USA".to_string(),
            content_count: 0,
            access_rights: 0,
        };
        assert_eq!(tmd.title_id_hex, "01ABCDEF01234801");
    }
}

#[cfg(test)]
mod split_wbfs_tests {
    use super::*;
    use crate::info::{InfoOptions, InfoResult};
    use crate::nintendo::disc::rvz::decompress::sink::{DiscSink, WbfsSink};
    use crate::nintendo::disc::wbfs::DiscUsage;

    #[test]
    fn a_split_wbfs_part_reads_its_set_and_counts_every_part() {
        let mut disc = vec![0u8; 0x50000];
        disc[..6].copy_from_slice(b"RTST01");
        disc[WII_MAGIC_OFFSET..WII_MAGIC_OFFSET + 4].copy_from_slice(&WII_MAGIC.to_be_bytes());
        let mut usage = DiscUsage::new(disc.len() as u64);
        usage.mark_all();

        let dir = tempfile::tempdir().unwrap();
        let whole = dir.path().join("whole.wbfs");
        let mut sink = WbfsSink::create(
            File::create(&whole).unwrap(),
            &usage,
            disc.len() as u64,
            9,
            21,
        )
        .unwrap();
        sink.write_at(0, &disc).unwrap();
        sink.finish().unwrap();
        let bytes = std::fs::read(&whole).unwrap();
        let names = ["game.wbfs", "game.wbf1", "game.wbf2"];
        for (name, part) in names.iter().zip(bytes.chunks(bytes.len().div_ceil(3))) {
            std::fs::write(dir.path().join(name), part).unwrap();
        }

        let part = dir.path().join("game.wbf1");
        let InfoResult::Rvl(info) = crate::info::read_info(&part, &InfoOptions::default()).unwrap()
        else {
            panic!("a split WBFS part reads as a Wii disc");
        };
        assert_eq!(info.game_id, "RTST01");
        assert_eq!(info.container, "WBFS");
        assert_eq!(info.physical_bytes, bytes.len() as u64);
        let details = info.container_details.unwrap();
        assert_eq!(details.block_size, Some(1 << 21));
        assert_eq!(details.part_count, Some(3));
        assert_eq!(
            read_info(&dir.path().join("game.wbfs"))
                .unwrap()
                .physical_bytes,
            bytes.len() as u64
        );

        std::fs::remove_file(dir.path().join("game.wbfs")).unwrap();
        let err = read_info(&part).unwrap_err().to_string();
        assert!(
            err.contains("game.wbfs") && err.contains("missing"),
            "{err}"
        );
    }
}

#[cfg(test)]
mod header_tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn disc_header_decodes_title_by_region() {
        // Shift-JIS for "くるりん".
        const TITLE: [u8; 8] = [0x82, 0xAD, 0x82, 0xE9, 0x82, 0xE8, 0x82, 0xF1];

        let build = |region: u32| {
            let mut buf = vec![0u8; 0x4E004];
            buf[WII_MAGIC_OFFSET..WII_MAGIC_OFFSET + 4].copy_from_slice(&WII_MAGIC.to_be_bytes());
            buf[0x20..0x20 + TITLE.len()].copy_from_slice(&TITLE);
            buf[0x4E000..].copy_from_slice(&region.to_be_bytes());
            buf
        };

        let header = read_disc_header(&mut Cursor::new(build(0))).expect("header must parse");
        assert!(matches!(header.region, WiiRegion::Japan));
        assert_eq!(header.game_name, "くるりん");

        let header = read_disc_header(&mut Cursor::new(build(1))).expect("header must parse");
        assert!(matches!(header.region, WiiRegion::Usa));
        assert_eq!(
            header.game_name,
            "\u{201A}\u{AD}\u{201A}\u{E9}\u{201A}\u{E8}\u{201A}\u{F1}"
        );
    }
}

#[cfg(test)]
mod wad_tests {
    use super::*;

    const TID: u64 = 0x0001_0001_5241_4241;

    /// A channel's content 0: 0x40 bytes, the IMET block naming the channel
    /// in English, then the U8 holding its icon.
    #[cfg(feature = "embedded-keys")]
    fn channel_banner() -> Vec<u8> {
        use crate::nintendo::rvl::banner::test_fixtures::build_solid_tpl;
        use crate::nintendo::rvl::models::imet::IMET_NAME_BYTES;
        use crate::nintendo::rvl::test_fixtures::build_u8_archive;

        let mut banner = vec![0u8; 0x640];
        banner[0x80..0x84].copy_from_slice(&IMET_MAGIC);
        let english = 0x40 + IMET_NAMES_OFFSET + IMET_NAME_BYTES;
        for (i, unit) in "Test Channel".encode_utf16().enumerate() {
            banner[english + 2 * i..english + 2 * i + 2].copy_from_slice(&unit.to_be_bytes());
        }
        let icon = build_u8_archive(&[("arc/timg/icon.tpl", build_solid_tpl(0xFC00))]);
        banner.extend(build_u8_archive(&[("meta/icon.bin", icon)]));
        banner
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn a_wad_and_its_cdn_folder_read_the_same_title() {
        use crate::nintendo::rvl::test_fixtures::{WiiTicketMode, write_wii_cdn_title_with};
        use crate::util::{CancelToken, NoProgress};

        for (mode, key_index) in [
            (WiiTicketMode::Ticket, Some(0)),
            (WiiTicketMode::NoTicketDerivedKey, None),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let folder = dir.path().join("title");
            let title = write_wii_cdn_title_with(&folder, TID, mode, Some(&channel_banner()));
            let wad = dir.path().join("title.wad");
            crate::nintendo::rvl::wad::cdn_to_wad(
                &folder,
                &wad,
                false,
                &NoProgress,
                &CancelToken::new(),
            )
            .unwrap();

            let from_cdn = read_wad_info(&folder).unwrap();
            let from_wad = read_wad_info(&wad).unwrap();
            for info in [&from_cdn, &from_wad] {
                assert_eq!(info.title_id, "0001000152414241");
                assert_eq!(info.title_version, title.version);
                assert_eq!(info.ios_slot, Some(35));
                assert_eq!(info.region, "USA");
                assert_eq!(info.contents.len(), 3);
                assert_eq!(
                    info.imet_names.as_ref().and_then(|names| names.primary()),
                    Some("Test Channel")
                );
                assert!(info.image.is_some());
                assert_eq!(info.missing_key, None);
            }
            assert_eq!(from_cdn.container, "CDN");
            assert_eq!(from_cdn.common_key_index, key_index);
            // The written WAD always carries a ticket, fakesigned without a cetk.
            assert_eq!(from_wad.container, "WAD");
            assert_eq!(from_wad.common_key_index, Some(0));
            assert_eq!(
                from_wad.physical_bytes,
                std::fs::metadata(&wad).unwrap().len()
            );
        }
    }

    #[test]
    fn a_wad_header_listing_an_oversized_tmd_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.wad");
        let mut header = vec![0u8; 0x40];
        header[..4].copy_from_slice(&0x20u32.to_be_bytes());
        header[0x10..0x14].copy_from_slice(&0x2A4u32.to_be_bytes());
        header[0x14..0x18].copy_from_slice(&u32::MAX.to_be_bytes());
        std::fs::write(&path, header).unwrap();
        let err = read_wad_info(&path).unwrap_err();
        assert!(format!("{err:#}").contains("is not a Wii WAD"), "{err:#}");
    }

    #[cfg(not(feature = "embedded-keys"))]
    #[test]
    fn a_cdn_title_without_keys_shows_its_tmd_and_names_the_missing_key() {
        use crate::nintendo::rvl::constants::{WII_TICKET_SIZE, WII_TICKET_TITLE_ID_OFFSET};

        let dir = tempfile::tempdir().unwrap();
        let mut tmd = vec![0u8; 0x1E4 + 0x24];
        tmd[..4].copy_from_slice(&0x0001_0001u32.to_be_bytes());
        tmd[0x18C..0x194].copy_from_slice(&TID.to_be_bytes());
        tmd[0x1DC..0x1DE].copy_from_slice(&7u16.to_be_bytes());
        tmd[0x1DE..0x1E0].copy_from_slice(&1u16.to_be_bytes());
        tmd[0x1EC..0x1F4].copy_from_slice(&16u64.to_be_bytes());
        std::fs::write(dir.path().join("tmd"), &tmd).unwrap();
        let mut cetk = vec![0u8; WII_TICKET_SIZE];
        cetk[..4].copy_from_slice(&0x0001_0001u32.to_be_bytes());
        cetk[WII_TICKET_TITLE_ID_OFFSET..WII_TICKET_TITLE_ID_OFFSET + 8]
            .copy_from_slice(&TID.to_be_bytes());
        std::fs::write(dir.path().join("cetk"), &cetk).unwrap();
        std::fs::write(dir.path().join("00000000"), [0u8; 16]).unwrap();

        let info = read_wad_info(dir.path()).unwrap();
        assert_eq!(info.title_id, "0001000152414241");
        assert_eq!(info.title_version, 7);
        assert_eq!(info.contents.len(), 1);
        assert_eq!(info.missing_key.as_deref(), Some("wii_common_key"));
        assert!(info.imet_names.is_none());

        std::fs::remove_file(dir.path().join("cetk")).unwrap();
        let info = read_wad_info(dir.path()).unwrap();
        assert_eq!(info.common_key_index, None);
        assert_eq!(
            info.missing_key.as_deref(),
            Some("wiiu_title_key_secret, wiiu_title_key_password")
        );
    }

    /// An archived title stages no more of content 0 than the banner read
    /// opens, and reads the same banner as its folder.
    #[cfg(feature = "embedded-keys")]
    #[test]
    fn info_stages_at_most_the_banner_bytes_of_wii_content_0() {
        use crate::nintendo::rvl::test_fixtures::{WiiTicketMode, write_wii_cdn_title_with};
        use crate::util::CancelToken;

        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("title");
        write_wii_cdn_title_with(&folder, TID, WiiTicketMode::Ticket, Some(&channel_banner()));
        // Trailing zeros past the size the TMD gives, as a padded dump has.
        let content0 = std::fs::OpenOptions::new()
            .write(true)
            .open(folder.join("00000000"))
            .unwrap();
        content0
            .set_len(content0.metadata().unwrap().len() + MAX_BANNER_CONTENT)
            .unwrap();
        let zip_path = dir.path().join("title.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        for entry in std::fs::read_dir(&folder).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            zip.start_file(
                format!("Title/{name}"),
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            std::io::copy(&mut std::fs::File::open(entry.path()).unwrap(), &mut zip).unwrap();
        }
        zip.finish().unwrap();

        let (staged, _) =
            crate::nintendo::cdn::stage_title_for_info(&zip_path, &CancelToken::new())
                .unwrap()
                .unwrap();
        assert_eq!(
            std::fs::metadata(staged.path().join("00000000"))
                .unwrap()
                .len(),
            MAX_BANNER_CONTENT
        );
        let from_folder = read_wad_info(&folder).unwrap();
        let from_staged = read_wad_info(staged.path()).unwrap();
        assert_eq!(
            from_staged
                .imet_names
                .as_ref()
                .and_then(|names| names.primary()),
            Some("Test Channel")
        );
        assert_eq!(
            serde_json::to_value((&from_staged.imet_names, &from_staged.image)).unwrap(),
            serde_json::to_value((&from_folder.imet_names, &from_folder.image)).unwrap()
        );
    }
}
