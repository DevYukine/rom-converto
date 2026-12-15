//! `info` extractor for Nintendo Switch containers.
//!
//! This file owns the keyless path: container kind, file listing,
//! ticket summaries, XCI partition layout. Later tasks layer the
//! key-protected pieces (CNMT, NACP, icon) onto [`NxFullInfo`] when a
//! `prod.keys` file resolves; if it does not, this module still returns
//! useful data so the user knows what is in the file.

use crate::info::Image;
use crate::nintendo::nx::constants::{NCA_HEADER_SIZE, NCA_PREFIX_SIZE};
use crate::nintendo::nx::container::{
    ContainerEntry, ContainerKind, ContainerListing, list_container, read_xci_hfs0_offset,
    xci_root_partitions,
};
use crate::nintendo::nx::error::NxResult;
use crate::nintendo::nx::keys::{KeySet, load_keyset, switch_keys};
use crate::nintendo::nx::meta;
use crate::nintendo::nx::models::cnmt::{
    CNMT_CONTENT_TYPE_CONTROL, CNMT_TYPE_ADD_ON_CONTENT, CNMT_TYPE_APPLICATION, CNMT_TYPE_DELTA,
    CNMT_TYPE_PATCH, CNMT_TYPE_SYSTEM_DATA, CNMT_TYPE_SYSTEM_PROGRAM, CNMT_TYPE_SYSTEM_UPDATE,
    Cnmt,
};
use crate::nintendo::nx::models::hfs0::Hfs0;
use crate::nintendo::nx::models::nacp::{Nacp, NacpLanguage};
use crate::nintendo::nx::models::nca::CONTENT_TYPE_CONTROL;
use crate::nintendo::nx::models::ticket::Ticket;
use crate::nintendo::nx::models::xci::MEDIA_UNIT;
use crate::nintendo::nx::ncz::header::read_layout;
use crate::nintendo::nx::romfs::RomfsReader;
use crate::nintendo::nx::walker::{NcaWalker, is_plaintext_header};
use crate::util::aes::aes128_cbc_decrypt_nopad;
use crate::util::pread::file_read_exact_at;
use anyhow::{Context, Result};
use byteorder::{ByteOrder, LE};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Switch-side payload for [`crate::info::InfoResult::Nx`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct NxInfo {
    pub container_kind: NxContainerKind,
    pub is_compressed: bool,
    pub distribution: NxDistribution,
    pub structure: NxStructure,
    pub physical_bytes: u64,
    pub files: Vec<ContainerFileSummary>,
    pub nca_names: Vec<String>,
    pub cnmt_nca_names: Vec<String>,
    pub tickets: Vec<TicketSummary>,
    /// True when every game NCA in the container carries a plaintext
    /// header, so the contents can be read without keys. An XCI's
    /// `update` partition is not counted: `nx decrypt` may leave its
    /// firmware NCAs encrypted. Compressed containers always report
    /// false; NCZ payloads keep their NCA encryption on decompress.
    #[serde(default)]
    pub is_decrypted: bool,
    /// Present for XCI / XCZ inputs only.
    pub xci_partitions: Option<Vec<XciPartitionSummary>>,
    /// Filled by later tasks when prod.keys resolves.
    pub full: Option<NxFullInfo>,
    /// Every NCZ entry, read from its NCZ headers alone.
    #[serde(default)]
    pub ncz_files: Vec<NczFileSummary>,
    /// Container bytes as a percentage of the container with every NCZ
    /// expanded; `None` without NCZ entries.
    #[serde(default)]
    pub compression_ratio: Option<f64>,
    /// Gamecard header of an XCI or XCZ.
    #[serde(default)]
    pub xci_header: Option<XciHeaderSummary>,
}

/// Plaintext fields of an XCI gamecard header plus its CardInfo block.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct XciHeaderSummary {
    /// Card capacity such as `4 GB`, or the `RomSize` byte in hex.
    pub card_size: String,
    pub header_version: u8,
    pub flags: u8,
    /// Names of the known `flags` bits that are set.
    pub flag_names: Vec<String>,
    pub kek_index: u8,
    pub title_key_dec_index: u8,
    /// The package ID, a little-endian u64, as 16 hex digits.
    pub package_id: String,
    /// Byte offset of the ROM area.
    pub rom_area_start: u64,
    /// Byte offset where the valid data ends.
    pub valid_data_end: u64,
    /// Byte offset of the limited area.
    pub lim_area: u64,
    pub sel_sec: u32,
    /// Decrypted CardInfo, when `xci_header_key` is in `prod.keys`.
    pub card_info: Option<XciCardInfo>,
    /// Why `card_info` is missing.
    pub card_info_note: Option<String>,
}

/// The CardInfo block of an XCI gamecard header.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct XciCardInfo {
    /// Gamecard firmware version the card asks for.
    pub fw_version: u64,
    /// `25 MHz`, `50 MHz`, or the `AccCtrl1` value in hex.
    pub bus_speed: String,
    pub fw_mode: u32,
    /// Version of the system update the card carries.
    pub cup_version: u32,
    /// Title ID of that system update, as 16 hex digits.
    pub cup_id: String,
    /// `Global`, `China`, or the `CompatibilityType` byte.
    pub compatibility: String,
}

/// Container file format for a Switch input.
///
/// NSP and XCI are the uncompressed digital-package and cartridge-image
/// layouts; NSZ and XCZ are their NCZ-compressed counterparts.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub enum NxContainerKind {
    #[default]
    Nsp,
    Nsz,
    Xci,
    Xcz,
}

/// Whether a container was distributed digitally or on a cartridge.
///
/// Derived directly from [`NxContainerKind`]: XCI/XCZ are cartridge dumps,
/// NSP/NSZ are digital packages.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub enum NxDistribution {
    #[default]
    Digital,
    Cartridge,
}

impl NxDistribution {
    /// Returns the human-readable label for this distribution kind.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Digital => "Digital",
            Self::Cartridge => "Cartridge",
        }
    }
}

