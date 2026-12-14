//! `info` extractor for Wii U (WUP) titles. Accepts NUS directories,
//! loadiine directories, `.wua` archives, and `.wud` / `.wux` disc images.

use crate::info::{ContentKind, Image, MultilingualString};
use crate::nintendo::tmd::{Platform, tmd_platform};
use crate::nintendo::wup::app_xml::AppXml;
use crate::nintendo::wup::disc::compress::{
    build_partition_plan, content_partitions_with_index, find_matching_title, parse_si_titles,
};
use crate::nintendo::wup::disc::meta_source::DiscMetaSource;
use crate::nintendo::wup::disc::partition::PartitionContentSource;
use crate::nintendo::wup::disc::partition_table::{PartitionEntry, PartitionKind};
use crate::nintendo::wup::disc::sector_stream::is_wux_file;
use crate::nintendo::wup::disc::{
    DiscKeySource, SECTOR_SIZE, open_disc, parse_partition_table, resolve_disc_key,
};
use crate::nintendo::wup::loadiine::LoadiineTitle;
use crate::nintendo::wup::meta_image::decode_meta_tga;
use crate::nintendo::wup::meta_source::{DirSource, MetaSource, WuaSource};
use crate::nintendo::wup::meta_xml::MetaXml;
use crate::nintendo::wup::models::WupTmd;
use crate::nintendo::wup::nus::layout::{file_names, pick_nus_names};
use crate::nintendo::wup::nus::source::NusSource;
use crate::nintendo::wup::wua::ZArchiveReader;
use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Title metadata extracted from a Wii U input, regardless of source
/// (NUS directory, loadiine directory, `.wua`, or `.wud`/`.wux` disc).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct WupInfo {
    pub title_id: u64,
    pub title_id_hex: String,
    pub title_type: String,
    /// Normalized content kind, derived from [`WupInfo::title_id`]'s high word.
    #[serde(default)]
    pub content_kind: Option<ContentKind>,
    pub title_version: u32,
    pub group_id: u16,
    pub access_rights: u32,
    pub content_count: usize,
    pub total_content_size: u64,
    pub os_version: Option<u64>,
    pub sdk_version: Option<u32>,
    pub meta: Option<WupMetaInfo>,
    pub source_kind: String,
    /// All titles bundled in the input. Empty for plain directory
    /// inputs; populated when a `.wua` packs base + update + DLC.
    pub bundled_titles: Vec<BundledTitle>,
    /// Highest update title's version, when an update is bundled alongside the base.
    /// The effective game version is `base + update`, so this is shown in preference
    /// to `title_version`.
    pub update_version: Option<u32>,
    pub image: Option<Image>,
    /// `meta/bootTvTex.tga`, the TV boot splash.
    #[serde(default)]
    pub background: Option<Image>,
    /// All partitions from the disc's partition table. Empty for
    /// `.wua`/NUS/loadiine inputs, which have no disc TOC to read.
    #[serde(default)]
    pub disc_partitions: Vec<WupDiscPartition>,
    /// Metadata files of a NUS title, or the `code/title.tmd` of a `.wua`
    /// title, that could not be read or parsed, each with its error. The
    /// other fields are still filled.
    #[serde(default)]
    pub warnings: Vec<String>,
    /// Container details of a `.wux` input; `None` for every other input.
    #[serde(default)]
    pub wux: Option<WuxContainerInfo>,
}

/// Header fields of a WUX disc image and its size on disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct WuxContainerInfo {
    /// Bytes per disc sector.
    pub sector_size: u32,
    /// Size of the disc image the WUX restores, in bytes.
    pub logical_size: u64,
    /// Size of the `.wux` file, in bytes.
    pub stored_size: u64,
}

/// One entry from a Wii U disc's partition table (TOC), as surfaced
/// by the disc `info` path.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct WupDiscPartition {
    /// Full name from the TOC (with trailing NULs stripped).
    pub name: String,
    /// Partition kind, formatted from [`PartitionKind`] (e.g. `"Game"`,
    /// `"SystemInstall"`, or the raw name for an unrecognized `Other` kind).
    pub kind: String,
    /// Start sector on disc.
    pub start_sector: u64,
}

/// One title bundled alongside the primary title in a multi-title
/// `.wua` archive or disc (base game, update, or DLC).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct BundledTitle {
    pub title_id: u64,
    pub title_id_hex: String,
    pub title_type: String,
    pub title_version: u32,
    /// Long name from the title's `meta/meta.xml`, English first. `None`
    /// when the title carries no `meta.xml`, for disc titles, and for the
    /// titles of a `.wua` past the first 16.
    #[serde(default)]
    pub name: Option<String>,
}

