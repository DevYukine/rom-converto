//! PSN `.pkg` packages for PSP, PS3, and PS Vita: big-endian header and
//! plaintext metadata for [`read_info`], plus AES-128-CTR item extraction
//! in [`extract`].
//!
//! All three consoles are end-of-life and their package keys are long
//! published, so they are embedded here with the `embedded-keys` feature.
//! Key selection and derivation
//! follow the reference package implementation: PS3 packages always use
//! the PS3 key, PSP/Vita key type 1 uses the PSP key directly, and types
//! 2 to 4 derive the CTR key by AES-ECB encrypting the header's
//! `pkg_data_iv` under the matching Vita key.

use std::collections::HashSet;
use std::fs::File;
use std::io;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use aes::Aes128;
use aes::cipher::{BlockCipherEncrypt, KeyInit, KeyIvInit, StreamCipher, StreamCipherSeek};
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use super::{nonpdrm, pfs};
use crate::info::{ContentKind, Image};
use crate::keys::console::{ConsoleKey, key};
use crate::util::ProgressReporter;
use crate::util::bytes::{u16_be, u32_be, u64_be};
use crate::util::embedded_keys::{EmbeddedKey, embedded_key};
use crate::util::extent_end;
use crate::util::sfo::Sfo;

type Aes128Ctr = ctr::Ctr128BE<Aes128>;

const PKG_MAGIC: u32 = 0x7F50_4B47;
/// The header plus its extended block; the key index lives at 0xE7.
const HEADER_LEN: usize = 0x100;
const ITEM_LEN: u64 = 32;
const CHUNK: usize = 1 << 20;

/// Cap on the plaintext `PARAM.SFO` pulled from the metadata region.
const MAX_SFO_BYTES: u32 = 1 << 20;
/// Cap on a single item name, which the format keeps short.
const MAX_NAME_BYTES: u32 = 4096;
/// Cap on the metadata entry count, to bound a corrupt header's loop.
const MAX_META_COUNT: u32 = 4096;
/// Cap on an `icon0.png` or `pic0.png` item read out of an untrusted package.
const MAX_ICON_BYTES: u64 = 4 << 20;
/// Cap on a `sce_pfs` database read out of an untrusted package. These grow
/// with the file count, so they need far more headroom than an icon.
const MAX_PFS_DB_BYTES: u64 = 64 << 20;

pub(crate) const PKG_PS3_KEY: EmbeddedKey<[u8; 16]> = embedded_key!([
    0x2e, 0x7b, 0x71, 0xd7, 0xc9, 0xc9, 0xa1, 0x4e, 0xa3, 0x22, 0x1f, 0x18, 0x88, 0x28, 0xb8, 0xf8,
]);
pub(crate) const PKG_PSP_KEY: EmbeddedKey<[u8; 16]> = embedded_key!([
    0x07, 0xf2, 0xc6, 0x82, 0x90, 0xb5, 0x0d, 0x2c, 0x33, 0x81, 0x8d, 0x70, 0x9b, 0x60, 0xe6, 0x2b,
]);
pub(crate) const PKG_VITA_2: EmbeddedKey<[u8; 16]> = embedded_key!([
    0xe3, 0x1a, 0x70, 0xc9, 0xce, 0x1d, 0xd7, 0x2b, 0xf3, 0xc0, 0x62, 0x29, 0x63, 0xf2, 0xec, 0xcb,
]);
pub(crate) const PKG_VITA_3: EmbeddedKey<[u8; 16]> = embedded_key!([
    0x42, 0x3a, 0xca, 0x3a, 0x2b, 0xd5, 0x64, 0x9f, 0x96, 0x86, 0xab, 0xad, 0x6f, 0xd8, 0x80, 0x1f,
]);
pub(crate) const PKG_VITA_4: EmbeddedKey<[u8; 16]> = embedded_key!([
    0xaf, 0x07, 0xfd, 0x59, 0x65, 0x25, 0x27, 0xba, 0xf1, 0x33, 0x89, 0x66, 0x8b, 0x17, 0xd9, 0xea,
]);

fn ps3_pkg_key() -> EmbeddedKey<[u8; 16]> {
    key(ConsoleKey::Ps3PkgKey, PKG_PS3_KEY)
}

/// Console family a PSN `.pkg` targets.
///
/// Derived from the header's `pkg_type` field (1 for PS3, 2 for PSP or
/// Vita) and, for type 2, whether the metadata content type is one of the
/// PSX/PSP-style codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub enum PkgPlatform {
    Ps3,
    Psp,
    #[default]
    Vita,
}

/// Metadata read from a `.pkg` header and its plaintext metadata block.
/// Every field here is readable without any key.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct PkgInfo {
    pub content_id: String,
    pub pkg_revision: u16,
    pub pkg_type: u16,
    /// Console family this package targets.
    #[serde(default)]
    pub platform: PkgPlatform,
    /// Raw metadata content type, as stored.
    pub content_type: u32,
    /// Human label for [`PkgInfo::content_type`], when the code is known.
    pub content_type_label: Option<String>,
    /// Normalized content category: from the `PARAM.SFO` `CATEGORY` when
    /// present, otherwise a best-effort guess from [`PkgInfo::content_type`].
    #[serde(default)]
    pub content_kind: Option<ContentKind>,
    /// `CATEGORY` from the package's plaintext `PARAM.SFO`.
    pub category: Option<String>,
    pub title: Option<String>,
    pub title_id: Option<String>,
    /// `APP_VER` from the package's `PARAM.SFO`.
    #[serde(default)]
    pub app_ver: Option<String>,
    /// `VERSION`, or `DISC_VERSION` on PSP.
    #[serde(default)]
    pub version: Option<String>,
    /// Minimum system software: `PS3_SYSTEM_VER`, `PSP_SYSTEM_VER` or the
    /// Vita `PSP2_DISP_VER`.
    #[serde(default)]
    pub system_ver: Option<String>,
    /// `icon0.png` (PSP/PS3 `ICON0.PNG` or Vita `sce_sys/icon0.png`),
    /// decrypted and decoded best-effort; `None` on any read or decode
    /// failure.
    #[serde(default)]
    pub icon: Option<Image>,
    /// `sce_sys/pic0.png`, the Vita LiveArea background. `None` for the
    /// other platforms, and whenever the image cannot be recovered.
    #[serde(default)]
    pub background: Option<Image>,
    pub item_count: u32,
    pub total_size: u64,
    pub data_offset: u64,
    pub data_size: u64,
    /// Key index from header byte 0xE7, masked to three bits.
    pub key_type: u8,
    pub drm_type: Option<u32>,
    pub package_flags: Option<u32>,
    /// Every metadata entry id seen, in file order.
    pub meta_ids: Vec<u32>,
}

/// One entry of the package's item table.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PkgItem {
    pub name: String,
    pub name_offset: u64,
    pub name_size: u32,
    /// Offset of the item's data, relative to the encrypted data region.
    pub data_offset: u64,
    pub data_size: u64,
    pub is_dir: bool,
}

/// Fields parsed straight out of the fixed header.
struct Header {
    revision: u16,
    pkg_type: u16,
    meta_offset: u64,
    meta_count: u32,
    item_count: u32,
    total_size: u64,
    data_offset: u64,
    data_size: u64,
    content_id: String,
    iv: [u8; 16],
    key_type: u8,
}

/// Metadata entries the extractor and the info reader care about.
#[derive(Default)]
struct Meta {
    content_type: u32,
    drm_type: Option<u32>,
    package_flags: Option<u32>,
    items_offset: u64,
    sfo_offset: u64,
    sfo_size: u32,
    ids: Vec<u32>,
}