/// Heuristic classification of how the container was assembled,
/// derived from which sidecar files sit next to the NCAs (scene
/// dumps ship `.cert`, CDN exports ship `.xml`, and so on).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub enum NxStructure {
    #[default]
    Unknown,
    Scene,
    Converted,
    Cdn,
    Homebrew,
}

impl NxStructure {
    /// Returns the human-readable label for this structure classification.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Unknown => "Unknown",
            Self::Scene => "Scene",
            Self::Converted => "Converted",
            Self::Cdn => "CDN",
            Self::Homebrew => "Homebrew",
        }
    }
}

impl From<ContainerKind> for NxContainerKind {
    fn from(k: ContainerKind) -> Self {
        match k {
            ContainerKind::Nsp => Self::Nsp,
            ContainerKind::Nsz => Self::Nsz,
            ContainerKind::Xci => Self::Xci,
            ContainerKind::Xcz => Self::Xcz,
        }
    }
}

/// One file entry from a container's flat listing.
///
/// `partition` names the enclosing HFS0 sub-partition for XCI/XCZ inputs
/// and is `None` for the flat PFS0 layout of NSP/NSZ. `abs_offset` is the
/// byte offset of the file's data from the start of the physical input
/// file, not from the start of its partition.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct ContainerFileSummary {
    pub partition: Option<String>,
    pub name: String,
    pub abs_offset: u64,
    pub size: u64,
}

/// One NCZ entry of an NSZ or XCZ.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct NczFileSummary {
    pub name: String,
    /// `solid` (one zstd stream) or `block` (independent zstd frames).
    pub mode: String,
    /// Bytes per block in block mode.
    pub block_size: Option<u64>,
    /// Bytes the NCZ takes in the container.
    pub stored_size: u64,
    /// Bytes of the NCA it expands to, from its section table.
    pub original_size: u64,
}

/// Summary of one parsed `.tik` ticket found in the container.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct TicketSummary {
    pub file_name: String,
    pub rights_id: String,
    pub master_key_revision: u8,
}

/// Summary of one HFS0 sub-partition inside an XCI/XCZ cartridge image.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct XciPartitionSummary {
    pub name: String,
    pub file_count: usize,
    pub total_size: u64,
}

/// CNMT / NACP / icon fields populated when `prod.keys` is available.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct NxFullInfo {
    pub application_title_id: u64,
    /// [`Self::application_title_id`] formatted as 16 uppercase hex digits,
    /// so callers that need exact precision in JS/JSON (where `u64` loses
    /// precision above 2^53) can use this instead.
    #[serde(default)]
    pub application_title_id_hex: String,
    pub title_version: u32,
    pub title_kind: CnmtTitleKind,
    pub storage_id: u8,
    pub attributes: u8,
    pub required_system_version: u64,
    pub required_application_version: Option<u64>,
    pub base_application_id: Option<u64>,
    /// [`Self::base_application_id`] formatted as 16 uppercase hex digits.
    #[serde(default)]
    pub base_application_id_hex: Option<String>,
    pub content_count: u16,
    pub total_content_size: u64,
    pub contents: Vec<CnmtContentSummary>,
    /// Sibling CNMTs found in the same container.
    pub related_titles: Vec<RelatedTitleSummary>,
    /// NACP fields and icon, present when a Control NCA was decryptable.
    pub control: Option<NxControl>,
}

impl NxFullInfo {
    /// `(title_id, kind, version)` of the primary title, then of each
    /// related title.
    pub(crate) fn title_entries(&self) -> impl Iterator<Item = (u64, CnmtTitleKind, u32)> + '_ {
        std::iter::once((
            self.application_title_id,
            self.title_kind,
            self.title_version,
        ))
        .chain(
            self.related_titles
                .iter()
                .map(|r| (r.title_id, r.kind, r.version)),
        )
    }
}

/// Decoded `control.nacp` fields plus the extracted icon, populated once
/// the Control NCA has been located and successfully decrypted.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct NxControl {
    pub titles: Vec<NxNacpTitle>,
    pub display_version: String,
    pub startup_user_account: u8,
    pub startup_user_account_name: String,
    pub screenshot: u8,
    pub video_capture: u8,
    pub video_capture_name: String,
    pub attribute_flag: u32,
    pub attributes: Vec<String>,
    pub supported_language_bitmask: u32,
    pub supported_languages: Vec<String>,
    pub parental_control_flag: u32,
    pub parental_control_flags: Vec<String>,
    pub user_account_save: i64,
    pub user_account_save_journal: i64,
    pub device_save: i64,
    pub device_save_journal: i64,
    pub bcat_save: i64,
    pub rating_age: Vec<i8>,
    pub age_ratings: Vec<AgeRatingEntry>,
    pub addon_install_policy: u8,
    pub addon_install_policy_name: String,
    pub screen_orientation: u8,
    pub screen_orientation_name: String,
    pub icon: Option<Image>,
    pub icon_language: Option<String>,
}

/// One entry from the NACP `rating_age` table, decoded to a named rating
/// organization plus its assigned age. Entries with a negative or `0xFF`
/// value in the source table are filtered out before this type is built.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct AgeRatingEntry {
    pub organization: String,
    pub age: i8,
}

/// One localized title entry from the NACP, giving the display name and
/// publisher for a single language.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct NxNacpTitle {
    pub language: String,
    pub name: String,
    pub publisher: String,
}

/// Title kind decoded from a CNMT's content-type byte
/// (`CNMT_TYPE_*` constants in [`crate::nintendo::nx::models::cnmt`]).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub enum CnmtTitleKind {
    #[default]
    Unknown,
    Application,
    Patch,
    AddOnContent,
    Delta,
    SystemProgram,
    SystemData,
    SystemUpdate,
}

impl CnmtTitleKind {
    /// The kind a CNMT content-type byte names.
    pub(crate) fn from_byte(b: u8) -> Self {
        match b {
            CNMT_TYPE_APPLICATION => Self::Application,
            CNMT_TYPE_PATCH => Self::Patch,
            CNMT_TYPE_ADD_ON_CONTENT => Self::AddOnContent,
            CNMT_TYPE_DELTA => Self::Delta,
            CNMT_TYPE_SYSTEM_PROGRAM => Self::SystemProgram,
            CNMT_TYPE_SYSTEM_DATA => Self::SystemData,
            CNMT_TYPE_SYSTEM_UPDATE => Self::SystemUpdate,
            _ => Self::Unknown,
        }
    }