/// Fields parsed from `meta/meta.xml`, plus a maker name resolved
/// from the company code.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct WupMetaInfo {
    pub long_names: MultilingualString,
    pub short_names: MultilingualString,
    pub publishers: MultilingualString,
    pub product_code: Option<String>,
    pub company_code: Option<String>,
    pub company_name: Option<String>,
    pub region: Option<u32>,
    pub region_names: Vec<String>,
    pub title_id: Option<u64>,
    pub os_version: Option<u64>,
    pub app_size: Option<u64>,
    pub group_id: Option<u32>,
    pub boss_id: Option<u64>,
    pub mastering_date: Option<String>,
    pub content_platform: Option<String>,
    pub logo_type: Option<u32>,
    pub app_launch_type: Option<u32>,
    pub invisible_flag: Option<bool>,
    pub no_managed_flag: Option<bool>,
    pub eula_version: Option<u32>,
    pub drc_use: Option<bool>,
    pub e_manual: Option<bool>,
    pub e_manual_version: Option<u32>,
    pub ext_dev_nunchaku: Option<bool>,
    pub ext_dev_classic: Option<bool>,
    pub ext_dev_urcc: Option<bool>,
    pub ext_dev_board: Option<bool>,
    pub ext_dev_usb_keyboard: Option<bool>,
    pub ext_dev_etc: Option<bool>,
    pub ext_dev_etc_name: Option<String>,
    pub save_size: Option<u64>,
    pub common_save_size: Option<u64>,
    pub account_save_size: Option<u64>,
    pub boss_size: Option<u64>,
    pub common_boss_size: Option<u64>,
    pub account_boss_size: Option<u64>,
    pub network_use: Option<bool>,
    pub online_account_use: Option<bool>,
    pub age_ratings: HashMap<String, u8>,
}

/// Reads title metadata from `path`, dispatching by extension
/// (`.wua`, `.wud`/`.wux`) or by directory layout (loadiine vs NUS). A disc
/// image is decrypted with the key `key` resolves.
///
/// # Errors
/// Returns an error for an unsupported file extension, a folder whose TMD
/// belongs to the Wii or the 3DS, or one propagated from the chosen
/// source-specific reader.
pub fn read_info(path: &Path, key: &DiscKeySource) -> Result<WupInfo> {
    if path.is_file() {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        return match ext.as_str() {
            "wua" => read_wua(path),
            "wud" | "wux" => read_disc(path, key),
            other => Err(anyhow!(
                "wup info: unsupported file type .{other}; expected .wua, .wud, or .wux"
            )),
        };
    }

    let mut src = DirSource::new(path.to_path_buf());
    if let Some(loadiine) = detect_loadiine_from_source(&mut src)? {
        return read_loadiine(&mut src, loadiine, "loadiine");
    }
    reject_other_console_tmd(path)?;
    read_nus(path)
}

/// Rejects a folder whose TMD names a Wii or 3DS title, which the NUS
/// reader would otherwise misread as a Wii U one. A TMD that cannot be
/// read is left to the NUS reader to report.
fn reject_other_console_tmd(dir: &Path) -> Result<()> {
    let Some(tmd) = file_names(dir)
        .ok()
        .and_then(|names| pick_nus_names(&names).map(|nus| dir.join(nus.tmd)))
    else {
        return Ok(());
    };
    let (console, title_id) = match tmd_platform(&tmd) {
        Ok(Some((Platform::Ctr, title_id, _))) => ("3DS", title_id),
        Ok(Some((Platform::Rvl, title_id, _))) => ("Wii", title_id),
        _ => return Ok(()),
    };
    Err(anyhow!(
        "wup info: {} holds a {console} title ({title_id:016X}), not a Wii U title",
        dir.display()
    ))
}

/// Read title metadata directly from a WUD/WUX disc image. Resolves the
/// per-disc master key from `key`, finds the primary game partition, and
/// reuses the source-agnostic [`read_loadiine`] path over a
/// [`DiscMetaSource`].
fn read_disc(path: &Path, key: &DiscKeySource) -> Result<WupInfo> {
    let mut disc = open_disc(path).map_err(|e| anyhow!("wup info: open disc: {}", e))?;
    let key = resolve_disc_key(&mut *disc, key).map_err(|e| anyhow!("wup info: {}", e))?;
    let table = parse_partition_table(&mut *disc, &key)
        .map_err(|e| anyhow!("wup info: partition table: {}", e))?;
    let si = table
        .find_si()
        .cloned()
        .ok_or_else(|| anyhow!("wup info: disc has no SI partition"))?;
    let si_titles = parse_si_titles(&mut *disc, &si, &key)
        .map_err(|e| anyhow!("wup info: SI titles: {}", e))?;

    // Prefer the base game partition (title type 0x00050000) when a
    // disc bundles several game partitions (such as a system title sharing
    // the disc), falling back to the first GM partition that has a
    // matching SI ticket/TMD.
    let game_candidates: Vec<(usize, PartitionEntry)> = content_partitions_with_index(&table)
        .filter(|(i, p)| {
            matches!(p.kind, PartitionKind::Game) && find_matching_title(&si_titles, *i).is_some()
        })
        .map(|(i, p)| (i, p.clone()))
        .collect();
    let (game_index, game) = game_candidates
        .iter()
        .find(|(i, _)| {
            find_matching_title(&si_titles, *i)
                .map(|t| is_base_title_id(t.title_id))
                .unwrap_or(false)
        })
        .or_else(|| game_candidates.first())
        .cloned()
        .ok_or_else(|| anyhow!("wup info: disc has no game partition with a matching ticket"))?;

    let plan = build_partition_plan(&mut *disc, &game, game_index, &si_titles)
        .map_err(|e| anyhow!("wup info: {}", e))?
        .ok_or_else(|| anyhow!("wup info: SI has no ticket/TMD for {}", game.name))?;

    let title_id = plan.title_id;
    let title_version = plan.title_version as u32;
    let group_id = plan.tmd.group_id;
    let access_rights = plan.tmd.access_rights;
    let content_count = plan.tmd.contents.len();
    let total_content_size: u64 = plan.tmd.contents.iter().map(|c| c.size).sum();

    let bundled_titles: Vec<BundledTitle> = si_titles
        .iter()
        .map(|t| BundledTitle {
            title_id: t.title_id,
            title_id_hex: format!("{:016X}", t.title_id),
            title_type: title_type_name(t.title_id),
            title_version: WupTmd::parse(&t.tmd_bytes)
                .map(|m| m.title_version as u32)
                .unwrap_or(0),
            name: None,
        })
        .collect();

    let source_kind = format!("disc ({})", game.name);
    let loadiine = LoadiineTitle {
        dir: PathBuf::new(),
        title_id,
        title_version,
    };
    let source = PartitionContentSource::new(&mut *disc, plan.locations);
    let mut meta_src = DiscMetaSource::new(source, plan.title_key, plan.tmd, plan.fs);
    let mut info = read_loadiine(&mut meta_src, loadiine, &source_kind)?;
    // read_loadiine zeroes the TMD-derived counts; fill them from the disc TMD.
    info.group_id = group_id;
    info.access_rights = access_rights;
    info.content_count = content_count;
    info.total_content_size = total_content_size;
    info.bundled_titles = bundled_titles;
    info.disc_partitions = table
        .entries
        .iter()
        .map(disc_partition_from_entry)
        .collect();
    // The WUX reader opens only a header with SECTOR_SIZE sectors and a
    // whole number of them, so these are the header's own values.
    if is_wux_file(path) {
        info.wux = Some(WuxContainerInfo {
            sector_size: SECTOR_SIZE as u32,
            logical_size: disc.total_sectors() * SECTOR_SIZE as u64,
            stored_size: std::fs::metadata(path)?.len(),
        });
    }
    Ok(info)
}