/// Reads the header and plaintext metadata of the `.pkg` file at `path`.
pub fn read_info(path: &Path) -> Result<PkgInfo> {
    let mut file =
        File::open(path).with_context(|| format!("vita pkg info: open {}", path.display()))?;
    let pkg_size = file.metadata()?.len();
    let header = read_header(&mut file, path)?;
    let meta = read_meta(&mut file, &header)?;
    let platform = classify_platform(header.pkg_type, meta.content_type);
    let (items, truncated) = derive_key(header.key_type, &header.iv, platform)
        .and_then(|key| read_items(&mut file, &header, &meta, &key, pkg_size, true, None))
        .unwrap_or_default();
    // Artwork and item-backed metadata share this one decoded package index.
    // Keep it alive through all best-effort lookups below.
    // Vita artwork sits under PFS; the package-layer read only helps when
    // the entry is stored unencrypted, so it runs as the fallback there.
    let (icon, background) = if platform == PkgPlatform::Vita {
        let (icon, background) =
            read_vita_pfs_art(&mut file, &header, &items, path).unwrap_or_default();
        let icon = icon.or_else(|| read_icon(&mut file, &header, &items));
        (icon, background)
    } else {
        // PSP and PS3 packages keep ICON0.PNG and the PIC0/PIC1 backdrop as
        // plaintext top-level items, no PFS layer. PIC1 is the full-screen
        // backdrop; PIC0 is the smaller window art some titles ship instead.
        let icon = read_icon(&mut file, &header, &items);
        let background = read_png_item(&mut file, &header, &items, "pic1.png")
            .or_else(|| read_png_item(&mut file, &header, &items, "pic0.png"));
        (icon, background)
    };

    // PSP and PS3 packages carry no metadata-region SFO; the title lives in
    // a plaintext top-level PARAM.SFO item instead. Read it here, before
    // `header`/`meta` are partially moved into the struct below. Vita keeps
    // its copy PFS encrypted, so only the metadata SFO is trusted there. A
    // truncated scan (a bad record stopped the table read early) drops the
    // SFO item for byte parity with a full strict parse, even though the
    // record it stopped on may have come after PARAM.SFO in the table.
    let item_sfo = (platform != PkgPlatform::Vita && !truncated)
        .then(|| {
            read_named_item_bytes(
                &mut file,
                &header,
                &items,
                "PARAM.SFO",
                MAX_SFO_BYTES as u64,
            )
        })
        .flatten()
        .and_then(|bytes| Sfo::parse(&bytes).ok());

    let mut info = PkgInfo {
        content_id: header.content_id,
        pkg_revision: header.revision,
        pkg_type: header.pkg_type,
        platform,
        content_type: meta.content_type,
        content_type_label: None,
        content_kind: None,
        category: None,
        title: None,
        title_id: None,
        app_ver: None,
        version: None,
        system_ver: None,
        icon,
        background,
        item_count: header.item_count,
        total_size: header.total_size,
        data_offset: header.data_offset,
        data_size: header.data_size,
        key_type: header.key_type,
        drm_type: meta.drm_type,
        package_flags: meta.package_flags,
        meta_ids: meta.ids,
    };

    // The metadata PARAM.SFO sits outside the encrypted region, so it reads
    // without a key.
    if meta.sfo_offset != 0 && meta.sfo_size != 0 && meta.sfo_size <= MAX_SFO_BYTES {
        let mut buf = vec![0u8; meta.sfo_size as usize];
        if file.seek(SeekFrom::Start(meta.sfo_offset)).is_ok()
            && file.read_exact(&mut buf).is_ok()
            && let Ok(sfo) = Sfo::parse(&buf)
        {
            apply_sfo(&mut info, &sfo);
        }
    }

    if info.title.is_none()
        && let Some(sfo) = &item_sfo
    {
        apply_sfo(&mut info, sfo);
    }

    info.content_type_label = content_type_label(meta.content_type, info.category.as_deref());
    info.content_kind = content_kind(meta.content_type, info.category.as_deref());

    Ok(info)
}

/// Copies the title fields of a package `PARAM.SFO`, using the same keys
/// the PS3, PSP and Vita readers use.
fn apply_sfo(info: &mut PkgInfo, sfo: &Sfo) {
    let text = |key: &str| sfo.get_str(key).map(str::to_string);
    info.category = text("CATEGORY");
    info.title = text("TITLE");
    info.title_id = text("TITLE_ID");
    info.app_ver = text("APP_VER");
    info.version = text("VERSION").or_else(|| text("DISC_VERSION"));
    info.system_ver = ["PS3_SYSTEM_VER", "PSP_SYSTEM_VER", "PSP2_DISP_VER"]
        .into_iter()
        .find_map(text);
}

/// Best-effort read of the single item whose name ends with `suffix`
/// (compared case-insensitively), decrypted at the package layer. Missing,
/// oversized, or unreadable payloads yield `None`.
fn read_item_bytes(
    file: &mut File,
    header: &Header,
    items: &[RawItem],
    suffix: &str,
    max_bytes: u64,
) -> Option<Vec<u8>> {
    let entry = items
        .iter()
        .find(|r| !r.item.is_dir && ends_with_ignore_ascii_case(&r.item.name, suffix))?;
    read_entry_payload(file, header, entry, max_bytes)
}
fn ends_with_ignore_ascii_case(name: &str, suffix: &str) -> bool {
    suffix.is_empty()
        || name
            .get(name.len().saturating_sub(suffix.len())..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
}

fn read_named_item_bytes(
    file: &mut File,
    header: &Header,
    items: &[RawItem],
    name: &str,
    max_bytes: u64,
) -> Option<Vec<u8>> {
    let entry = items
        .iter()
        .find(|r| !r.item.is_dir && r.item.name.eq_ignore_ascii_case(name))?;
    read_entry_payload(file, header, entry, max_bytes)
}

/// Reads and CTR-decrypts one item's payload, rejecting anything larger
/// than `max_bytes`.
fn read_entry_payload(
    file: &mut File,
    header: &Header,
    entry: &RawItem,
    max_bytes: u64,
) -> Option<Vec<u8>> {
    if entry.item.data_size > max_bytes {
        return None;
    }

    let mut buf = vec![0u8; entry.item.data_size as usize];
    file.seek(SeekFrom::Start(header.data_offset + entry.item.data_offset))
        .ok()?;
    file.read_exact(&mut buf).ok()?;
    ctr_at(&entry.key, &header.iv, entry.item.data_offset)
        .ok()?
        .apply_keystream(&mut buf);
    Some(buf)
}

/// Best-effort icon lookup, for the platforms that store `icon0.png`
/// straight under the package layer.
fn read_icon(file: &mut File, header: &Header, items: &[RawItem]) -> Option<Image> {
    read_png_item(file, header, items, "icon0.png")
}

fn read_png_item(
    file: &mut File,
    header: &Header,
    items: &[RawItem],
    suffix: &str,
) -> Option<Image> {
    let buf = read_item_bytes(file, header, items, suffix, MAX_ICON_BYTES)?;
    Image::from_png(buf)
}

/// Vita artwork stays PFS-encrypted underneath the package layer, so it
/// only decodes once the klicensee from a license beside the package is
/// applied. Returns `(icon0.png, pic0.png)`, each `None` when it cannot be
/// recovered; a missing license is the normal case, not an error.
fn read_vita_pfs_art(
    file: &mut File,
    header: &Header,
    items: &[RawItem],
    pkg_path: &Path,
) -> Option<(Option<Image>, Option<Image>)> {
    let klicensee = find_license(pkg_path, &header.content_id)?;
    let pflist = read_item_bytes(file, header, items, "sce_pfs/pflist", MAX_PFS_DB_BYTES)?;
    let pflist = String::from_utf8(pflist).ok()?;
    let unicv = read_item_bytes(file, header, items, "sce_pfs/unicv.db", MAX_PFS_DB_BYTES)?;

    let mut decode = |name: &str| -> Option<Image> {
        let mut buf = read_item_bytes(file, header, items, name, MAX_ICON_BYTES)?;
        pfs::decrypt_file(&klicensee, &pflist, name, &unicv, &mut buf).ok()?;
        Image::from_png(buf)
    };
    Some((decode("sce_sys/icon0.png"), decode("sce_sys/pic0.png")))
}

/// Looks for a NoNpDrm license beside the package and returns its
/// klicensee. A license whose content id matches the package wins; with no
/// exact match, the first usable `work.bin`, then any `.rif`, is taken.
fn find_license(pkg_path: &Path, content_id: &str) -> Option<[u8; 16]> {
    // A bare relative file name has `Some("")` as its parent, which
    // read_dir rejects; treat it as the current directory.
    let dir = match pkg_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };

    let mut fallback = None;
    if let Ok((id, key)) = nonpdrm::read_license_key(&dir.join("work.bin")) {
        if id == content_id {
            return Some(key);
        }
        fallback = Some(key);
    }
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if !(name == "work.bin" || name.ends_with(".rif")) {
            continue;
        }
        let Ok((id, key)) = nonpdrm::read_license_key(&entry.path()) else {
            continue;
        };
        if id == content_id {
            return Some(key);
        }
        if fallback.is_none() {
            fallback = Some(key);
        }
    }
    fallback
}