    /// Returns the human-readable label for this title kind.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Application => "Game",
            Self::Patch => "Update",
            Self::AddOnContent => "DLC",
            Self::Delta => "Delta",
            Self::SystemProgram => "System Program",
            Self::SystemData => "System Data",
            Self::SystemUpdate => "System Update",
            Self::Unknown => "Unknown",
        }
    }
}

/// One content entry from a CNMT's content table: the content ID as hex,
/// its content type name (meta, program, control, ...), and its size.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct CnmtContentSummary {
    pub content_id: String,
    pub content_type: String,
    pub size: u64,
}

/// A sibling CNMT found alongside the primary title's CNMT in the same
/// container (e.g. a bundled patch or add-on content).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct RelatedTitleSummary {
    pub title_id: u64,
    /// [`Self::title_id`] formatted as 16 uppercase hex digits.
    #[serde(default)]
    pub title_id_hex: String,
    pub kind: CnmtTitleKind,
    pub version: u32,
    /// NACP fields and icon of the Control NCA its CNMT lists.
    #[serde(default)]
    pub control: Option<NxControl>,
}

/// Read a Switch container and return its info. If `keys_path` (when
/// [`switch_keys`] keeps it) or the first `prod.keys` in `dirs` loads,
/// [`NxInfo::full`] carries the CNMT slice on top of the keyless container
/// summary.
pub fn read_info(path: &Path, keys_path: Option<&Path>, dirs: &[PathBuf]) -> Result<NxInfo> {
    let physical_bytes = std::fs::metadata(path)
        .with_context(|| format!("nx info: stat {}", path.display()))?
        .len();

    let listing: ContainerListing =
        list_container(path).with_context(|| format!("nx info: list {}", path.display()))?;
    let container_kind = NxContainerKind::from(listing.kind);

    let files: Vec<ContainerFileSummary> = listing
        .entries
        .iter()
        .map(|e| ContainerFileSummary {
            partition: e.partition.map(|s| s.to_string()),
            name: e.name.clone(),
            abs_offset: e.abs_offset,
            size: e.size,
        })
        .collect();

    let nca_names: Vec<String> = listing
        .entries
        .iter()
        .filter(|e| is_nca_entry(&e.name))
        .map(|e| e.name.clone())
        .collect();

    let cnmt_nca_names: Vec<String> = listing
        .entries
        .iter()
        .filter(|e| is_cnmt_nca_entry(&e.name))
        .map(|e| e.name.clone())
        .collect();

    let tickets = read_tickets(path, &listing).unwrap_or_default();

    let is_decrypted = container_is_decrypted(path, &listing);

    let xci_partitions = if listing.kind.is_xci() {
        Some(read_xci_partition_layout(path)?)
    } else {
        None
    };

    let keys = load_keyset(switch_keys(keys_path), dirs);
    let xci_header = if listing.kind.is_xci() {
        Some(read_xci_header(path, keys.as_ref().ok())?)
    } else {
        None
    };
    let full = try_full_info(path, &listing, keys).unwrap_or_else(|e| {
        log::debug!("nx info: full extraction skipped ({})", e);
        None
    });

    let distribution = match container_kind {
        NxContainerKind::Xci | NxContainerKind::Xcz => NxDistribution::Cartridge,
        _ => NxDistribution::Digital,
    };
    let structure = classify_structure(&listing);
    let ncz_files = read_ncz_files(path, &listing)?;
    let compression_ratio = (!ncz_files.is_empty()).then(|| {
        let expanded = ncz_files.iter().fold(physical_bytes, |n, f| {
            n.saturating_sub(f.stored_size)
                .saturating_add(f.original_size)
        });
        physical_bytes as f64 / expanded as f64 * 100.0
    });

    Ok(NxInfo {
        container_kind,
        is_compressed: matches!(container_kind, NxContainerKind::Nsz | NxContainerKind::Xcz),
        distribution,
        structure,
        physical_bytes,
        files,
        nca_names,
        cnmt_nca_names,
        tickets,
        is_decrypted,
        xci_partitions,
        full,
        ncz_files,
        compression_ratio,
        xci_header,
    })
}

/// The gamecard header at 0x100. `xci_header_key` decrypts its CardInfo
/// block (AES-128-CBC, IV stored byte-reversed in the header).
fn read_xci_header(path: &Path, keys: Option<&KeySet>) -> Result<XciHeaderSummary> {
    let mut head = [0u8; 0x100];
    file_read_exact_at(&File::open(path)?, &mut head, 0x100)
        .with_context(|| format!("nx info: read gamecard header of {}", path.display()))?;
    let page = |at: usize| u64::from(LE::read_u32(&head[at..])) * MEDIA_UNIT;
    let card_size = match head[0x0D] {
        0xFA => "1 GB".to_string(),
        0xF8 => "2 GB".to_string(),
        0xF0 => "4 GB".to_string(),
        0xE0 => "8 GB".to_string(),
        0xE1 => "16 GB".to_string(),
        0xE2 => "32 GB".to_string(),
        other => format!("0x{other:02X}"),
    };
    let flag_names = [
        "AutoBoot",
        "HistoryErase",
        "RepairTool",
        "DifferentRegionCupToTerraDevice",
        "DifferentRegionCupToGlobalDevice",
    ]
    .iter()
    .enumerate()
    .filter(|(bit, _)| head[0x0F] & (1 << bit) != 0)
    .map(|(_, name)| name.to_string())
    .collect();
    let mut block = [0u8; 0x70];
    block.copy_from_slice(&head[0x90..]);
    let (card_info, card_info_note) = match keys.and_then(|k| k.xci_header_key) {
        // Images built without a card carry no CardInfo.
        _ if block.iter().all(|&b| b == 0) => (None, Some("CardInfo is empty".to_string())),
        Some(key) => {
            let mut iv = [0u8; 16];
            iv.copy_from_slice(&head[0x20..0x30]);
            iv.reverse();
            aes128_cbc_decrypt_nopad(&key, &iv, &mut block).map_err(|e| anyhow::anyhow!(e))?;
            let info = XciCardInfo {
                fw_version: LE::read_u64(&block),
                bus_speed: match LE::read_u32(&block[0x08..]) {
                    0x00A1_0011 => "25 MHz".to_string(),
                    0x00A1_0010 => "50 MHz".to_string(),
                    other => format!("0x{other:08X}"),
                },
                fw_mode: LE::read_u32(&block[0x1C..]),
                cup_version: LE::read_u32(&block[0x20..]),
                cup_id: format!("{:016X}", LE::read_u64(&block[0x30..])),
                compatibility: match block[0x24] {
                    0 => "Global".to_string(),
                    1 => "China".to_string(),
                    other => format!("0x{other:02X}"),
                },
            };
            (Some(info), None)
        }
        None => (
            None,
            Some("CardInfo needs xci_header_key in prod.keys".to_string()),
        ),
    };
    Ok(XciHeaderSummary {
        card_size,
        header_version: head[0x0E],
        flags: head[0x0F],
        flag_names,
        kek_index: head[0x0C] & 0x0F,
        title_key_dec_index: head[0x0C] >> 4,
        package_id: format!("{:016X}", LE::read_u64(&head[0x10..])),
        rom_area_start: page(0x04),
        valid_data_end: page(0x18) + MEDIA_UNIT,
        lim_area: page(0x8C),
        sel_sec: LE::read_u32(&head[0x80..]),
        card_info,
        card_info_note,
    })
}