/// Maps a parsed [`PartitionEntry`] from the disc TOC to its `info` output form.
fn disc_partition_from_entry(entry: &PartitionEntry) -> WupDiscPartition {
    WupDiscPartition {
        name: entry.name.clone(),
        kind: partition_kind_name(&entry.kind),
        start_sector: entry.start_sector,
    }
}

/// Clean display name for a [`PartitionKind`], avoiding Rust's `Debug`
/// wrapper (e.g. `Other("XX")`) on the wire.
fn partition_kind_name(kind: &PartitionKind) -> String {
    match kind {
        PartitionKind::SystemInstall => "SystemInstall".to_string(),
        PartitionKind::Game => "Game".to_string(),
        PartitionKind::Update => "Update".to_string(),
        PartitionKind::Dlc => "Dlc".to_string(),
        PartitionKind::Other(s) => s.clone(),
    }
}

fn read_wua(path: &Path) -> Result<WupInfo> {
    let mut reader =
        ZArchiveReader::open(path).map_err(|e| anyhow!("wup info: open .wua: {}", e))?;
    let titles = reader.top_level_names();
    let bundled = parse_bundled_titles(&mut reader, &titles);
    let title_dir = pick_primary_title_dir(&titles, &bundled)
        .ok_or_else(|| anyhow!("wup info: .wua archive contains no titles"))?;

    let source_kind = if titles.len() > 1 {
        format!("wua ({} titles, showing {})", titles.len(), title_dir)
    } else {
        format!("wua ({})", title_dir)
    };

    // An update or DLC folder holds only the files it changes, so
    // meta.xml and cos.xml may be absent; app.xml is always rewritten.
    let mut src = WuaSource::new(&mut reader, &title_dir);
    let app = read_app_xml(&mut src)?;
    let loadiine = LoadiineTitle {
        dir: PathBuf::new(),
        title_id: app.title_id,
        title_version: app.title_version,
    };
    let mut info = read_loadiine(&mut src, loadiine, &source_kind)?;
    // The TMD only adds fields, so one that cannot be read is reported
    // next to the app.xml fields instead of failing the read.
    match src.read("code/title.tmd").and_then(|bytes| {
        bytes
            .map(|b| WupTmd::parse(&b).map_err(Into::into))
            .transpose()
    }) {
        Ok(Some(tmd)) => {
            info.group_id = tmd.group_id;
            info.access_rights = tmd.access_rights;
            info.content_count = tmd.contents.len();
            // The sizes are the archive's word, so the sum saturates.
            info.total_content_size = tmd
                .contents
                .iter()
                .fold(0u64, |sum, c| sum.saturating_add(c.size));
        }
        Ok(None) => {}
        Err(e) => info.warnings.push(format!("code/title.tmd: {e:#}")),
    }
    info.update_version = bundled
        .iter()
        .filter(|t| t.title_id != info.title_id && is_update_title_id(t.title_id))
        .map(|t| t.title_version)
        .max();
    info.bundled_titles = bundled;
    Ok(info)
}

/// Bundled `.wua` titles whose `meta.xml` is read for a name. Each read can
/// decompress up to the metadata cap, and a crafted archive can list many
/// titles sharing one file, so the rest are listed without a name.
const MAX_NAMED_BUNDLED_TITLES: usize = 16;