/// Decrypts the item table of the `.pkg` at `path` and writes every file
/// item under `out_dir`, reporting bytes written through `progress`.
/// Rejects invalid UTF-8 names and duplicate destination paths.
/// Returns the item table as parsed.
pub fn extract(
    path: &Path,
    out_dir: &Path,
    progress: &dyn ProgressReporter,
) -> Result<Vec<PkgItem>> {
    let mut file =
        File::open(path).with_context(|| format!("vita pkg extract: open {}", path.display()))?;
    let pkg_size = file.metadata()?.len();
    let header = read_header(&mut file, path)?;
    let meta = read_meta(&mut file, &header)?;
    let platform = classify_platform(header.pkg_type, meta.content_type);

    let main_key = derive_key(header.key_type, &header.iv, platform)?;
    let (raw, _) = read_items(&mut file, &header, &meta, &main_key, pkg_size, false, None)?;

    let total: u64 = raw
        .iter()
        .filter(|r| !r.item.is_dir)
        .fold(0u64, |acc, r| acc.saturating_add(r.item.data_size));
    progress.start(total, "vita pkg: extract");

    let mut buf = vec![0u8; CHUNK];
    let mut seen_files = HashSet::new();
    let mut seen_dirs = HashSet::new();
    for entry in &raw {
        let item = &entry.item;
        let dest = safe_join(out_dir, &item.name)?;
        // Key on the lowercased, normalized item path: the written
        // names collide case-insensitively on common filesystems, and
        // `.` components and leading or trailing separators do not
        // change the destination. Repeated directory records are
        // benign (create_dir_all is idempotent); any collision
        // involving a file would overwrite content.
        let key = Path::new(&item.name)
            .components()
            .filter_map(|comp| match comp {
                Component::Normal(part) => Some(part.to_string_lossy().to_ascii_lowercase()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/");
        if item.is_dir {
            if seen_files.contains(&key) {
                bail!("vita pkg: duplicate item path {}", dest.display());
            }
            seen_dirs.insert(key);
            std::fs::create_dir_all(&dest)
                .with_context(|| format!("vita pkg extract: mkdir {}", dest.display()))?;
            continue;
        }
        if seen_files.contains(&key) || seen_dirs.contains(&key) {
            bail!("vita pkg: duplicate item path {}", dest.display());
        }
        seen_files.insert(key);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("vita pkg extract: mkdir {}", parent.display()))?;
        }

        let mut cipher = ctr_at(&entry.key, &header.iv, item.data_offset)?;
        let mut out = File::create(&dest)
            .with_context(|| format!("vita pkg extract: create {}", dest.display()))?;
        file.seek(SeekFrom::Start(header.data_offset + item.data_offset))?;

        let mut left = item.data_size;
        while left > 0 {
            let n = left.min(CHUNK as u64) as usize;
            file.read_exact(&mut buf[..n])?;
            cipher.apply_keystream(&mut buf[..n]);
            out.write_all(&buf[..n])?;
            left -= n as u64;
            progress.inc(n as u64);
        }
    }
    progress.finish();

    Ok(raw.into_iter().map(|r| r.item).collect())
}

/// Streaming reader over one item's decrypted payload, seekable anywhere
/// inside it. Returned by [`open_item`].
pub struct PkgItemReader {
    file: File,
    /// Absolute offset of the item's payload in the package file.
    start: u64,
    /// The item's offset inside the encrypted region, which is also where
    /// its keystream starts.
    data_offset: u64,
    size: u64,
    key: [u8; 16],
    iv: [u8; 16],
    pos: u64,
}

/// Opens the single non-directory item whose name ends with `name_suffix`,
/// compared case-insensitively, in the `.pkg` at `path`.
///
/// # Errors
/// Returns an error if the package cannot be parsed, its key type is
/// unsupported, or no item matches `name_suffix`.
pub fn open_item(path: &Path, name_suffix: &str) -> Result<PkgItemReader> {
    let mut file =
        File::open(path).with_context(|| format!("vita pkg: open {}", path.display()))?;
    let pkg_size = file.metadata()?.len();
    let header = read_header(&mut file, path)?;
    let meta = read_meta(&mut file, &header)?;
    let platform = classify_platform(header.pkg_type, meta.content_type);
    let main_key = derive_key(header.key_type, &header.iv, platform)?;
    let (raw, _) = read_items(
        &mut file,
        &header,
        &meta,
        &main_key,
        pkg_size,
        false,
        Some(name_suffix),
    )?;

    let entry = raw
        .into_iter()
        .find(|r| !r.item.is_dir && ends_with_ignore_ascii_case(&r.item.name, name_suffix))
        .ok_or_else(|| {
            let label = content_type_label(meta.content_type, None)
                .unwrap_or_else(|| format!("content type {}", meta.content_type));
            anyhow!(
                "vita pkg: {} ({label}) carries no {name_suffix}",
                header.content_id
            )
        })?;

    Ok(PkgItemReader {
        file,
        start: header.data_offset + entry.item.data_offset,
        data_offset: entry.item.data_offset,
        size: entry.item.data_size,
        key: entry.key,
        iv: header.iv,
        pos: 0,
    })
}

impl Read for PkgItemReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.size.saturating_sub(self.pos);
        let n = buf.len().min(left as usize);
        if n == 0 {
            return Ok(0);
        }
        self.file.seek(SeekFrom::Start(self.start + self.pos))?;
        self.file.read_exact(&mut buf[..n])?;
        ctr_at(&self.key, &self.iv, self.data_offset + self.pos)
            .map_err(io::Error::other)?
            .apply_keystream(&mut buf[..n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for PkgItemReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let next = match pos {
            SeekFrom::Start(n) => i128::from(n),
            SeekFrom::Current(d) => i128::from(self.pos) + i128::from(d),
            SeekFrom::End(d) => i128::from(self.size) + i128::from(d),
        };
        self.pos = u64::try_from(next).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "vita pkg: seek outside the item",
            )
        })?;
        Ok(self.pos)
    }
}

fn read_header(file: &mut File, path: &Path) -> Result<Header> {
    let mut head = [0u8; HEADER_LEN];
    file.seek(SeekFrom::Start(0))?;
    file.read_exact(&mut head)
        .with_context(|| format!("vita pkg: short header in {}", path.display()))?;

    if u32_be(&head, 0) != PKG_MAGIC {
        bail!("vita pkg: bad magic in {}", path.display());
    }

    // Bit 15 of pkg_revision marks a finalized (retail) package; a debug
    // build without it is not encrypted with the retail keys embedded here.
    let revision = u16_be(&head, 4);
    if revision & 0x8000 == 0 {
        bail!(
            "vita pkg: unsupported debug (non-finalized) pkg in {}",
            path.display()
        );
    }

    let content_id = {
        let raw = &head[0x30..0x30 + 0x24];
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        String::from_utf8_lossy(&raw[..end]).into_owned()
    };
    let mut iv = [0u8; 16];
    iv.copy_from_slice(&head[0x70..0x80]);

    Ok(Header {
        revision,
        pkg_type: u16_be(&head, 6),
        meta_offset: u64::from(u32_be(&head, 8)),
        meta_count: u32_be(&head, 12),
        item_count: u32_be(&head, 20),
        total_size: u64_be(&head, 24),
        data_offset: u64_be(&head, 32),
        data_size: u64_be(&head, 40),
        content_id,
        iv,
        key_type: head[0xE7] & 7,
    })
}

fn read_meta(file: &mut File, header: &Header) -> Result<Meta> {
    let mut meta = Meta::default();
    let mut offset = header.meta_offset;
    for _ in 0..header.meta_count.min(MAX_META_COUNT) {
        let mut block = [0u8; 16];
        if file.seek(SeekFrom::Start(offset)).is_err() || file.read_exact(&mut block).is_err() {
            break;
        }
        let id = u32_be(&block, 0);
        let size = u32_be(&block, 4);
        meta.ids.push(id);
        match id {
            1 => meta.drm_type = Some(u32_be(&block, 8)),
            2 => meta.content_type = u32_be(&block, 8),
            3 => meta.package_flags = Some(u32_be(&block, 8)),
            13 => meta.items_offset = u64::from(u32_be(&block, 8)),
            14 => {
                meta.sfo_offset = u64::from(u32_be(&block, 8));
                meta.sfo_size = u32_be(&block, 12);
            }
            _ => {}
        }
        offset = offset.saturating_add(8).saturating_add(u64::from(size));
    }
    Ok(meta)
}

/// An item table entry plus the key its name and payload are encrypted under.
struct RawItem {
    item: PkgItem,
    key: [u8; 16],
    original_index: usize,
}