/// The NCZ entries of `listing` whose NCZ headers read. Only the section
/// table and block header are read, never the payload.
fn read_ncz_files(path: &Path, listing: &ContainerListing) -> Result<Vec<NczFileSummary>> {
    let file = File::open(path).with_context(|| format!("nx info: open {}", path.display()))?;
    let mut out = Vec::new();
    for entry in listing.entries.iter().filter(|e| is_ncz_entry(&e.name)) {
        let prefix = NCA_PREFIX_SIZE as u64;
        let (Some(len), Some(start)) = (
            entry.size.checked_sub(prefix),
            entry.abs_offset.checked_add(prefix),
        ) else {
            continue;
        };
        let mut reader = BufReader::new(&file);
        reader.seek(SeekFrom::Start(start))?;
        let layout = match read_layout(&mut reader, len) {
            Ok(layout) => layout,
            Err(err) => {
                log::debug!("nx info: ncz headers of {} ({err})", entry.name);
                continue;
            }
        };
        out.push(NczFileSummary {
            name: entry.name.clone(),
            mode: if layout.block_size.is_some() {
                "block"
            } else {
                "solid"
            }
            .to_string(),
            block_size: layout.block_size,
            stored_size: entry.size,
            original_size: layout.nca_size,
        });
    }
    Ok(out)
}

fn classify_structure(listing: &ContainerListing) -> NxStructure {
    let mut has_tik = false;
    let mut has_cert = false;
    let mut has_xml = false;
    for entry in &listing.entries {
        let lower = entry.name.to_ascii_lowercase();
        if lower.ends_with(".tik") {
            has_tik = true;
        }
        if lower.ends_with(".cert") {
            has_cert = true;
        }
        if lower.ends_with(".xml") {
            has_xml = true;
        }
    }
    if !has_tik {
        return NxStructure::Homebrew;
    }
    if has_xml {
        return NxStructure::Cdn;
    }
    if has_cert {
        return NxStructure::Scene;
    }
    NxStructure::Converted
}

fn try_full_info(
    path: &Path,
    listing: &ContainerListing,
    keys: NxResult<KeySet>,
) -> Result<Option<NxFullInfo>> {
    // Plaintext NCAs read without keys, so a keyset that does not load
    // only matters once no CNMT reads without it.
    let (mut keys, keys_err) = match keys {
        Ok(keys) => (keys, None),
        Err(err) => (KeySet::default(), Some(err)),
    };
    meta::merge_inline_tickets(path, listing, &mut keys);

    let file = Arc::new(File::open(path)?);
    let mut cnmts: Vec<Cnmt> = Vec::new();
    for entry in &listing.entries {
        if !entry.name.to_ascii_lowercase().ends_with(".cnmt.nca") {
            continue;
        }
        match meta::read_meta_cnmt(file.clone(), entry.abs_offset, entry.size, &keys) {
            Ok(c) => cnmts.push(c),
            Err(e) => log::debug!("nx info: skipping {} ({})", entry.name, e),
        }
    }
    if cnmts.is_empty() {
        return match keys_err {
            Some(err) => Err(anyhow::Error::from(err).context("nx info: load prod.keys")),
            None => Ok(None),
        };
    }

    let primary_idx = pick_primary_cnmt(&cnmts);
    let primary = &cnmts[primary_idx];

    // NCAs are named after their content ID, which ties each Control NCA
    // to the title whose CNMT lists it.
    let control_of = |cnmt: &Cnmt| {
        let record = cnmt
            .contents
            .iter()
            .find(|c| c.content_type == CNMT_CONTENT_TYPE_CONTROL)?;
        let id = hex::encode(record.content_id);
        let entry = listing.entries.iter().find(|e| {
            e.name
                .rsplit_once('.')
                .is_some_and(|(stem, _)| stem.eq_ignore_ascii_case(&id))
                && is_nca_entry(&e.name)
        })?;
        read_control_entry(&file, entry, &keys)
    };
    let control = control_of(primary).or_else(|| {
        listing
            .entries
            .iter()
            .filter(|e| is_nca_entry(&e.name) && !is_cnmt_nca_entry(&e.name))
            .find_map(|e| read_control_entry(&file, e, &keys))
    });

    let total_content_size = primary.contents.iter().map(|c| c.size).sum();
    let contents: Vec<CnmtContentSummary> = primary
        .contents
        .iter()
        .map(|c| CnmtContentSummary {
            content_id: hex::encode(c.content_id),
            content_type: cnmt_content_type_name(c.content_type).to_string(),
            size: c.size,
        })
        .collect();

    let related_titles: Vec<RelatedTitleSummary> = cnmts
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != primary_idx)
        .map(|(_, c)| RelatedTitleSummary {
            title_id: c.title_id,
            title_id_hex: format!("{:016X}", c.title_id),
            kind: CnmtTitleKind::from_byte(c.content_type),
            version: c.version,
            control: control_of(c),
        })
        .collect();

    let base_application_id = primary.base_application_id();

    Ok(Some(NxFullInfo {
        application_title_id: primary.title_id,
        application_title_id_hex: format!("{:016X}", primary.title_id),
        title_version: primary.version,
        title_kind: CnmtTitleKind::from_byte(primary.content_type),
        storage_id: primary.storage_id,
        attributes: primary.attributes,
        required_system_version: primary.required_system_version(),
        required_application_version: primary.required_application_version(),
        base_application_id,
        base_application_id_hex: base_application_id.map(|id| format!("{:016X}", id)),
        content_count: primary.content_count,
        total_content_size,
        contents,
        related_titles,
        control,
    }))
}