fn parse_bundled_titles(reader: &mut ZArchiveReader, top_level: &[String]) -> Vec<BundledTitle> {
    let mut out = Vec::with_capacity(top_level.len());
    for name in top_level {
        let Some((tid_hex, version_str)) = name.split_once("_v") else {
            continue;
        };
        if tid_hex.len() != 16 {
            continue;
        }
        let Ok(title_id) = u64::from_str_radix(tid_hex, 16) else {
            continue;
        };
        let Ok(title_version) = version_str.parse::<u32>() else {
            continue;
        };
        out.push(BundledTitle {
            title_id,
            title_id_hex: format!("{:016X}", title_id),
            title_type: title_type_name(title_id),
            title_version,
            name: (out.len() < MAX_NAMED_BUNDLED_TITLES)
                .then(|| bundled_title_name(&mut WuaSource::new(reader, name)))
                .flatten(),
        });
    }
    out
}

/// English-first long name from a bundled title's `meta/meta.xml`, or
/// `None` when the title has none or it cannot be read.
fn bundled_title_name(src: &mut dyn MetaSource) -> Option<String> {
    let meta = src
        .read("meta/meta.xml")
        .and_then(|bytes| bytes.map(|b| MetaXml::from_bytes(&b)).transpose());
    match meta {
        Ok(meta) => meta?.long_names.primary().map(str::to_string),
        Err(e) => {
            log::warn!("wup info: read bundled meta/meta.xml failed: {}", e);
            None
        }
    }
}

fn pick_primary_title_dir(top_level: &[String], bundled: &[BundledTitle]) -> Option<String> {
    // Pick the base title over Update/DLC so the bundled-update info
    // still describes the actual game when an archive packs all three.
    let preferred = bundled
        .iter()
        .find(|t| is_base_title_id(t.title_id))
        .map(|t| format!("{:016x}_v{}", t.title_id, t.title_version));
    if let Some(name) = preferred
        && top_level.iter().any(|n| n == &name)
    {
        return Some(name);
    }
    top_level.iter().find(|n| !n.is_empty()).cloned()
}

fn is_base_title_id(title_id: u64) -> bool {
    let high = (title_id >> 32) as u32;
    matches!(high, 0x00050000 | 0x00050002)
}

fn is_update_title_id(title_id: u64) -> bool {
    let high = (title_id >> 32) as u32;
    high == 0x0005000E
}

fn read_loadiine(
    src: &mut dyn MetaSource,
    loadiine: LoadiineTitle,
    source_kind: &str,
) -> Result<WupInfo> {
    let app = read_app_xml(src)?;
    let meta = src
        .read("meta/meta.xml")?
        .map(|bytes| MetaXml::from_bytes(&bytes).context("wup info: parse meta/meta.xml"))
        .transpose()?;

    let image = read_meta_image(src, "meta/iconTex.tga");
    let background = read_meta_image(src, "meta/bootTvTex.tga");

    let title_id = loadiine.title_id;
    Ok(WupInfo {
        title_id,
        title_id_hex: format!("{:016X}", title_id),
        title_type: title_type_name(title_id),
        content_kind: content_kind_from_title_id(title_id),
        title_version: loadiine.title_version,
        group_id: 0,
        access_rights: 0,
        content_count: 0,
        total_content_size: 0,
        os_version: app.os_version,
        sdk_version: app.sdk_version,
        meta: meta.map(meta_info_from_parsed),
        source_kind: source_kind.to_string(),
        bundled_titles: Vec::new(),
        update_version: None,
        image,
        background,
        disc_partitions: Vec::new(),
        warnings: Vec::new(),
        wux: None,
    })
}

fn read_app_xml(src: &mut dyn MetaSource) -> Result<AppXml> {
    let bytes = src
        .read("code/app.xml")?
        .ok_or_else(|| anyhow!("wup info: code/app.xml missing"))?;
    AppXml::from_bytes(&bytes, Path::new("code/app.xml")).context("wup info: parse code/app.xml")
}

fn read_meta_image(src: &mut dyn MetaSource, path: &str) -> Option<Image> {
    let bytes = match src.read(path) {
        Ok(Some(b)) => b,
        Ok(None) => return None,
        Err(e) => {
            log::warn!("wup info: read {} failed: {}", path, e);
            return None;
        }
    };
    match decode_meta_tga(&bytes) {
        Ok(img) => Some(img),
        Err(e) => {
            log::warn!("wup info: decode {} failed: {}", path, e);
            None
        }
    }
}

fn detect_loadiine_from_source(src: &mut dyn MetaSource) -> Result<Option<LoadiineTitle>> {
    if !src.exists("meta/meta.xml")?
        || !src.exists("code/app.xml")?
        || !src.exists("code/cos.xml")?
    {
        return Ok(None);
    }
    let app_bytes = src
        .read("code/app.xml")?
        .ok_or_else(|| anyhow!("wup info: code/app.xml went missing"))?;
    let parsed = AppXml::from_bytes(&app_bytes, Path::new("code/app.xml"))?;
    Ok(Some(LoadiineTitle {
        dir: PathBuf::new(),
        title_id: parsed.title_id,
        title_version: parsed.title_version,
    }))
}