fn read_items(
    file: &mut File,
    header: &Header,
    meta: &Meta,
    main_key: &[u8; 16],
    pkg_size: u64,
    info_only: bool,
    lookup_suffix: Option<&str>,
) -> Result<(Vec<RawItem>, bool)> {
    const IO_BATCH_BYTES: usize = 64 * 1024;
    let table_bytes = u64::from(header.item_count)
        .checked_mul(ITEM_LEN)
        .ok_or_else(|| anyhow!("vita pkg: item count overflows"))?;
    let table_start = header
        .data_offset
        .checked_add(meta.items_offset)
        .ok_or_else(|| anyhow!("vita pkg: item table offset overflows"))?;
    if extent_end(table_start, table_bytes, pkg_size).is_none() {
        bail!("vita pkg: item table runs past end of file");
    }

    // PSX and PSP packages key each item by its psp_type byte; Vita ones
    // always use the main key.
    let psp_style = matches!(meta.content_type, 6 | 7 | 0xE | 0xF | 0x10);
    let item_count = header.item_count as usize;
    let records_per_batch = IO_BATCH_BYTES / ITEM_LEN as usize;
    let record_buffer_len = item_count.min(records_per_batch) * ITEM_LEN as usize;
    let mut records = vec![0u8; record_buffer_len];
    let mut items = if info_only || lookup_suffix.is_some() {
        Vec::new()
    } else {
        Vec::with_capacity(item_count)
    };
    // Set once an implausible record stops the scan early in info-only mode;
    // read_info uses this to drop the PARAM.SFO lookup, since a full strict
    // parse (extract/open_item) would have bailed on the same record instead
    // of silently reporting whatever came before it.
    let mut truncated = false;
    'records: for batch_start in (0..item_count).step_by(records_per_batch) {
        let count = (item_count - batch_start).min(records_per_batch);
        let byte_len = count * ITEM_LEN as usize;
        let batch_offset = table_start
            .checked_add(
                (batch_start as u64)
                    .checked_mul(ITEM_LEN)
                    .ok_or_else(|| anyhow!("vita pkg: item record offset overflows"))?,
            )
            .ok_or_else(|| anyhow!("vita pkg: item record offset overflows"))?;
        file.seek(SeekFrom::Start(batch_offset))?;
        file.read_exact(&mut records[..byte_len])?;
        let ctr_offset = meta
            .items_offset
            .checked_add(
                (batch_start as u64)
                    .checked_mul(ITEM_LEN)
                    .ok_or_else(|| anyhow!("vita pkg: item record offset overflows"))?,
            )
            .ok_or_else(|| anyhow!("vita pkg: item record offset overflows"))?;
        ctr_at(main_key, &header.iv, ctr_offset)?.apply_keystream(&mut records[..byte_len]);

        for in_batch in 0..count {
            let i = batch_start + in_batch;
            let record =
                &mut records[in_batch * ITEM_LEN as usize..(in_batch + 1) * ITEM_LEN as usize];
            let name_offset = u64::from(u32_be(record, 0));
            let name_size = u32_be(record, 4);
            let data_offset = u64_be(record, 8);
            let data_size = u64_be(record, 16);
            let psp_type = record[24];
            let flags = record[27];

            if name_size > MAX_NAME_BYTES {
                if info_only {
                    truncated = true;
                    break 'records;
                }
                bail!("vita pkg: item {i} has an implausible name length");
            }
            let name_end = header
                .data_offset
                .checked_add(name_offset)
                .and_then(|v| v.checked_add(u64::from(name_size)));
            let data_end = header
                .data_offset
                .checked_add(data_offset)
                .and_then(|v| v.checked_add(data_size));
            if name_end.is_none_or(|end| end > pkg_size)
                || data_end.is_none_or(|end| end > pkg_size)
            {
                if info_only {
                    truncated = true;
                    break 'records;
                }
                bail!("vita pkg: item {i} runs past end of file");
            }

            let key = if psp_style && psp_type != 0x90 {
                ps3_pkg_key()?
            } else {
                *main_key
            };
            let mut raw = RawItem {
                item: PkgItem {
                    name: String::new(),
                    name_offset,
                    name_size,
                    data_offset,
                    data_size,
                    is_dir: flags == 4 || flags == 18,
                },
                key,
                original_index: i,
            };
            if let Some(suffix) = lookup_suffix {
                let name_len = usize::try_from(name_size)
                    .map_err(|_| anyhow!("vita pkg: item name is too large"))?;
                let mut name = vec![0; name_len];
                file.seek(SeekFrom::Start(header.data_offset + name_offset))?;
                file.read_exact(&mut name)?;
                ctr_at(&raw.key, &header.iv, name_offset)?.apply_keystream(&mut name);
                // Lookups keep scanning past an undecodable name
                // instead of failing the whole scan.
                raw.item.name = String::from_utf8_lossy(&name).into_owned();
                if !raw.item.is_dir && ends_with_ignore_ascii_case(&raw.item.name, suffix) {
                    items.push(raw);
                    break 'records;
                }
            } else {
                items.push(raw);
            }
        }
    }
    if lookup_suffix.is_some() {
        return Ok((items, truncated));
    }

    // Name offsets usually follow record order, but packages may list
    // them otherwise. Sort the already-decoded items in place so each
    // 64 KiB read covers nearby names without retaining a second index.
    items.sort_unstable_by_key(|raw| raw.item.name_offset);
    let mut name_bytes = vec![0u8; if items.is_empty() { 0 } else { IO_BATCH_BYTES }];
    let mut batch_start = 0;
    while batch_start < items.len() {
        let start = items[batch_start].item.name_offset;
        let mut end = start
            .checked_add(u64::from(items[batch_start].item.name_size))
            .ok_or_else(|| anyhow!("vita pkg: item name extent overflows"))?;
        let mut batch_end = batch_start + 1;
        while batch_end < items.len() {
            let item_end = items[batch_end]
                .item
                .name_offset
                .checked_add(u64::from(items[batch_end].item.name_size))
                .ok_or_else(|| anyhow!("vita pkg: item name extent overflows"))?;
            if item_end.saturating_sub(start) > IO_BATCH_BYTES as u64 {
                break;
            }
            end = end.max(item_end);
            batch_end += 1;
        }

        let byte_len = usize::try_from(end - start)
            .map_err(|_| anyhow!("vita pkg: item name batch is too large"))?;
        if byte_len != 0 {
            let read_offset = header
                .data_offset
                .checked_add(start)
                .ok_or_else(|| anyhow!("vita pkg: item name offset overflows"))?;
            file.seek(SeekFrom::Start(read_offset))?;
            file.read_exact(&mut name_bytes[..byte_len])?;
        }
        for raw in &mut items[batch_start..batch_end] {
            let begin = (raw.item.name_offset - start) as usize;
            let end = begin + raw.item.name_size as usize;
            let mut name = name_bytes[begin..end].to_vec();
            ctr_at(&raw.key, &header.iv, raw.item.name_offset)?.apply_keystream(&mut name);
            raw.item.name = if info_only {
                // Info mode keeps scanning past an undecodable name.
                String::from_utf8_lossy(&name).into_owned()
            } else {
                String::from_utf8(name)
                    .map_err(|_| anyhow!("vita pkg: item name is not valid UTF-8"))?
            };
            // Info keeps only the names it reports; everything else is
            // released as soon as its batch is decoded.
            if info_only && !info_reports(&raw.item) {
                raw.item.name = String::new();
            }
        }
        batch_start = batch_end;
    }
    if info_only {
        items.retain(|raw| !raw.item.name.is_empty());
    }
    items.sort_unstable_by_key(|raw| raw.original_index);
    Ok((items, truncated))
}

/// Items `read_info` looks up: the SFO plus artwork and PFS index entries.
fn info_reports(item: &PkgItem) -> bool {
    !item.is_dir
        && (item.name.eq_ignore_ascii_case("PARAM.SFO")
            || [
                "icon0.png",
                "pic0.png",
                "pic1.png",
                "sce_pfs/pflist",
                "sce_pfs/unicv.db",
                "sce_sys/icon0.png",
                "sce_sys/pic0.png",
            ]
            .iter()
            .any(|suffix| ends_with_ignore_ascii_case(&item.name, suffix)))
}