/// The NACP fields and icon of `entry` when it is a Control NCA (or NCZ)
/// that opens and parses with `keys`.
fn read_control_entry(
    file: &Arc<File>,
    entry: &ContainerEntry,
    keys: &KeySet,
) -> Option<NxControl> {
    let name = entry.name.as_str();
    // NCZ stores the NCA header verbatim ahead of the compressed
    // payload, so peek the content type straight from the container
    // and skip non-control entries before opening the NCZ (a solid
    // NCZ decompresses its whole payload on open).
    let peek = match NcaWalker::open(file.clone(), entry.abs_offset, entry.size, keys) {
        Ok(w) => w,
        Err(e) => {
            log::debug!("nx info: open {} ({})", name, e);
            return None;
        }
    };
    if peek.header.content_type != CONTENT_TYPE_CONTROL {
        return None;
    }
    let walker = if is_ncz_entry(name) {
        let header_key = keys.header_key().ok()?;
        let reader = match crate::nintendo::nx::ncz::NczReader::open(
            file.clone(),
            entry.abs_offset,
            entry.size,
            header_key,
            name,
        ) {
            Ok(reader) => reader,
            Err(e) => {
                log::debug!("nx info: open ncz {} ({})", name, e);
                return None;
            }
        };
        let nca_size = reader.decompressed_nca_size();
        match NcaWalker::open(Arc::new(reader), 0, nca_size, keys) {
            Ok(w) => w,
            Err(e) => {
                log::debug!("nx info: open ncz nca {} ({})", name, e);
                return None;
            }
        }
    } else {
        peek
    };
    read_control_payload(&walker)
        .inspect_err(|e| log::debug!("nx info: control parse failed for {} ({})", name, e))
        .ok()
}

fn is_nca_entry(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".nca") || lower.ends_with(".ncz")
}

fn is_cnmt_nca_entry(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".cnmt.nca") || lower.ends_with(".cnmt.ncz")
}

fn is_ncz_entry(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".ncz")
}

/// Whether every game NCA of an uncompressed container carries a
/// plaintext header, meaning the contents need no keys to read. Each
/// NCA's 0xC00 header is read raw from the container at the entry's
/// absolute offset. An XCI's `update` partition is skipped, since
/// `nx decrypt` copies firmware NCAs it cannot open through unchanged.
/// NSZ / XCZ always report false, and a missing or unreadable header
/// counts as encrypted.
fn container_is_decrypted(path: &Path, listing: &ContainerListing) -> bool {
    if !matches!(listing.kind, ContainerKind::Nsp | ContainerKind::Xci) {
        return false;
    }
    let mut ncas = listing
        .entries
        .iter()
        .filter(|e| {
            is_nca_entry(&e.name)
                && !e
                    .partition
                    .is_some_and(|p| p.eq_ignore_ascii_case("update"))
        })
        .peekable();
    if ncas.peek().is_none() {
        return false;
    }
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut header = [0u8; NCA_HEADER_SIZE];
    ncas.all(|e| {
        file_read_exact_at(&file, &mut header, e.abs_offset).is_ok() && is_plaintext_header(&header)
    })
}

fn read_control_payload(walker: &NcaWalker) -> Result<NxControl> {
    let section = walker
        .sections
        .first()
        .ok_or_else(|| anyhow::anyhow!("control NCA has no sections"))?;

    // The IVFC hash hierarchy preceding the RomFS image can push the
    // RomFS metadata tables out past a 1 MiB prefix on bigger Control
    // NCAs (some retail games push past 1 MiB). Cap at 16 MiB which
    // covers every retail Control NCA observed so far while still
    // bounding peak RAM.
    let read_len = section.raw_size.min(0x1000000);
    let read_len_aligned = (read_len + 15) & !15;
    let mut buf = vec![0u8; read_len_aligned as usize];
    walker
        .read_section_plain(section, 0, &mut buf)
        .map_err(|e| anyhow::anyhow!("read control section: {}", e))?;

    // Scan for the RomFS header (header_size=0x50 as u64 LE) at 8-byte
    // aligned offsets. Verify by parsing the header.
    let mut romfs_offset = None;
    let header_pattern: [u8; 8] = 0x50u64.to_le_bytes();
    let mut i = 0;
    while i + 0x50 < buf.len() {
        if buf[i..i + 8] == header_pattern
            && crate::nintendo::nx::romfs::RomfsHeader::parse(&buf[i..]).is_ok()
        {
            romfs_offset = Some(i);
            break;
        }
        i += 8;
    }
    let romfs_offset = romfs_offset
        .ok_or_else(|| anyhow::anyhow!("no RomFS header signature in control section"))?;
    let romfs_image = &buf[romfs_offset..];

    let reader = RomfsReader::new(romfs_image)?;

    let nacp_entry = reader
        .find_root_file("control.nacp")?
        .ok_or_else(|| anyhow::anyhow!("control.nacp missing from RomFS"))?;
    let nacp_bytes = reader.read_file(&nacp_entry)?;
    let nacp = Nacp::parse(&nacp_bytes)?;

    let (icon, icon_language) = extract_icon(&reader, &nacp).unwrap_or((None, None));
    Ok(NxControl {
        icon,
        icon_language,
        ..control_from_nacp(nacp)
    })
}