fn read_nus(dir: &Path) -> Result<WupInfo> {
    let mut src = NusSource::open(dir).context("wup info: open NUS source")?;

    let title_id = src.tmd().title_id;
    let title_version = src.tmd().title_version as u32;
    let group_id = src.tmd().group_id;
    let access_rights = src.tmd().access_rights;
    let content_count = src.tmd().contents.len();
    // The sizes are the TMD's word, so the sum saturates.
    let total_content_size = src
        .tmd()
        .contents
        .iter()
        .fold(0u64, |sum, c| sum.saturating_add(c.size));

    // The TMD fields stand on their own, so a metadata file that fails to
    // decrypt or parse is reported next to them instead of failing the read.
    let mut warnings = Vec::new();
    let meta = match src
        .read("meta/meta.xml")
        .and_then(|bytes| bytes.map(|b| MetaXml::from_bytes(&b)).transpose())
    {
        Ok(meta) => meta.map(meta_info_from_parsed),
        Err(e) => {
            warnings.push(format!("meta/meta.xml: {e:#}"));
            None
        }
    };
    let app = match src.read("code/app.xml").and_then(|bytes| {
        bytes
            .map(|b| AppXml::from_bytes(&b, Path::new("code/app.xml")).map_err(Into::into))
            .transpose()
    }) {
        Ok(app) => app,
        Err(e) => {
            warnings.push(format!("code/app.xml: {e:#}"));
            None
        }
    };

    let image = read_meta_image(&mut src, "meta/iconTex.tga");
    let background = read_meta_image(&mut src, "meta/bootTvTex.tga");

    Ok(WupInfo {
        title_id,
        title_id_hex: format!("{:016X}", title_id),
        title_type: title_type_name(title_id),
        content_kind: content_kind_from_title_id(title_id),
        title_version,
        group_id,
        access_rights,
        content_count,
        total_content_size,
        os_version: app.as_ref().and_then(|a| a.os_version),
        sdk_version: app.as_ref().and_then(|a| a.sdk_version),
        meta,
        source_kind: "nus".to_string(),
        bundled_titles: Vec::new(),
        update_version: None,
        image,
        background,
        disc_partitions: Vec::new(),
        warnings,
        wux: None,
    })
}

fn title_type_name(title_id: u64) -> String {
    let high = (title_id >> 32) as u32;
    match high {
        0x00050000 => "Game".to_string(),
        0x00050002 => "Demo".to_string(),
        0x0005000C => "DLC".to_string(),
        0x0005000E => "Update".to_string(),
        0x00050010 => "System".to_string(),
        other => format!("Unknown(0x{:08X})", other),
    }
}

/// Maps a title ID's high word to the shared content vocabulary; `None`
/// for system titles and any other high word not in this table.
pub(crate) fn content_kind_from_title_id(title_id: u64) -> Option<ContentKind> {
    let high = (title_id >> 32) as u32;
    match high {
        0x00050000 => Some(ContentKind::Game),
        0x00050002 => Some(ContentKind::Demo),
        0x0005000C => Some(ContentKind::Dlc),
        0x0005000E => Some(ContentKind::Update),
        _ => None,
    }
}

/// Maps parsed metadata, treating invalid company-code prefixes as unknown makers.
fn meta_info_from_parsed(meta: MetaXml) -> WupMetaInfo {
    let region_names = meta.region.map(region_mask_names).unwrap_or_default();
    let age_ratings = meta
        .age_ratings
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    let company_name = meta
        .company_code
        .as_deref()
        .and_then(|c| {
            let trimmed = c.trim();
            trimmed
                .get(..2)
                .and_then(crate::util::maker_codes::lookup_maker)
        })
        .map(|s| s.to_string());

    WupMetaInfo {
        long_names: meta.long_names,
        short_names: meta.short_names,
        publishers: meta.publishers,
        product_code: meta.product_code,
        company_code: meta.company_code,
        company_name,
        region: meta.region,
        region_names,
        title_id: meta.title_id,
        os_version: meta.os_version,
        app_size: meta.app_size,
        group_id: meta.group_id,
        boss_id: meta.boss_id,
        mastering_date: meta.mastering_date,
        content_platform: meta.content_platform,
        logo_type: meta.logo_type,
        app_launch_type: meta.app_launch_type,
        invisible_flag: meta.invisible_flag,
        no_managed_flag: meta.no_managed_flag,
        eula_version: meta.eula_version,
        drc_use: meta.drc_use,
        e_manual: meta.e_manual,
        e_manual_version: meta.e_manual_version,
        ext_dev_nunchaku: meta.ext_dev_nunchaku,
        ext_dev_classic: meta.ext_dev_classic,
        ext_dev_urcc: meta.ext_dev_urcc,
        ext_dev_board: meta.ext_dev_board,
        ext_dev_usb_keyboard: meta.ext_dev_usb_keyboard,
        ext_dev_etc: meta.ext_dev_etc,
        ext_dev_etc_name: meta.ext_dev_etc_name,
        save_size: meta.save_size,
        common_save_size: meta.common_save_size,
        account_save_size: meta.account_save_size,
        boss_size: meta.boss_size,
        common_boss_size: meta.common_boss_size,
        account_boss_size: meta.account_boss_size,
        network_use: meta.network_use,
        online_account_use: meta.online_account_use,
        age_ratings,
    }
}