/// Builds an AES-128-CTR stream positioned at `offset` bytes into the
/// package's encrypted data region.
fn ctr_at(key: &[u8; 16], iv: &[u8; 16], offset: u64) -> Result<Aes128Ctr> {
    let mut cipher = Aes128Ctr::new(key.into(), iv.into());
    cipher
        .try_seek(offset)
        .map_err(|e| anyhow!("vita pkg: cannot seek keystream to {offset}: {e}"))?;
    Ok(cipher)
}

/// Resolves the CTR key for `key_type` from the embedded package keys.
/// PS3 packages always use the PS3 key, regardless of `key_type`.
fn derive_key(key_type: u8, iv: &[u8; 16], platform: PkgPlatform) -> Result<[u8; 16]> {
    if platform == PkgPlatform::Ps3 {
        return Ok(ps3_pkg_key()?);
    }
    let vita_key = match key_type {
        1 => return Ok(key(ConsoleKey::PspPkgKey, PKG_PSP_KEY)?),
        2 => key(ConsoleKey::VitaPkgKey2, PKG_VITA_2)?,
        3 => key(ConsoleKey::VitaPkgKey3, PKG_VITA_3)?,
        4 => key(ConsoleKey::VitaPkgKey4, PKG_VITA_4)?,
        other => bail!("vita pkg: unsupported key type {other}"),
    };
    let mut block = *iv;
    Aes128::new(&vita_key.into()).encrypt_block((&mut block).into());
    Ok(block)
}

/// Classifies which console family a `.pkg` targets from the header's
/// `pkg_type` field: 1 is PS3; 2 with a PSX/PSP-style metadata content
/// type is PSP; anything else is Vita.
fn classify_platform(pkg_type: u16, content_type: u32) -> PkgPlatform {
    match pkg_type {
        1 => PkgPlatform::Ps3,
        2 if matches!(content_type, 6 | 7 | 0xE | 0xF | 0x10) => PkgPlatform::Psp,
        _ => PkgPlatform::Vita,
    }
}

/// Normalizes a package's `content_type`/`category` into the shared
/// [`ContentKind`] vocabulary. `category` takes priority when present;
/// otherwise falls back to well-known `content_type` codes.
fn content_kind(content_type: u32, category: Option<&str>) -> Option<ContentKind> {
    category
        .and_then(map_category)
        .or_else(|| map_content_type(content_type))
}

// Vita "gd" (Game) and PS3 "GD" (Update) differ only by case, so codes must
// never be case-normalized here.
fn map_category(cat: &str) -> Option<ContentKind> {
    match cat {
        "gd" | "gda" | "DG" | "HG" | "UG" | "MG" | "ME" | "1P" | "2P" | "PE" | "MN" => {
            Some(ContentKind::Game)
        }
        "gp" | "GD" => Some(ContentKind::Update),
        "ac" | "AC" => Some(ContentKind::Dlc),
        _ => None,
    }
}

fn map_content_type(content_type: u32) -> Option<ContentKind> {
    match content_type {
        0x16 => Some(ContentKind::Dlc),
        0x15 => Some(ContentKind::Game),
        0x4 | 0x5 | 0x12 | 0x14 => Some(ContentKind::Game),
        6 | 7 | 0xE | 0xF | 0x10 => Some(ContentKind::Game),
        _ => None,
    }
}

/// Joins an item name onto `root`, rejecting absolute paths and any
/// component that would escape the output directory.
fn safe_join(root: &Path, name: &str) -> Result<PathBuf> {
    let rel = Path::new(name.trim_start_matches('/'));
    let mut out = root.to_path_buf();
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            _ => bail!("vita pkg: refusing unsafe item path {name:?}"),
        }
    }
    if out == root {
        bail!("vita pkg: item has an empty path");
    }
    Ok(out)
}

fn content_type_label(content_type: u32, category: Option<&str>) -> Option<String> {
    let label = match content_type {
        0x4 => "PS3 game data",
        0x5 => "PS3 game",
        6 => "PSX game",
        7 => "PSP game",
        0x9 => "PS3 theme",
        0xA => "PS3 widget",
        0xB => "PS3 license",
        0xC => "PS3 VSH module",
        0xD => "PSN avatar",
        0xE => "PSP-Go game",
        0xF => "PSP-Mini game",
        0x10 => "PSP-NeoGeo game",
        0x11 => "PS3 virtual memory card",
        0x12 => "PS2 Classic",
        0x14 => "PSP Remaster",
        0x15 => match category {
            Some("gp") => "Vita patch",
            _ => "Vita application",
        },
        0x16 => "Vita additional content",
        0x17 => "Vita LiveArea",
        0x18 | 0x1D => "Vita PSM application",
        0x19 => "PS3 Web TV",
        0x1F => "Vita theme",
        _ => return None,
    };
    Some(label.to_string())
}

#[cfg(all(test, feature = "embedded-keys"))]
pub(crate) mod test_fixtures {
    use super::*;
    use crate::util::sfo::test_fixtures::{Val, build_sfo};

    pub struct Entry {
        pub name: &'static str,
        pub data: Vec<u8>,
        pub is_dir: bool,
        /// 0x90 keeps a PSX/PSP item on the main key; anything else moves it
        /// to the PS3 key. Ignored for Vita content types.
        pub psp_type: u8,
    }

    /// Builds a synthetic `.pkg` encrypted with the embedded key for
    /// `key_type`, laid out the way the real format is. `pkg_type` is the
    /// header field that [`classify_platform`] reads (1 for PS3, 2 for
    /// PSP/Vita).
    pub fn build_pkg(pkg_type: u16, key_type: u8, content_type: u32, entries: &[Entry]) -> Vec<u8> {
        build_pkg_with_category(pkg_type, key_type, content_type, Some("gd"), entries)
    }

    /// Same as [`build_pkg`], but lets the test choose the `PARAM.SFO`
    /// `CATEGORY` (or omit it), to exercise the `content_type` fallback in
    /// [`content_kind`].
    pub fn build_pkg_with_category(
        pkg_type: u16,
        key_type: u8,
        content_type: u32,
        category: Option<&'static str>,
        entries: &[Entry],
    ) -> Vec<u8> {
        build_pkg_inner(pkg_type, key_type, content_type, category, true, entries)
    }

    /// A package with no metadata-region `PARAM.SFO`, the way real PSP and
    /// PS3 packages ship: the title has to come from a top-level `PARAM.SFO`
    /// item instead.
    pub fn build_pkg_without_meta_sfo(
        pkg_type: u16,
        key_type: u8,
        content_type: u32,
        entries: &[Entry],
    ) -> Vec<u8> {
        build_pkg_inner(pkg_type, key_type, content_type, None, false, entries)
    }