/// Decodes the fields of `nacp` that [`NxControl`] shows, without an icon.
pub(crate) fn control_from_nacp(nacp: Nacp) -> NxControl {
    let titles = nacp
        .titles
        .iter()
        .map(|t| NxNacpTitle {
            language: format!("{:?}", t.language),
            name: t.name.clone(),
            publisher: t.publisher.clone(),
        })
        .collect();

    let supported_languages = decode_supported_languages(nacp.supported_language_bitmask);
    let attributes = decode_attribute_flags(nacp.attribute_flag);
    let parental_control_flags = decode_parental_control_flags(nacp.parental_control_flag);
    let age_ratings = decode_age_ratings(&nacp.rating_age);

    NxControl {
        titles,
        display_version: nacp.display_version,
        startup_user_account: nacp.startup_user_account,
        startup_user_account_name: startup_user_account_name(nacp.startup_user_account).to_string(),
        screenshot: nacp.screenshot,
        video_capture: nacp.video_capture,
        video_capture_name: video_capture_name(nacp.video_capture).to_string(),
        attribute_flag: nacp.attribute_flag,
        attributes,
        supported_language_bitmask: nacp.supported_language_bitmask,
        supported_languages,
        parental_control_flag: nacp.parental_control_flag,
        parental_control_flags,
        user_account_save: nacp.user_account_save,
        user_account_save_journal: nacp.user_account_save_journal,
        device_save: nacp.device_save,
        device_save_journal: nacp.device_save_journal,
        bcat_save: nacp.bcat_save,
        rating_age: nacp.rating_age.to_vec(),
        age_ratings,
        addon_install_policy: nacp.addon_install_policy,
        addon_install_policy_name: addon_install_policy_name(nacp.addon_install_policy).to_string(),
        screen_orientation: nacp.screen_orientation,
        screen_orientation_name: screen_orientation_name(nacp.screen_orientation).to_string(),
        icon: None,
        icon_language: None,
    }
}

fn decode_supported_languages(mask: u32) -> Vec<String> {
    NacpLanguage::ALL
        .iter()
        .enumerate()
        .filter_map(|(idx, lang)| {
            if mask & (1 << idx) != 0 {
                Some(format!("{:?}", lang))
            } else {
                None
            }
        })
        .collect()
}

fn decode_attribute_flags(flags: u32) -> Vec<String> {
    let mut out = Vec::new();
    if flags & 0x1 != 0 {
        out.push("Demo".to_string());
    }
    if flags & 0x2 != 0 {
        out.push("RetailInteractiveDisplay".to_string());
    }
    out
}

fn decode_parental_control_flags(flags: u32) -> Vec<String> {
    let mut out = Vec::new();
    if flags & 0x1 != 0 {
        out.push("FreeCommunication".to_string());
    }
    out
}

fn decode_age_ratings(rating_age: &[i8; 32]) -> Vec<AgeRatingEntry> {
    const ORGS: &[(usize, &str)] = &[
        (0, "CERO"),
        (1, "GRACGCRB"),
        (2, "GSRMR"),
        (3, "ESRB"),
        (4, "ClassInd"),
        (5, "USK"),
        (6, "PEGI"),
        (7, "PEGIPortugal"),
        (8, "PEGIBBFC"),
        (9, "Russian"),
        (10, "ACB"),
        (11, "OFLC"),
        (12, "IARCGeneric"),
    ];
    ORGS.iter()
        .filter_map(|(idx, name)| {
            let v = rating_age[*idx];
            if v < 0 || v as u8 == 0xFF {
                None
            } else {
                Some(AgeRatingEntry {
                    organization: name.to_string(),
                    age: v,
                })
            }
        })
        .collect()
}

fn startup_user_account_name(v: u8) -> &'static str {
    match v {
        0 => "None",
        1 => "Required",
        2 => "RequiredWithNetworkServiceAccountAvailable",
        _ => "Unknown",
    }
}

fn video_capture_name(v: u8) -> &'static str {
    match v {
        0 => "Disabled",
        1 => "Manual",
        2 => "Enabled",
        _ => "Unknown",
    }
}

fn screen_orientation_name(v: u8) -> &'static str {
    match v {
        0 => "LandscapeAndPortrait",
        1 => "Landscape",
        2 => "Portrait",
        3 => "LandscapeAndPortraitInverted",
        _ => "Unknown",
    }
}

fn addon_install_policy_name(v: u8) -> &'static str {
    match v {
        0 => "AllowedOnlyOnUserAccount",
        1 => "Allowed",
        _ => "Unknown",
    }
}

fn extract_icon(reader: &RomfsReader<'_>, nacp: &Nacp) -> Result<(Option<Image>, Option<String>)> {
    // Prefer the icon for the first language that NACP has a title for,
    // then fall back to AmericanEnglish.
    let mut candidates: Vec<NacpLanguage> = nacp.titles.iter().map(|t| t.language).collect();
    if !candidates.contains(&NacpLanguage::AmericanEnglish) {
        candidates.push(NacpLanguage::AmericanEnglish);
    }
    for lang in candidates {
        if let Some(file) = reader.find_root_file(lang.icon_file_name())? {
            let jpeg_bytes = reader.read_file(&file)?;
            match jpeg_to_png(&jpeg_bytes) {
                Ok((png_bytes, w, h)) => {
                    return Ok((
                        Some(Image::new(png_bytes, w, h)),
                        Some(format!("{:?}", lang)),
                    ));
                }
                Err(e) => {
                    log::debug!("nx info: jpeg->png failed for {:?} ({})", lang, e);
                }
            }
        }
    }
    Ok((None, None))
}

fn jpeg_to_png(jpeg: &[u8]) -> Result<(Vec<u8>, u32, u32)> {
    use image::ImageReader;
    let cursor = std::io::Cursor::new(jpeg);
    let img = ImageReader::with_format(cursor, image::ImageFormat::Jpeg).decode()?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let png = crate::util::pixel::encode_png(rgba.as_raw(), w, h)?;
    Ok((png, w, h))
}