fn region_mask_names(mask: u32) -> Vec<String> {
    if mask == 0xFFFFFFFF || mask == 0x7FFFFFFF {
        return vec!["RegionFree".to_string()];
    }
    let mut out = Vec::new();
    if mask & 0x01 != 0 {
        out.push("Japan".to_string());
    }
    if mask & 0x02 != 0 {
        out.push("USA".to_string());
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nintendo::wup::meta_image::tests::build_minimal_bgra_tga;

    #[test]
    fn meta_info_from_parsed_handles_unicode_company_codes() {
        for (code, expected) in [("€", None), ("é1", None), ("01", Some("Nintendo"))] {
            let meta = MetaXml {
                company_code: Some(code.to_string()),
                ..Default::default()
            };
            let mapped = meta_info_from_parsed(meta);
            assert_eq!(mapped.company_name.as_deref(), expected, "{code}");
            assert_eq!(mapped.company_code.as_deref(), Some(code));
        }
    }

    #[test]
    fn disc_partition_from_entry_maps_fields() {
        let entry = PartitionEntry {
            name: "GM_LAYOUT_0".to_string(),
            start_sector: 0x1234,
            kind: PartitionKind::Game,
        };
        let mapped = disc_partition_from_entry(&entry);
        assert_eq!(mapped.name, "GM_LAYOUT_0");
        assert_eq!(mapped.kind, "Game");
        assert_eq!(mapped.start_sector, 0x1234);
    }

    #[test]
    fn content_kind_from_title_id_maps_known_and_unmapped_high_words() {
        assert_eq!(
            content_kind_from_title_id(0x0005000E00050000),
            Some(ContentKind::Update)
        );
        assert_eq!(content_kind_from_title_id(0x0005001000050000), None);
    }

    #[test]
    fn read_info_takes_background_from_boot_tv_tex() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("meta")).expect("meta dir");
        std::fs::create_dir_all(root.join("code")).expect("code dir");
        std::fs::write(root.join("meta/meta.xml"), b"<menu/>").expect("write meta.xml");
        std::fs::write(
            root.join("code/app.xml"),
            b"<app><title_id>0005000010102000</title_id><title_version>0020</title_version></app>",
        )
        .expect("write app.xml");
        std::fs::write(root.join("code/cos.xml"), b"<cos/>").expect("write cos.xml");

        let info = read_info(root, &DiscKeySource::default()).expect("read info");
        assert!(info.background.is_none());

        std::fs::write(
            root.join("meta/bootTvTex.tga"),
            build_minimal_bgra_tga(1280, 720),
        )
        .expect("write bootTvTex.tga");
        let info = read_info(root, &DiscKeySource::default()).expect("read info");
        let background = info.background.expect("bootTvTex.tga");
        assert_eq!((background.width, background.height), (1280, 720));
        assert!(info.image.is_none());
    }

    fn app_xml(title_id: u64, version: u16) -> String {
        format!(
            "<app><title_id>{title_id:016X}</title_id><title_version>{version:04X}</title_version></app>"
        )
    }

    /// Writes a `.wua` holding `files`, each a `(path, bytes)` pair.
    fn write_wua(path: &Path, files: &[(String, Vec<u8>)]) {
        let mut writer = crate::zar::ZarWriter::new(std::fs::File::create(path).unwrap(), 1)
            .expect("zar writer");
        for (name, bytes) in files {
            writer.start_file(name).expect("start file");
            writer.append_data(bytes).expect("append");
        }
        writer.finish().expect("finish wua");
    }

    #[test]
    fn read_wua_reads_an_update_or_dlc_without_meta_xml() {
        use crate::nintendo::wup::models::tmd::{WUP_TMD_CONTENT_ENTRY_SIZE, WUP_TMD_HEADER_SIZE};

        let dir = tempfile::tempdir().unwrap();
        for (title_id, version) in [
            (0x0005_000E_1010_2000u64, 32u16),
            (0x0005_000C_1010_2000, 16),
        ] {
            let folder = format!("{title_id:016x}_v{version}");
            let mut tmd = vec![0u8; WUP_TMD_HEADER_SIZE + WUP_TMD_CONTENT_ENTRY_SIZE];
            tmd[0x18C..0x194].copy_from_slice(&title_id.to_be_bytes());
            tmd[0x198..0x19A].copy_from_slice(&0x1234u16.to_be_bytes());
            tmd[0x1DE..0x1E0].copy_from_slice(&1u16.to_be_bytes());
            tmd[WUP_TMD_HEADER_SIZE + 8..WUP_TMD_HEADER_SIZE + 16]
                .copy_from_slice(&0x8000u64.to_be_bytes());
            let wua = dir.path().join(format!("{folder}.wua"));
            write_wua(
                &wua,
                &[
                    (
                        format!("{folder}/code/app.xml"),
                        app_xml(title_id, version).into_bytes(),
                    ),
                    (format!("{folder}/code/title.tmd"), tmd),
                    (format!("{folder}/content/data.bin"), vec![0x42; 16]),
                ],
            );

            let info = read_info(&wua, &DiscKeySource::default()).expect("read wua");
            assert_eq!(info.title_id, title_id);
            assert_eq!(info.title_version, u32::from(version));
            assert!(info.meta.is_none());
            assert_eq!(info.update_version, None);
            assert_eq!(info.group_id, 0x1234);
            assert_eq!(info.content_count, 1);
            assert_eq!(info.total_content_size, 0x8000);
            assert_eq!(info.bundled_titles.len(), 1);
            assert_eq!(info.bundled_titles[0].name, None);
        }
    }

    #[test]
    fn read_wua_lists_the_bundled_update_version_and_names() {
        use crate::nintendo::wup::compress::{TitleInput, WupCompressOptions, compress_titles};

        let dir = tempfile::tempdir().unwrap();
        let base_id = 0x0005_0000_1010_2000u64;
        let update_id = 0x0005_000E_1010_2000u64;
        let mut inputs = Vec::new();
        for (title_id, version, meta) in [
            (
                base_id,
                0u16,
                "<menu><longname_en>Test Game</longname_en></menu>",
            ),
            (update_id, 48, "<menu/>"),
        ] {
            let root = dir.path().join(format!("{title_id:016x}"));
            std::fs::create_dir_all(root.join("meta")).unwrap();
            std::fs::create_dir_all(root.join("code")).unwrap();
            std::fs::write(root.join("meta/meta.xml"), meta).unwrap();
            std::fs::write(root.join("code/app.xml"), app_xml(title_id, version)).unwrap();
            std::fs::write(root.join("code/cos.xml"), b"<cos/>").unwrap();
            inputs.push(TitleInput::auto(root));
        }
        let wua = dir.path().join("bundle.wua");
        compress_titles(
            &inputs,
            &wua,
            WupCompressOptions::default(),
            &crate::util::NoProgress,
        )
        .expect("compress");

        let info = read_info(&wua, &DiscKeySource::default()).expect("read wua");
        assert_eq!(info.title_id, base_id);
        assert_eq!(info.update_version, Some(48));
        let listed: Vec<_> = info
            .bundled_titles
            .iter()
            .map(|t| (t.title_id, t.title_version, t.name.as_deref()))
            .collect();
        assert!(
            listed.contains(&(base_id, 0, Some("Test Game"))),
            "{listed:?}"
        );
        assert!(listed.contains(&(update_id, 48, None)), "{listed:?}");
    }

    #[test]
    fn read_wua_reports_an_unreadable_title_tmd_and_keeps_app_xml() {
        let dir = tempfile::tempdir().unwrap();
        let title_id = 0x0005_000E_1010_2000u64;
        let folder = format!("{title_id:016x}_v32");
        let wua = dir.path().join("update.wua");
        write_wua(
            &wua,
            &[
                (
                    format!("{folder}/code/app.xml"),
                    app_xml(title_id, 32).into_bytes(),
                ),
                (format!("{folder}/code/title.tmd"), vec![0u8; 16]),
            ],
        );

        let info = read_info(&wua, &DiscKeySource::default()).expect("read wua");
        assert_eq!(info.title_id, title_id);
        assert_eq!(info.title_version, 32);
        assert_eq!(info.content_count, 0);
        assert_eq!(info.warnings.len(), 1, "{:?}", info.warnings);
        assert!(info.warnings[0].starts_with("code/title.tmd"));
    }

    #[test]
    fn read_wua_saturates_the_content_sizes_of_its_title_tmd() {
        use crate::nintendo::wup::models::tmd::{WUP_TMD_CONTENT_ENTRY_SIZE, WUP_TMD_HEADER_SIZE};

        let dir = tempfile::tempdir().unwrap();
        let title_id = 0x0005_000E_1010_2000u64;
        let folder = format!("{title_id:016x}_v32");
        let mut tmd = vec![0u8; WUP_TMD_HEADER_SIZE + 2 * WUP_TMD_CONTENT_ENTRY_SIZE];
        tmd[0x18C..0x194].copy_from_slice(&title_id.to_be_bytes());
        tmd[0x1DE..0x1E0].copy_from_slice(&2u16.to_be_bytes());
        for i in 0..2 {
            let at = WUP_TMD_HEADER_SIZE + i * WUP_TMD_CONTENT_ENTRY_SIZE + 8;
            tmd[at..at + 8].copy_from_slice(&(u64::MAX - 1).to_be_bytes());
        }
        let wua = dir.path().join("update.wua");
        write_wua(
            &wua,
            &[
                (
                    format!("{folder}/code/app.xml"),
                    app_xml(title_id, 32).into_bytes(),
                ),
                (format!("{folder}/code/title.tmd"), tmd),
            ],
        );

        let info = read_info(&wua, &DiscKeySource::default()).expect("read wua");
        assert_eq!(info.content_count, 2);
        assert_eq!(info.total_content_size, u64::MAX);
    }

    #[test]
    fn read_wua_names_only_the_first_bundled_titles() {
        let dir = tempfile::tempdir().unwrap();
        let meta = b"<menu><longname_en>Test Game</longname_en></menu>".to_vec();
        let mut files = Vec::new();
        for i in 0..=MAX_NAMED_BUNDLED_TITLES as u64 {
            let title_id = 0x0005_000C_1010_2000 + i;
            let folder = format!("{title_id:016x}_v0");
            files.push((
                format!("{folder}/code/app.xml"),
                app_xml(title_id, 0).into_bytes(),
            ));
            files.push((format!("{folder}/meta/meta.xml"), meta.clone()));
        }
        let wua = dir.path().join("dlc.wua");
        write_wua(&wua, &files);

        let info = read_info(&wua, &DiscKeySource::default()).expect("read wua");
        assert_eq!(info.bundled_titles.len(), MAX_NAMED_BUNDLED_TITLES + 1);
        let named = info
            .bundled_titles
            .iter()
            .filter(|t| t.name.is_some())
            .count();
        assert_eq!(named, MAX_NAMED_BUNDLED_TITLES);
    }

    // The fixture's ticket is encrypted under the embedded common key.
    #[cfg(feature = "embedded-keys")]
    #[test]
    fn read_nus_reads_app_xml_like_its_decrypted_folder() {
        use crate::nintendo::wup::nus::decrypt::decrypt_nus_title;
        use crate::nintendo::wup::test_fixtures::{
            TEST_OS_VERSION, TEST_SDK_VERSION, WupTicketMode, write_wup_cdn_title,
        };

        let dir = tempfile::tempdir().unwrap();
        let nus = dir.path().join("nus");
        write_wup_cdn_title(&nus, 0x0005_0000_1010_2000, WupTicketMode::Ticket, false);
        let loadiine = dir.path().join("loadiine");
        decrypt_nus_title(&nus, &loadiine, &crate::util::NoProgress).expect("decrypt");

        let key = DiscKeySource::default();
        let from_nus = read_info(&nus, &key).expect("read nus");
        let from_loadiine = read_info(&loadiine, &key).expect("read loadiine");
        assert_eq!(from_nus.os_version, Some(TEST_OS_VERSION));
        assert_eq!(from_nus.sdk_version, Some(TEST_SDK_VERSION));
        assert_eq!(from_nus.os_version, from_loadiine.os_version);
        assert_eq!(from_nus.sdk_version, from_loadiine.sdk_version);
        assert!(from_nus.warnings.is_empty(), "{:?}", from_nus.warnings);
    }

    // Opening a ticketless title derives its key from the embedded common key.
    #[cfg(feature = "embedded-keys")]
    #[test]
    fn read_nus_reports_unreadable_metadata_and_keeps_the_tmd_fields() {
        use crate::nintendo::wup::test_fixtures::{WupTicketMode, write_wup_cdn_title};

        let dir = tempfile::tempdir().unwrap();
        // The contents are under a key the derived title key does not match.
        write_wup_cdn_title(
            dir.path(),
            0x0005_0000_1010_2000,
            WupTicketMode::NoTicketOtherKey,
            false,
        );

        let info = read_info(dir.path(), &DiscKeySource::default()).expect("read nus");
        assert_eq!(info.title_id, 0x0005_0000_1010_2000);
        assert_eq!(info.content_count, 2);
        assert!(info.meta.is_none() && info.os_version.is_none());
        assert_eq!(info.warnings.len(), 2, "{:?}", info.warnings);
        assert!(info.warnings[0].starts_with("meta/meta.xml"));
        assert!(info.warnings[1].starts_with("code/app.xml"));
    }

    // The disc's ticket is encrypted under the embedded common key.
    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn read_disc_shows_wux_container_details() {
        use crate::nintendo::wup::disc::wud_to_wux;
        use crate::nintendo::wup::test_fixtures::write_wup_test_wud;
        use crate::util::{CancelToken, NoProgress};

        const DISC_KEY: [u8; 16] = [0x3C; 16];
        let dir = tempfile::tempdir().unwrap();
        let wud = dir.path().join("game.wud");
        write_wup_test_wud(&wud, 0x0005_0000_1010_2000, &DISC_KEY);
        let wux = dir.path().join("game.wux");
        wud_to_wux(&NoProgress, wud.clone(), wux.clone(), CancelToken::new())
            .await
            .expect("to wux");
        std::fs::write(dir.path().join("game.key"), DISC_KEY).unwrap();

        let info = read_info(&wux, &DiscKeySource::new(&wux, &wux, None)).expect("read wux");
        assert_eq!(info.title_id, 0x0005_0000_1010_2000);
        let container = info.wux.expect("wux details");
        assert_eq!(container.sector_size, SECTOR_SIZE as u32);
        assert_eq!(
            container.logical_size,
            std::fs::metadata(&wud).unwrap().len()
        );
        assert_eq!(
            container.stored_size,
            std::fs::metadata(&wux).unwrap().len()
        );

        let info = read_info(&wud, &DiscKeySource::new(&wud, &wud, None)).expect("read wud");
        assert!(info.wux.is_none());
    }

    // The fixtures encrypt their tickets under the embedded common keys.
    #[cfg(feature = "embedded-keys")]
    #[test]
    fn wii_and_3ds_cdn_folders_never_read_as_wii_u() {
        use crate::info::{InfoOptions, InfoResult};
        use crate::nintendo::ctr::test_fixtures::write_encrypted_cdn_title;
        use crate::nintendo::rvl::test_fixtures::{WiiTicketMode, write_wii_cdn_title};

        let dir = tempfile::tempdir().unwrap();
        let wii = dir.path().join("wii");
        write_wii_cdn_title(&wii, 0x0001_0001_5241_4241, WiiTicketMode::Ticket);
        let ctr = dir.path().join("ctr");
        write_encrypted_cdn_title(&ctr, 0x0004_0000_0012_3400, 0, true);

        for (folder, console) in [(&wii, "Wii"), (&ctr, "3DS")] {
            let err = read_info(folder, &DiscKeySource::default()).unwrap_err();
            assert!(
                err.to_string()
                    .contains(&format!("holds a {console} title")),
                "{err}"
            );
            let result = crate::info::read_info(folder, &InfoOptions::default());
            assert!(
                !matches!(result, Ok(InfoResult::Wup(_))),
                "{console}: {result:?}"
            );
        }
    }
}