    fn build_pkg_inner(
        pkg_type: u16,
        key_type: u8,
        content_type: u32,
        category: Option<&'static str>,
        metadata_sfo: bool,
        entries: &[Entry],
    ) -> Vec<u8> {
        let iv = [0x11u8; 16];
        let platform = classify_platform(pkg_type, content_type);
        let key = derive_key(key_type, &iv, platform).expect("derive key");

        let mut sfo_fields: Vec<(&str, Val)> = Vec::new();
        sfo_fields.push(("APP_VER", Val::Str("01.02")));
        if let Some(cat) = category {
            sfo_fields.push(("CATEGORY", Val::Str(cat)));
        }
        sfo_fields.push(("PSP2_DISP_VER", Val::Str("03.570")));
        sfo_fields.push(("TITLE", Val::Str("Synthetic")));
        sfo_fields.push(("TITLE_ID", Val::Str("PCSF00002")));
        sfo_fields.push(("VERSION", Val::Str("01.00")));
        let sfo = build_sfo(&sfo_fields);

        // Plaintext region: header, metadata entries, then (optionally) the
        // metadata PARAM.SFO.
        let meta_offset = HEADER_LEN as u64;
        let mut meta_entries: Vec<(u32, u32, u32)> =
            vec![(1, 0, 0), (2, content_type, 0), (13, 0, 0)];
        if metadata_sfo {
            meta_entries.push((14, 0, sfo.len() as u32));
        }
        let meta_len = meta_entries.len() * 16;
        let sfo_offset = meta_offset + meta_len as u64;
        let plaintext_end = if metadata_sfo {
            sfo_offset + sfo.len() as u64
        } else {
            sfo_offset
        };
        let data_offset = align16(plaintext_end);

        // Encrypted region: item table, then names, then payloads.
        let psp_style = matches!(content_type, 6 | 7 | 0xE | 0xF | 0x10);
        let items_offset = 0u64;
        let table_len = (entries.len() as u64) * ITEM_LEN;
        let mut cursor = align16(items_offset + table_len);

        // (offset, plaintext, key) for every region outside the item table.
        let mut regions: Vec<(u64, Vec<u8>, [u8; 16])> = Vec::new();
        let mut table = Vec::new();
        for e in entries {
            let item_key = if psp_style && e.psp_type != 0x90 {
                PKG_PS3_KEY.unwrap()
            } else {
                key
            };

            let name_offset = cursor;
            regions.push((name_offset, e.name.as_bytes().to_vec(), item_key));
            cursor = align16(cursor + e.name.len() as u64);

            let data_offset_rel = cursor;
            if !e.is_dir {
                regions.push((data_offset_rel, e.data.clone(), item_key));
                cursor = align16(cursor + e.data.len() as u64);
            }

            table.extend_from_slice(&(name_offset as u32).to_be_bytes());
            table.extend_from_slice(&(e.name.len() as u32).to_be_bytes());
            table.extend_from_slice(&data_offset_rel.to_be_bytes());
            let size = if e.is_dir { 0 } else { e.data.len() as u64 };
            table.extend_from_slice(&size.to_be_bytes());
            table.extend_from_slice(&[e.psp_type, 0, 0, if e.is_dir { 4 } else { 3 }]);
            table.extend_from_slice(&[0, 0, 0, 0]);
        }

        // Each region is its own keystream run positioned at its own offset,
        // the way the reader decrypts them.
        let enc_len = cursor;
        let mut enc = vec![0u8; enc_len as usize];
        ctr_at(&key, &iv, items_offset)
            .expect("ctr")
            .apply_keystream(&mut table);
        enc[items_offset as usize..(items_offset + table_len) as usize].copy_from_slice(&table);
        for (off, bytes, region_key) in &mut regions {
            ctr_at(region_key, &iv, *off)
                .expect("ctr")
                .apply_keystream(bytes);
            enc[*off as usize..*off as usize + bytes.len()].copy_from_slice(bytes);
        }

        let total_size = data_offset + enc_len;
        let mut out = vec![0u8; HEADER_LEN];
        out[0..4].copy_from_slice(&PKG_MAGIC.to_be_bytes());
        out[4..6].copy_from_slice(&0x8001u16.to_be_bytes()); // finalized bit set
        out[6..8].copy_from_slice(&pkg_type.to_be_bytes());
        out[8..12].copy_from_slice(&(meta_offset as u32).to_be_bytes());
        out[12..16].copy_from_slice(&(meta_entries.len() as u32).to_be_bytes());
        out[20..24].copy_from_slice(&(entries.len() as u32).to_be_bytes());
        out[24..32].copy_from_slice(&total_size.to_be_bytes());
        out[32..40].copy_from_slice(&data_offset.to_be_bytes());
        out[40..48].copy_from_slice(&enc_len.to_be_bytes());
        let content_id = b"EP9000-PCSF00002_00-SYNTHETIC000000";
        out[0x30..0x30 + content_id.len()].copy_from_slice(content_id);
        out[0x70..0x80].copy_from_slice(&iv);
        out[0xE7] = key_type;

        for (id, value, extra) in meta_entries {
            out.extend_from_slice(&id.to_be_bytes());
            out.extend_from_slice(&8u32.to_be_bytes());
            let payload = match id {
                13 => items_offset as u32,
                14 => sfo_offset as u32,
                _ => value,
            };
            out.extend_from_slice(&payload.to_be_bytes());
            let second = match id {
                13 => table_len as u32,
                14 => extra,
                _ => 0,
            };
            out.extend_from_slice(&second.to_be_bytes());
        }
        if metadata_sfo {
            out.extend_from_slice(&sfo);
        }
        out.resize(data_offset as usize, 0);
        out.extend_from_slice(&enc);
        out
    }