fn pick_primary_cnmt(cnmts: &[Cnmt]) -> usize {
    cnmts
        .iter()
        .enumerate()
        .min_by_key(|(_, c)| match c.content_type {
            CNMT_TYPE_APPLICATION => (0u8, c.title_id),
            CNMT_TYPE_PATCH => (1u8, c.title_id),
            CNMT_TYPE_ADD_ON_CONTENT => (2u8, c.title_id),
            CNMT_TYPE_DELTA => (3u8, c.title_id),
            _ => (4u8, c.title_id),
        })
        .map(|(i, _)| i)
        .unwrap_or(0)
}

fn cnmt_content_type_name(b: u8) -> &'static str {
    use crate::nintendo::nx::models::cnmt;
    match b {
        cnmt::CNMT_CONTENT_TYPE_META => "meta",
        cnmt::CNMT_CONTENT_TYPE_PROGRAM => "program",
        cnmt::CNMT_CONTENT_TYPE_DATA => "data",
        cnmt::CNMT_CONTENT_TYPE_CONTROL => "control",
        cnmt::CNMT_CONTENT_TYPE_HTML_DOCUMENT => "html_document",
        cnmt::CNMT_CONTENT_TYPE_LEGAL_INFORMATION => "legal_information",
        cnmt::CNMT_CONTENT_TYPE_DELTA_FRAGMENT => "delta_fragment",
        _ => "unknown",
    }
}

fn read_tickets(path: &Path, listing: &ContainerListing) -> Result<Vec<TicketSummary>> {
    let mut out = Vec::new();
    let mut file = File::open(path)?;
    for entry in &listing.entries {
        if !entry.name.to_ascii_lowercase().ends_with(".tik") {
            continue;
        }
        file.seek(SeekFrom::Start(entry.abs_offset))?;
        let ticket_size = (entry
            .size
            .min(crate::nintendo::nx::models::ticket::MAX_TICKET_SIZE as u64))
            as usize;
        let mut buf = vec![0u8; ticket_size];
        if file.read_exact(&mut buf).is_err() {
            continue;
        }
        match Ticket::parse(&buf) {
            Ok(t) => out.push(TicketSummary {
                file_name: entry.name.clone(),
                rights_id: hex::encode(t.rights_id),
                master_key_revision: t.master_key_revision,
            }),
            Err(_) => continue,
        }
    }
    Ok(out)
}

fn read_xci_partition_layout(path: &Path) -> Result<Vec<XciPartitionSummary>> {
    let mut probe = File::open(path)?;
    let hfs0_off = read_xci_hfs0_offset(&mut probe)?;
    let mut reader = BufReader::new(File::open(path)?);
    reader.seek(SeekFrom::Start(hfs0_off))?;
    let root = Hfs0::read(&mut reader)?;

    let mut out = Vec::with_capacity(root.files.len());
    for (entry, _, sub) in xci_root_partitions(&mut reader, &root)? {
        let total_size = sub.files.iter().map(|f| f.size).sum();
        out.push(XciPartitionSummary {
            name: entry.name.clone(),
            file_count: sub.files.len(),
            total_size,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nx_container_kind_from_container_kind() {
        assert_eq!(
            NxContainerKind::from(ContainerKind::Nsp),
            NxContainerKind::Nsp
        );
        assert_eq!(
            NxContainerKind::from(ContainerKind::Xcz),
            NxContainerKind::Xcz
        );
    }

    #[test]
    fn title_id_hex_twins_match_u64_ids() {
        const ID: u64 = 0x01AB_CDEF_0123_4801;

        let full = NxFullInfo {
            application_title_id: ID,
            application_title_id_hex: format!("{:016X}", ID),
            base_application_id: Some(ID),
            base_application_id_hex: Some(format!("{:016X}", ID)),
            ..Default::default()
        };
        assert_eq!(full.application_title_id_hex, "01ABCDEF01234801");
        assert_eq!(
            full.base_application_id_hex.as_deref(),
            Some("01ABCDEF01234801")
        );

        let related = RelatedTitleSummary {
            title_id: ID,
            title_id_hex: format!("{:016X}", ID),
            kind: CnmtTitleKind::Patch,
            version: 1,
            control: None,
        };
        assert_eq!(related.title_id_hex, "01ABCDEF01234801");
    }

    #[test]
    fn keyless_dnsp_reads_its_title_data() {
        use crate::nintendo::nx::test_fixtures::{build_test_nsp, synthetic_keyset, titles};

        let dir = tempfile::tempdir().unwrap();
        let nsp = dir.path().join("game.nsp");
        std::fs::write(&nsp, build_test_nsp(&titles::base_title())).unwrap();
        let dnsp = dir.path().join("game.dnsp");
        crate::nintendo::nx::decrypt_container(
            &nsp,
            &dnsp,
            &synthetic_keyset(),
            &crate::util::NoProgress,
            None,
        )
        .unwrap();

        // No keys file and no folder to search for one.
        let full = read_info(&dnsp, None, &[])
            .unwrap()
            .full
            .expect("full info");
        assert_eq!(full.application_title_id, titles::APP);
        assert_eq!(full.title_kind, CnmtTitleKind::Application);
        assert_eq!(full.title_version, 0);
        let control = full.control.expect("control");
        assert_eq!(control.titles[0].name, "Game");
        assert_eq!(control.display_version, "1.0.0");

        assert!(read_info(&nsp, None, &[]).unwrap().full.is_none());
    }

    #[test]
    fn ncz_entry_offset_past_u64_is_skipped() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let listing = ContainerListing {
            kind: ContainerKind::Nsz,
            entries: vec![ContainerEntry {
                partition: None,
                name: "a.ncz".to_string(),
                abs_offset: u64::MAX - 0x100,
                size: 0x5000,
            }],
        };
        assert!(read_ncz_files(file.path(), &listing).unwrap().is_empty());
    }

    #[test]
    fn ncz_files_show_mode_block_size_and_sizes() {
        use crate::nintendo::nx::compress::{NxCompressOptions, compress_container};
        use crate::nintendo::nx::ncz::NczMode;
        use crate::nintendo::nx::test_fixtures::{build_test_nsp, synthetic_keyset, titles};

        let dir = tempfile::tempdir().unwrap();
        let nsp = dir.path().join("game.nsp");
        std::fs::write(&nsp, build_test_nsp(&titles::base_title())).unwrap();
        let nca_sizes: std::collections::HashMap<String, u64> = list_container(&nsp)
            .unwrap()
            .entries
            .into_iter()
            .map(|e| (e.name, e.size))
            .collect();

        for (mode, block_size) in [
            (NczMode::Solid, None),
            (NczMode::Block { size_exp: 14 }, Some(0x4000)),
        ] {
            let nsz = dir.path().join("game.nsz");
            let opts = NxCompressOptions { level: 3, mode };
            compress_container(
                &nsp,
                &nsz,
                opts,
                &synthetic_keyset(),
                &crate::util::NoProgress,
                None,
            )
            .unwrap();

            let info = read_info(&nsz, None, &[]).unwrap();

            assert!(!info.ncz_files.is_empty());
            for ncz in &info.ncz_files {
                let nca = ncz.name.replace(".ncz", ".nca");
                assert_eq!(
                    Some(&ncz.original_size),
                    nca_sizes.get(&nca),
                    "{}",
                    ncz.name
                );
                assert_eq!(ncz.block_size, block_size);
                assert_eq!(
                    ncz.mode,
                    if block_size.is_some() {
                        "block"
                    } else {
                        "solid"
                    }
                );
                let entry = info.files.iter().find(|f| f.name == ncz.name).unwrap();
                assert_eq!(ncz.stored_size, entry.size);
            }
            let ratio = info.compression_ratio.unwrap();
            assert!(ratio > 0.0 && ratio < 100.0, "{ratio}");
            std::fs::remove_file(&nsz).unwrap();
        }
    }

    #[test]
    fn merged_nsp_names_every_title() {
        use crate::nintendo::nx::test_fixtures::{build_test_nsp, synthetic_keyset, titles};

        // The update comes first, so its Control NCA is the first one listed.
        let files = [
            titles::update_title(),
            titles::base_title(),
            titles::dlc_title(),
        ]
        .concat();
        let dir = tempfile::tempdir().unwrap();
        let nsp = dir.path().join("merged.nsp");
        std::fs::write(&nsp, build_test_nsp(&files)).unwrap();
        let dnsp = dir.path().join("merged.dnsp");
        crate::nintendo::nx::decrypt_container(
            &nsp,
            &dnsp,
            &synthetic_keyset(),
            &crate::util::NoProgress,
            None,
        )
        .unwrap();

        let full = read_info(&dnsp, None, &[]).unwrap().full.unwrap();

        let name = |control: Option<&NxControl>| control.map(|c| c.titles[0].name.clone());
        assert_eq!(full.application_title_id, titles::APP);
        assert_eq!(name(full.control.as_ref()).as_deref(), Some("Game"));
        let related: Vec<_> = full
            .related_titles
            .iter()
            .map(|r| (r.title_id, name(r.control.as_ref())))
            .collect();
        assert_eq!(
            related,
            [
                (titles::PATCH, Some("Game Plus".to_string())),
                (titles::DLC, None)
            ]
        );
    }

    #[test]
    fn xci_header_shows_the_card_and_decrypts_card_info_with_its_key() {
        use crate::nintendo::nx::test_fixtures::{build_test_xci, titles};
        use crate::util::aes::aes128_cbc_encrypt_nopad;

        let dir = tempfile::tempdir().unwrap();
        let xci = dir.path().join("game.xci");
        let mut image = build_test_xci(&titles::base_title());
        std::fs::write(&xci, &image).unwrap();

        let header = read_info(&xci, None, &[]).unwrap().xci_header.unwrap();
        assert_eq!(header.card_size, "1 GB");
        // The XCI writer stores 0x8750F4C0A9C5A966 big-endian.
        assert_eq!(header.package_id, "66A9C5A9C0F45087");
        assert_eq!(header.rom_area_start % MEDIA_UNIT, 0);
        assert_eq!(
            header.valid_data_end,
            image.len().next_multiple_of(0x200) as u64
        );
        assert_eq!(header.card_info_note.as_deref(), Some("CardInfo is empty"));

        let key = [0x5Au8; 16];
        let iv: [u8; 16] = std::array::from_fn(|i| i as u8);
        let mut card_info = [0u8; 0x70];
        card_info[..8].copy_from_slice(&2u64.to_le_bytes());
        card_info[8..12].copy_from_slice(&0x00A1_0010u32.to_le_bytes());
        card_info[0x20..0x24].copy_from_slice(&0x0C00_0000u32.to_le_bytes());
        card_info[0x24] = 1;
        card_info[0x30..0x38].copy_from_slice(&0x0100_0000_0000_0816u64.to_le_bytes());
        aes128_cbc_encrypt_nopad(&key, &iv, &mut card_info).unwrap();
        image[0x190..0x200].copy_from_slice(&card_info);
        let mut reversed = iv;
        reversed.reverse();
        image[0x120..0x130].copy_from_slice(&reversed);
        std::fs::write(&xci, &image).unwrap();

        let without_key = read_info(&xci, None, &[]).unwrap().xci_header.unwrap();
        assert_eq!(
            without_key.card_info_note.as_deref(),
            Some("CardInfo needs xci_header_key in prod.keys")
        );

        let keys = dir.path().join("prod.keys");
        std::fs::write(
            &keys,
            format!(
                "header_key = {}\nxci_header_key = {}\n",
                "00".repeat(32),
                hex::encode(key)
            ),
        )
        .unwrap();
        let header = read_info(&xci, Some(&keys), &[])
            .unwrap()
            .xci_header
            .unwrap();
        let card_info = header.card_info.unwrap();
        assert_eq!(card_info.fw_version, 2);
        assert_eq!(card_info.bus_speed, "50 MHz");
        assert_eq!(card_info.cup_version, 0x0C00_0000);
        assert_eq!(card_info.cup_id, "0100000000000816");
        assert_eq!(card_info.compatibility, "China");
        assert!(header.card_info_note.is_none());
    }
}