    fn align16(v: u64) -> u64 {
        v.div_ceil(16) * 16
    }
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "embedded-keys")]
    use super::test_fixtures::{
        Entry, build_pkg, build_pkg_with_category, build_pkg_without_meta_sfo,
    };
    use super::*;
    #[cfg(feature = "embedded-keys")]
    use crate::util::NoProgress;
    #[cfg(feature = "embedded-keys")]
    use crate::util::sfo::test_fixtures::{Val, build_sfo};

    #[cfg(feature = "embedded-keys")]
    fn entries_with(psp_type: u8) -> Vec<Entry> {
        vec![
            Entry {
                name: "sce_sys",
                data: Vec::new(),
                is_dir: true,
                psp_type,
            },
            Entry {
                name: "sce_sys/param.sfo",
                data: vec![0xAB; 300],
                is_dir: false,
                psp_type,
            },
            Entry {
                name: "eboot.bin",
                data: (0..5000u32).map(|i| i as u8).collect(),
                is_dir: false,
                psp_type,
            },
        ]
    }

    #[cfg(feature = "embedded-keys")]
    fn entries() -> Vec<Entry> {
        entries_with(0x90)
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn reads_header_and_plaintext_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.pkg");
        std::fs::write(&path, build_pkg(2, 3, 0x15, &entries())).unwrap();

        let info = read_info(&path).unwrap();
        assert_eq!(info.content_id, "EP9000-PCSF00002_00-SYNTHETIC000000");
        assert_eq!(info.key_type, 3);
        assert_eq!(info.platform, PkgPlatform::Vita);
        assert_eq!(info.content_type, 0x15);
        assert_eq!(info.content_type_label.as_deref(), Some("Vita application"));
        assert_eq!(info.content_kind, Some(ContentKind::Game));
        assert_eq!(info.item_count, 3);
        assert_eq!(info.title.as_deref(), Some("Synthetic"));
        assert_eq!(info.title_id.as_deref(), Some("PCSF00002"));
        assert_eq!(info.category.as_deref(), Some("gd"));
        assert_eq!(info.app_ver.as_deref(), Some("01.02"));
        assert_eq!(info.version.as_deref(), Some("01.00"));
        assert_eq!(info.system_ver.as_deref(), Some("03.570"));
        assert_eq!(info.meta_ids, vec![1, 2, 13, 14]);
        assert!(info.icon.is_none());
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn corrupted_magic_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.pkg");
        let mut bytes = build_pkg(2, 3, 0x15, &entries());
        bytes[0] = 0x00;
        std::fs::write(&path, bytes).unwrap();

        let err = read_info(&path).unwrap_err().to_string();
        assert!(err.contains("bad magic"), "{err}");
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn non_finalized_pkg_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("debug.pkg");
        let mut bytes = build_pkg(2, 3, 0x15, &entries());
        bytes[4..6].copy_from_slice(&1u16.to_be_bytes()); // clear the finalized bit
        std::fs::write(&path, bytes).unwrap();

        let err = read_info(&path).unwrap_err().to_string();
        assert!(err.contains("non-finalized"), "{err}");
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn extracts_items_for_every_vita_key_type() {
        for key_type in [2u8, 3, 4] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("app.pkg");
            let out = dir.path().join("out");
            let want = entries();
            std::fs::write(&path, build_pkg(2, key_type, 0x15, &want)).unwrap();

            let items = extract(&path, &out, &NoProgress).unwrap();
            assert_eq!(items.len(), 3);
            assert_eq!(items[0].name, "sce_sys");
            assert!(items[0].is_dir);

            assert!(out.join("sce_sys").is_dir());
            assert_eq!(
                std::fs::read(out.join("sce_sys/param.sfo")).unwrap(),
                want[1].data
            );
            assert_eq!(std::fs::read(out.join("eboot.bin")).unwrap(), want[2].data);
        }
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn invalid_utf8_item_name_fails_extract_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("invalid.pkg");
        let entries = [Entry {
            name: "eboot.bin",
            data: vec![0xAB],
            is_dir: false,
            psp_type: 0x90,
        }];
        let mut bytes = build_pkg(2, 3, 0x15, &entries);
        let data_offset = u64_be(&bytes, 32) as usize;
        // The sole name follows the item record; changing CTR ciphertext
        // by this XOR changes its first plaintext byte from 'e' to 0xFF.
        bytes[data_offset + ITEM_LEN as usize] ^= b'e' ^ 0xFF;
        std::fs::write(&path, bytes).unwrap();

        let mut file = File::open(&path).unwrap();
        let pkg_size = file.metadata().unwrap().len();
        let header = read_header(&mut file, &path).unwrap();
        let meta = read_meta(&mut file, &header).unwrap();
        let key = derive_key(header.key_type, &header.iv, PkgPlatform::Vita).unwrap();
        // Extraction writes files, so an undecodable name still aborts it.
        let err = read_items(&mut file, &header, &meta, &key, pkg_size, false, None)
            .err()
            .unwrap()
            .to_string();
        assert_eq!(err, "vita pkg: item name is not valid UTF-8");

        // Lookups keep scanning and match on the lossy-decoded name.
        let (items, truncated) = read_items(
            &mut file,
            &header,
            &meta,
            &key,
            pkg_size,
            false,
            Some(".bin"),
        )
        .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].item.name, "\u{FFFD}boot.bin");
        assert!(!truncated);

        // Info mode scans past it without aborting.
        assert!(read_info(&path).is_ok());
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn rejects_duplicate_item_paths_without_overwriting() {
        for (second, expected_name) in [
            ("eboot.bin", "eboot.bin"),
            ("EBOOT.BIN", "EBOOT.BIN"),
            ("./eboot.bin", "eboot.bin"),
            ("/eboot.bin", "eboot.bin"),
            ("eboot.bin/", "eboot.bin"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("duplicate.pkg");
            let out = dir.path().join("out");
            let entries = [
                Entry {
                    name: "eboot.bin",
                    data: vec![0xAB; 3],
                    is_dir: false,
                    psp_type: 0x90,
                },
                Entry {
                    name: second,
                    data: vec![0xCD; 5],
                    is_dir: false,
                    psp_type: 0x90,
                },
            ];
            std::fs::write(&path, build_pkg(2, 3, 0x15, &entries)).unwrap();

            let err = extract(&path, &out, &NoProgress).unwrap_err().to_string();
            assert_eq!(
                err,
                format!(
                    "vita pkg: duplicate item path {}",
                    out.join(expected_name).display()
                )
            );
            assert_eq!(
                std::fs::read(out.join("eboot.bin")).unwrap(),
                entries[0].data
            );
        }
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn repeated_directory_records_extract_without_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("repeated-dir.pkg");
        let out = dir.path().join("out");
        let entries = [
            Entry {
                name: "sce_sys",
                data: Vec::new(),
                is_dir: true,
                psp_type: 0x90,
            },
            Entry {
                name: "sce_sys",
                data: Vec::new(),
                is_dir: true,
                psp_type: 0x90,
            },
            Entry {
                name: "sce_sys/eboot.bin",
                data: vec![0xAB; 3],
                is_dir: false,
                psp_type: 0x90,
            },
        ];
        std::fs::write(&path, build_pkg(2, 3, 0x15, &entries)).unwrap();

        extract(&path, &out, &NoProgress).unwrap();
        assert!(out.join("sce_sys").is_dir());
        assert_eq!(
            std::fs::read(out.join("sce_sys/eboot.bin")).unwrap(),
            entries[2].data
        );
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn psp_key_type_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.pkg");
        let out = dir.path().join("out");
        let want = entries();
        std::fs::write(&path, build_pkg(2, 1, 7, &want)).unwrap();

        extract(&path, &out, &NoProgress).unwrap();
        assert_eq!(std::fs::read(out.join("eboot.bin")).unwrap(), want[2].data);
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn ps3_shaped_pkg_reports_ps3_platform_and_decrypts_with_the_ps3_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.pkg");
        let out = dir.path().join("out");
        let want = entries();
        std::fs::write(&path, build_pkg(1, 0, 0x01, &want)).unwrap();

        let info = read_info(&path).unwrap();
        assert_eq!(info.platform, PkgPlatform::Ps3);

        extract(&path, &out, &NoProgress).unwrap();
        assert_eq!(
            std::fs::read(out.join("sce_sys/param.sfo")).unwrap(),
            want[1].data
        );
        assert_eq!(std::fs::read(out.join("eboot.bin")).unwrap(), want[2].data);
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn ps3_package_reads_versions_from_its_param_sfo_item() {
        let sfo = build_sfo(&[
            ("APP_VER", Val::Str("01.03")),
            ("CATEGORY", Val::Str("HG")),
            ("PS3_SYSTEM_VER", Val::Str("04.8100")),
            ("TITLE", Val::Str("Synthetic PS3")),
            ("TITLE_ID", Val::Str("NPUB99999")),
            ("VERSION", Val::Str("01.00")),
        ]);
        let entries = vec![Entry {
            name: "PARAM.SFO",
            data: sfo,
            is_dir: false,
            psp_type: 0x90,
        }];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.pkg");
        std::fs::write(&path, build_pkg_without_meta_sfo(1, 0, 0x04, &entries)).unwrap();

        let info = read_info(&path).unwrap();
        assert_eq!(info.platform, PkgPlatform::Ps3);
        assert_eq!(info.title.as_deref(), Some("Synthetic PS3"));
        assert_eq!(info.app_ver.as_deref(), Some("01.03"));
        assert_eq!(info.version.as_deref(), Some("01.00"));
        assert_eq!(info.system_ver.as_deref(), Some("04.8100"));
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn psp_shaped_pkg_reports_psp_platform_and_game_kind() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.pkg");
        // Real PSP packages carry a PSP category ("MG", "ME", ...), never
        // the Vita "gd"; asserting Game here exercises the CATEGORY branch.
        std::fs::write(
            &path,
            build_pkg_with_category(2, 1, 6, Some("MG"), &entries()),
        )
        .unwrap();

        let info = read_info(&path).unwrap();
        assert_eq!(info.platform, PkgPlatform::Psp);
        assert_eq!(info.content_kind, Some(ContentKind::Game));
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn psp_shaped_pkg_without_category_falls_back_to_content_type() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.pkg");
        std::fs::write(&path, build_pkg_with_category(2, 1, 7, None, &entries())).unwrap();

        let info = read_info(&path).unwrap();
        assert_eq!(info.platform, PkgPlatform::Psp);
        assert_eq!(info.category, None);
        assert_eq!(info.content_kind, Some(ContentKind::Game));
    }

    /// A real, minimal PNG so `Image::from_png` parses it as a valid image.
    #[cfg(feature = "embedded-keys")]
    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&[8, 6, 0, 0, 0]);
        out
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn icon_is_decoded_when_present() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.pkg");
        let mut entries = entries();
        entries.push(Entry {
            name: "sce_sys/icon0.png",
            data: png(64, 48),
            is_dir: false,
            psp_type: 0x90,
        });
        std::fs::write(&path, build_pkg(2, 3, 0x15, &entries)).unwrap();

        let info = read_info(&path).unwrap();
        let icon = info.icon.expect("icon0.png");
        assert_eq!((icon.width, icon.height), (64, 48));
    }

    #[cfg(feature = "embedded-keys")]
    /// PSP and PS3 packages carry no metadata-region SFO; the title comes
    /// from a top-level `PARAM.SFO` item, and the backdrop from `PIC1`/`PIC0`.
    #[test]
    fn psp_package_reads_title_and_background_from_items() {
        let sfo = build_sfo(&[
            ("CATEGORY", Val::Str("PP")),
            ("DISC_VERSION", Val::Str("1.01")),
            ("PSP_SYSTEM_VER", Val::Str("6.31")),
            ("TITLE", Val::Str("Fate/EXTRA")),
            ("TITLE_ID", Val::Str("ULES01561")),
        ]);
        let entries = vec![
            Entry {
                name: "PARAM.SFO",
                data: sfo,
                is_dir: false,
                psp_type: 0x90,
            },
            Entry {
                name: "ICON0.PNG",
                data: png(144, 80),
                is_dir: false,
                psp_type: 0x90,
            },
            Entry {
                name: "PIC0.PNG",
                data: png(310, 180),
                is_dir: false,
                psp_type: 0x90,
            },
        ];

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.pkg");
        // pkg_type 2 + content type 7 classifies as PSP.
        std::fs::write(&path, build_pkg_without_meta_sfo(2, 1, 7, &entries)).unwrap();

        let info = read_info(&path).unwrap();
        assert_eq!(info.platform, PkgPlatform::Psp);
        assert_eq!(info.title.as_deref(), Some("Fate/EXTRA"));
        assert_eq!(info.title_id.as_deref(), Some("ULES01561"));
        assert_eq!(info.category.as_deref(), Some("PP"));
        assert_eq!(info.version.as_deref(), Some("1.01"));
        assert_eq!(info.system_ver.as_deref(), Some("6.31"));
        assert_eq!(info.content_kind, Some(ContentKind::Game));
        assert_eq!(info.icon.expect("icon").width, 144);
        let bg = info.background.expect("pic0 background");
        assert_eq!((bg.width, bg.height), (310, 180));
    }

    #[cfg(feature = "embedded-keys")]
    /// `PIC1` is the full-screen backdrop and wins over the smaller `PIC0`
    /// when a package ships both.
    #[test]
    fn psp_package_prefers_pic1_over_pic0() {
        let entries = vec![
            Entry {
                name: "PARAM.SFO",
                data: build_sfo(&[("TITLE", Val::Str("X"))]),
                is_dir: false,
                psp_type: 0x90,
            },
            Entry {
                name: "PIC0.PNG",
                data: png(310, 180),
                is_dir: false,
                psp_type: 0x90,
            },
            Entry {
                name: "PIC1.PNG",
                data: png(480, 272),
                is_dir: false,
                psp_type: 0x90,
            },
        ];

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.pkg");
        std::fs::write(&path, build_pkg_without_meta_sfo(2, 1, 7, &entries)).unwrap();

        let bg = read_info(&path)
            .unwrap()
            .background
            .expect("pic1 background");
        assert_eq!((bg.width, bg.height), (480, 272));
    }

    #[cfg(feature = "embedded-keys")]
    /// Vita artwork carries a second, PFS encryption layer that only comes
    /// off with the klicensee from the license sitting beside the package.
    #[test]
    fn vita_artwork_is_pfs_decrypted_with_the_license_beside_the_package() {
        use crate::sony::vita::pfs::test_fixtures::{build_unicv, encrypt_file};

        const SECTOR: usize = 0x8000;
        const KLICENSEE: [u8; 16] = [0x5A; 16];
        let icon_seed = [0x11u8; 20];
        let pic_seed = [0x22u8; 20];

        // Longer than one sector and not block aligned, so the sector loop
        // and the ciphertext stealing tail both run.
        let mut icon = png(64, 48);
        icon.resize(40_029, 0xCD);
        let mut pic = png(960, 544);
        pic.resize(1_234, 0xEF);
        let plain_icon = icon.clone();
        encrypt_file(&KLICENSEE, &icon_seed, SECTOR, &mut icon);
        encrypt_file(&KLICENSEE, &pic_seed, SECTOR, &mut pic);
        assert_ne!(icon, plain_icon);

        let pflist = [
            "# List of PFS files/dirs (Don't edit this file).",
            "#\tpfs_mode\t10",
            "sce_sys\tsys\tdir\t0x00000001\t0\t00",
            "sce_sys/icon0.png\tsys\t\t0x00000003\t40029\t00",
            "sce_sys/pic0.png\tsys\t\t0x00000005\t1234\t00",
        ]
        .join("\n");

        let mut entries = entries();
        for (name, data) in [
            ("sce_pfs/pflist", pflist.into_bytes()),
            (
                "sce_pfs/unicv.db",
                build_unicv(SECTOR as u32, &[(3, icon_seed), (5, pic_seed)]),
            ),
            ("sce_sys/icon0.png", icon),
            ("sce_sys/pic0.png", pic),
        ] {
            entries.push(Entry {
                name,
                data,
                is_dir: false,
                psp_type: 0x90,
            });
        }

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.pkg");
        std::fs::write(&path, build_pkg(2, 3, 0x15, &entries)).unwrap();
        let mut license = vec![0u8; 0x200];
        license[0x50..0x60].copy_from_slice(&KLICENSEE);
        std::fs::write(dir.path().join("work.bin"), license).unwrap();

        let info = read_info(&path).unwrap();
        let icon = info.icon.expect("icon0.png");
        assert_eq!((icon.width, icon.height), (64, 48));
        assert_eq!(icon.png_bytes, plain_icon);
        let background = info.background.expect("pic0.png");
        assert_eq!((background.width, background.height), (960, 544));
    }

    #[cfg(feature = "embedded-keys")]
    /// Without a license the package layer alone leaves the artwork
    /// unreadable, and that stays a `None` field rather than an error.
    #[test]
    fn vita_artwork_is_absent_without_a_license() {
        use crate::sony::vita::pfs::test_fixtures::{build_unicv, encrypt_file};

        let seed = [0x11u8; 20];
        let mut icon = png(64, 48);
        encrypt_file(&[0x5A; 16], &seed, 0x8000, &mut icon);

        let mut entries = entries();
        for (name, data) in [
            (
                "sce_pfs/pflist",
                b"sce_sys/icon0.png\tsys\t\t0x00000003\t29\t00".to_vec(),
            ),
            ("sce_pfs/unicv.db", build_unicv(0x8000, &[(3, seed)])),
            ("sce_sys/icon0.png", icon),
        ] {
            entries.push(Entry {
                name,
                data,
                is_dir: false,
                psp_type: 0x90,
            });
        }

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.pkg");
        std::fs::write(&path, build_pkg(2, 3, 0x15, &entries)).unwrap();

        let info = read_info(&path).unwrap();
        assert!(info.icon.is_none());
        assert!(info.background.is_none());
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn psp_items_without_type_0x90_use_the_ps3_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.pkg");
        let out = dir.path().join("out");
        let want = entries_with(0x00);
        std::fs::write(&path, build_pkg(2, 1, 7, &want)).unwrap();

        let items = extract(&path, &out, &NoProgress).unwrap();
        assert_eq!(items[2].name, "eboot.bin");
        assert_eq!(std::fs::read(out.join("eboot.bin")).unwrap(), want[2].data);
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn item_reader_matches_the_extracted_bytes_at_any_offset() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.pkg");
        let out = dir.path().join("out");
        let want = entries();
        std::fs::write(&path, build_pkg(2, 1, 7, &want)).unwrap();
        extract(&path, &out, &NoProgress).unwrap();
        let full = std::fs::read(out.join("eboot.bin")).unwrap();

        let mut reader = open_item(&path, "EBOOT.BIN").unwrap();
        for (start, len) in [(0usize, 16usize), (1, 4095), (4000, 1000), (4999, 1)] {
            reader.seek(SeekFrom::Start(start as u64)).unwrap();
            let mut buf = vec![0u8; len];
            reader.read_exact(&mut buf).unwrap();
            assert_eq!(buf, full[start..start + len], "at {start}+{len}");
        }

        reader.seek(SeekFrom::End(-8)).unwrap();
        let mut tail = Vec::new();
        reader.read_to_end(&mut tail).unwrap();
        assert_eq!(tail, full[full.len() - 8..]);

        reader
            .seek(SeekFrom::Start(full.len() as u64 + 64))
            .unwrap();
        assert_eq!(reader.read(&mut [0u8; 32]).unwrap(), 0);

        assert!(reader.seek(SeekFrom::Start(0)).is_ok());
        assert!(reader.seek(SeekFrom::Current(-1)).is_err());
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn open_item_names_the_package_when_nothing_matches() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.pkg");
        std::fs::write(&path, build_pkg(2, 1, 7, &entries())).unwrap();

        let err = open_item(&path, "EBOOT.PBP")
            .err()
            .expect("no EBOOT.PBP item")
            .to_string();
        assert!(err.contains("EP9000-PCSF00002_00-SYNTHETIC000000"), "{err}");
        assert!(err.contains("PSP game"), "{err}");
    }

    #[test]
    fn ps3_content_types_and_categories_are_labelled() {
        assert_eq!(
            content_type_label(0x12, None).as_deref(),
            Some("PS2 Classic")
        );
        assert_eq!(map_content_type(0x12), Some(ContentKind::Game));
        assert_eq!(map_category("2P"), Some(ContentKind::Game));
    }

    #[test]
    fn unsupported_key_type_errors() {
        assert!(derive_key(5, &[0u8; 16], PkgPlatform::Vita).is_err());
    }

    #[test]
    fn safe_join_rejects_traversal() {
        let root = Path::new("/tmp/out");
        assert!(safe_join(root, "../escape").is_err());
        assert!(safe_join(root, "a/../../escape").is_err());
        assert_eq!(
            safe_join(root, "sce_sys/param.sfo").unwrap(),
            root.join("sce_sys").join("param.sfo")
        );
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn truncated_pkg_errors_without_panic() {
        let full = build_pkg(2, 3, 0x15, &entries());
        let dir = tempfile::tempdir().unwrap();
        for len in (0..full.len()).step_by(37) {
            let path = dir.path().join(format!("t{len}.pkg"));
            std::fs::write(&path, &full[..len]).unwrap();
            let _ = read_info(&path);
            let _ = extract(&path, &dir.path().join(format!("o{len}")), &NoProgress);
        }
    }
}
