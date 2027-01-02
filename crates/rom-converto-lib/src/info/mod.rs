//! Cross-console ROM metadata extraction (the `info` feature).
//!
//! Per-console extractors live alongside their parsers (such as `crate::disc::chd::info`).
//! This module owns the umbrella [`InfoResult`] sum type, the shared
//! [`Image`] / [`MultilingualString`] / [`LanguageCode`] types, and a
//! top-level [`read_info`] dispatcher that the GUI uses to read any
//! supported file without knowing its format in advance.

use crate::nintendo::nx::{
    KeySet, NxError, NxResult, is_firmware_nca, is_firmware_zip, keys_dirs, load_keyset,
    nested_firmware_dir, read_firmware_info, switch_keys,
};
use crate::nintendo::wup::nus::layout::pick_nus_names;
use crate::sony::ps4::CntPlatform;
use crate::util::fs::has_ext;
use crate::util::iso9660::DiscKind;
use crate::util::{CancelToken, Cancelled, NoMatchingMember};
use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub mod display;
pub mod image;
pub mod retro;

pub use crate::cso::info::CsoInfo;
pub use crate::disc::chd::info::ChdInfo;
pub use crate::disc::info::DiscImageInfo;
pub use crate::disc::laserdisc::info::LdAviInfo;
pub use crate::microsoft::folder::XboxFolderInfo;
pub use crate::microsoft::x1z::{X1zContainerInfo, X1zContent, X1zInfo};
pub use crate::microsoft::xbox::XisoInfo;
pub use crate::microsoft::xenon::{GodInfo, ZarInfo};
pub use crate::nintendo::ctr::info::CtrInfo;
pub use crate::nintendo::dol::info::DolInfo;
pub use crate::nintendo::ntr::info::NtrInfo;
pub use crate::nintendo::nup::info::NupInfo;
pub use crate::nintendo::nx::firmware::NxFirmwareInfo;
pub use crate::nintendo::nx::info::NxInfo;
pub use crate::nintendo::nx::pack::NxRawInfo;
pub use crate::nintendo::nxar::info::NxarInfo;
pub use crate::nintendo::rvl::info::{RvlInfo, WadInfo};
pub use crate::nintendo::wup::info::WupInfo;
pub use crate::playlist::info::PlaylistInfo;
pub use crate::sony::ps3::Ps3Info;
pub use crate::sony::ps4::Ps4PkgInfo;
pub use crate::sony::ps5::Ps5PkgInfo;
pub use crate::sony::psp::PbpInfo;
pub use crate::sony::vita::{PkgInfo, VpkInfo};
pub use crate::sony::{DiscContent, PspInfo, PsxInfo};
pub use display::{InfoDisplay, InfoOutput};
pub use image::Image;
pub use retro::RetroInfo;

/// Per-console metadata read by [`read_info`], tagged with a `kind`
/// field on the wire.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub enum InfoResult {
    Chd(ChdInfo),
    Cso(CsoInfo),
    Ctr(CtrInfo),
    Dol(DolInfo),
    Rvl(RvlInfo),
    Wad(WadInfo),
    Wup(WupInfo),
    Nx(NxInfo),
    NxFirmware(NxFirmwareInfo),
    Nup(NupInfo),
    Nxar(NxarInfo),
    NxRaw(NxRawInfo),
    Xbox(XisoInfo),
    Xenon(ZarInfo),
    XboxFolder(XboxFolderInfo),
    God(GodInfo),
    X1z(X1zInfo),
    Ps3(Ps3Info),
    Psx(PsxInfo),
    Psp(PspInfo),
    LaserDisc(LdAviInfo),
    Ntr(NtrInfo),
    Retro(RetroInfo),
    Pbp(PbpInfo),
    Vpk(VpkInfo),
    Pkg(PkgInfo),
    Ps4Pkg(Ps4PkgInfo),
    Ps5Pkg(Ps5PkgInfo),
    /// A cue sheet or ISO no console reader claims.
    Disc(DiscImageInfo),
    Playlist(PlaylistInfo),
}

/// Normalized content category shared by every console that distinguishes
/// base games from add-on content, so the CLI and GUI can render one
/// vocabulary (Game / Update / DLC / Demo / System) regardless of the raw
/// per-console code (PSP "UG", Vita "gp", PS3 "DG", title-id high words).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub enum ContentKind {
    Game,
    Update,
    Dlc,
    Demo,
    /// A console system title, such as a 3DS system applet or firmware
    /// module, rather than a game.
    System,
}

impl ContentKind {
    /// Human-facing name, matching the GUI's content-type vocabulary.
    pub fn display_name(self) -> &'static str {
        match self {
            ContentKind::Game => "Game",
            ContentKind::Update => "Update",
            ContentKind::Dlc => "DLC",
            ContentKind::Demo => "Demo",
            ContentKind::System => "System",
        }
    }
}

/// A string carried per-language, as found in console-specific metadata
/// blocks (3DS SMDH, Wii IMET, Wii U meta.xml, Switch NACP, ...).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct MultilingualString {
    pub entries: Vec<(LanguageCode, String)>,
}

impl MultilingualString {
    /// Builds a [`MultilingualString`] from `(language, text)` pairs,
    /// dropping any pair with empty text.
    pub fn from_pairs<I>(pairs: I) -> Self
    where
        I: IntoIterator<Item = (LanguageCode, String)>,
    {
        let mut entries: Vec<(LanguageCode, String)> = pairs.into_iter().collect();
        entries.retain(|(_, s)| !s.is_empty());
        Self { entries }
    }

    /// True if no language has a non-empty entry.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Best-effort "primary" entry: English variants first, then any.
    pub fn primary(&self) -> Option<&str> {
        const ORDER: &[LanguageCode] = &[
            LanguageCode::English,
            LanguageCode::AmericanEnglish,
            LanguageCode::BritishEnglish,
        ];
        for pref in ORDER {
            if let Some((_, s)) = self.entries.iter().find(|(l, _)| l == pref) {
                return Some(s);
            }
        }
        self.entries.first().map(|(_, s)| s.as_str())
    }
}

/// Union of every per-language slot the supported console formats carry
/// (3DS SMDH, Wii IMET, Wii U meta.xml, Switch NACP, GameCube BNR2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub enum LanguageCode {
    Japanese,
    English,
    AmericanEnglish,
    BritishEnglish,
    French,
    CanadianFrench,
    German,
    Italian,
    Spanish,
    LatinAmericanSpanish,
    Dutch,
    Portuguese,
    BrazilianPortuguese,
    Russian,
    Korean,
    SimplifiedChinese,
    TraditionalChinese,
    Chinese,
    TaiwaneseChinese,
}

/// Every extension [`detect_console`] accepts. Must stay in sync with it.
pub const SUPPORTED_INFO_EXTENSIONS: &[&str] = &[
    "chd", "cso", "zso", "dax", "cia", "3ds", "cci", "cxi", "ncch", "zcia", "zcci", "zcxi", "bcia",
    "bcci", "bcxi", "z3dsx", "3dsx", "nsp", "nsz", "xci", "xcz", "dnsp", "dxci", "nup", "nx",
    "wud", "wux", "wua", "gcm", "wbfs", "gcz", "wia", "xiso", "zar", "x1z", "cue", "iso", "rvz",
    "nds", "dsi", "pbp", "vpk", "pkg", "nes", "sfc", "smc", "z64", "n64", "v64", "gb", "gbc",
    "gba", "md", "gen", "smd", "32x", "sms", "gg", "vb", "ws", "wsc", "ngp", "ngc", "lnx", "a78",
    "fds", "gdi", "avi", "wad", "lyx",
];

/// Options for [`read_info`]: an optional keys file and parent image
/// path, used only by the formats that need them.
#[derive(Debug, Clone, Default)]
pub struct InfoOptions {
    pub keys_path: Option<PathBuf>,
    pub parent_path: Option<PathBuf>,
    /// Disc key file (`--key`) for a PS3 or Wii U disc.
    pub key: Option<PathBuf>,
    /// The path the user passed, when [`read_info`] reads a staged copy of
    /// it. Disc keys are looked up beside it. [`read_input_info`] fills it
    /// with its input when unset.
    pub basis: Option<PathBuf>,
    /// 3DS seed database (`--seeddb`) read instead of searching for
    /// `seeddb.bin`.
    pub seeddb: Option<PathBuf>,
}

/// The archive member an info read picked.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct ArchiveMemberInfo {
    /// Member path as stored in the archive.
    pub name: String,
    /// How many members carry an extension info reads. The read one is
    /// the first of them by name.
    pub candidates: usize,
}

/// Reads the info of `input` the way `rom-converto info` does: a Switch
/// firmware `.zip` is read in place, any other archive is staged to its
/// first supported member (or, holding none, to the files of the one CDN
/// title it holds), and the result goes through [`read_info`].
///
/// # Errors
/// Fails with [`Cancelled`] once `cancel` fires, on archive staging
/// errors, or like [`read_info`].
pub fn read_input_info(
    input: &Path,
    opts: &InfoOptions,
    cancel: &CancelToken,
) -> Result<InfoResult> {
    read_input_info_with_member(input, opts, cancel).map(|(info, _)| info)
}

/// [`read_input_info`] that also names the archive member it read: `None`
/// for a plain input and for an archive read without picking a member.
///
/// # Errors
/// Same as [`read_input_info`].
pub fn read_input_info_with_member(
    input: &Path,
    opts: &InfoOptions,
    cancel: &CancelToken,
) -> Result<(InfoResult, Option<ArchiveMemberInfo>)> {
    let basis = opts.basis.as_deref().unwrap_or(input);
    crate::keys::console::prepare_any(opts.keys_path.as_deref(), Some(basis))?;
    // A zip holding a game plus a stray NCA is not firmware (or cannot be
    // told apart without keys), so it stages as before; the firmware error
    // stands only when staging finds nothing either.
    let firmware_err = if is_firmware_zip(input) {
        match firmware_info(input, opts.keys_path.as_deref(), basis, cancel) {
            Ok(info) => return Ok((InfoResult::NxFirmware(info), None)),
            Err(err) => Some(err),
        }
    } else {
        None
    };
    // `resolved` owns the staging directory: it must outlive the read.
    let resolved = crate::util::probe_archive(input, SUPPORTED_INFO_EXTENSIONS, cancel).and_then(
        |selection| {
            let member = selection.as_ref().map(|s| ArchiveMemberInfo {
                name: s.member_name().to_string(),
                candidates: s.candidates(),
            });
            let resolved = crate::util::resolve_input_with_selection(
                input,
                SUPPORTED_INFO_EXTENSIONS,
                selection,
                cancel,
            )?;
            Ok((resolved, member))
        },
    );
    // Extracting an archive member can take long; do not read what the
    // caller already cancelled.
    if cancel.is_cancelled() {
        return Err(Cancelled.into());
    }
    let (resolved, member, title_bytes) = match (resolved, firmware_err) {
        (Ok((resolved, member)), _) => (resolved, member, None),
        (Err(_), Some(err)) => return Err(err.into()),
        // A CDN title's files carry no info extension, so an archive of
        // one is staged as its folder instead.
        (Err(err), None) if err.chain().any(|e| e.is::<NoMatchingMember>()) => {
            match crate::nintendo::cdn::stage_title_for_info(input, cancel) {
                Ok(Some((staged, bytes))) => (staged, None, Some(bytes)),
                Ok(None) => return Err(err),
                Err(cdn_err) => return Err(crate::util::archive::cancelled_or(cdn_err, cancel)),
            }
        }
        (Err(err), None) => return Err(err),
    };
    let opts = InfoOptions {
        basis: opts.basis.clone().or_else(|| Some(input.to_path_buf())),
        ..opts.clone()
    };
    let mut info = read_info_cancellable(resolved.path(), &opts, cancel)?;
    // Only the contents info reads were staged; the size counts every file
    // of the title, as on its folder.
    match (&mut info, title_bytes) {
        (InfoResult::Ctr(ctr), Some(bytes)) => ctr.physical_bytes = bytes,
        (InfoResult::Wad(wad), Some(bytes)) => wad.physical_bytes = bytes,
        _ => {}
    }
    Ok((info, member))
}

/// Reads Switch firmware info with the keyset [`switch_keys`] keeps of
/// `keys_path`, else the `prod.keys` found for `basis`. A keys file that
/// fails to load only fails the read once an NCA needs a key, so a
/// decrypted firmware `.dnsp` reads without one.
fn firmware_info(
    path: &Path,
    keys_path: Option<&Path>,
    basis: &Path,
    cancel: &CancelToken,
) -> NxResult<NxFirmwareInfo> {
    let (keys, keys_err) = match load_keyset(switch_keys(keys_path), &keys_dirs(Some(basis))) {
        Ok(keys) => (keys, None),
        Err(err) => (KeySet::default(), Some(err)),
    };
    match (read_firmware_info(path, &keys, cancel), keys_err) {
        (Err(NxError::MissingKey { .. }), Some(err)) => Err(err),
        (result, _) => result,
    }
}

/// Extension picks the console; magic bytes break ties for the
/// disc-image extensions (`.iso`, `.rvz`) shared by GameCube and Wii.
/// A folder with NCAs at its top level is read as Switch firmware, and
/// so is a `.dnsp` holding one or a folder no title layout claims whose
/// NCAs sit one level down.
///
/// The console keys of `opts.keys_path` are read first; without it, a build
/// without embedded keys searches for key files beside the basis.
///
/// # Errors
/// Fails when `opts.keys_path` is missing or holds no key rom-converto uses
/// (see [`crate::keys::console::prepare_any`]), or when the file cannot be read.
pub fn read_info(path: &Path, opts: &InfoOptions) -> Result<InfoResult> {
    let basis = opts.basis.as_deref().unwrap_or(path);
    crate::keys::console::prepare_any(opts.keys_path.as_deref(), Some(basis))?;
    // These callers hold no token, so their firmware reads run to the end.
    read_info_cancellable(path, opts, &CancelToken::new())
}

/// [`read_info`] whose firmware reads stop once `cancel` fires.
fn read_info_cancellable(
    path: &Path,
    opts: &InfoOptions,
    cancel: &CancelToken,
) -> Result<InfoResult> {
    let basis = opts.basis.as_deref().unwrap_or(path);
    let firmware = |dir: &Path| -> Result<InfoResult> {
        Ok(InfoResult::NxFirmware(firmware_info(
            dir,
            opts.keys_path.as_deref(),
            basis,
            cancel,
        )?))
    };
    let kind = if path.is_dir() {
        let listing = FolderListing::read(path)?;
        if listing.files.iter().any(|name| is_firmware_nca(name)) {
            return firmware(path);
        }
        match detect_listed_dir(path, &listing) {
            Some(kind) => kind,
            // A dump whose NCAs sit one level down is firmware only when no
            // title layout claims the folder.
            None => match nested_firmware_dir(path) {
                Some(dir) => return firmware(&dir),
                None => detect_unclaimed_dir(path, &listing)?,
            },
        }
    } else {
        detect_console(path)?
    };
    match kind {
        DetectedConsole::Chd => {
            let key = crate::sony::ps3::Ps3KeySource::new(basis, path, opts.key.clone());
            Ok(InfoResult::Chd(crate::disc::chd::info::read_info_with_key(
                path, &key,
            )?))
        }
        DetectedConsole::Cso => Ok(InfoResult::Cso(crate::cso::info::read_info(path)?)),
        DetectedConsole::Ctr => {
            let seeds = crate::nintendo::ctr::seed::SeedSource::new(basis, opts.seeddb.clone())?;
            Ok(InfoResult::Ctr(crate::nintendo::ctr::info::read_info(
                path, &seeds,
            )?))
        }
        DetectedConsole::Dol => Ok(InfoResult::Dol(crate::nintendo::dol::info::read_info(
            path,
        )?)),
        DetectedConsole::Rvl => Ok(InfoResult::Rvl(crate::nintendo::rvl::info::read_info(
            path,
        )?)),
        DetectedConsole::Wad => Ok(InfoResult::Wad(crate::nintendo::rvl::info::read_wad_info(
            path,
        )?)),
        DetectedConsole::Wup => {
            let key = crate::nintendo::wup::disc::DiscKeySource::new(basis, path, opts.key.clone());
            Ok(InfoResult::Wup(crate::nintendo::wup::info::read_info(
                path, &key,
            )?))
        }
        // A game `.dnsp` fails the firmware read in many ways (no firmware
        // titles, an NCA the read needs a key for, a short entry); each
        // falls back to the game info it always got.
        DetectedConsole::Nx if has_ext(path, "dnsp") => {
            match firmware_info(path, opts.keys_path.as_deref(), basis, cancel) {
                Ok(info) => Ok(InfoResult::NxFirmware(info)),
                Err(_) if cancel.is_cancelled() => Err(Cancelled.into()),
                Err(_) => Ok(InfoResult::Nx(crate::nintendo::nx::info::read_info(
                    path,
                    opts.keys_path.as_deref(),
                    &keys_dirs(Some(basis)),
                )?)),
            }
        }
        DetectedConsole::Nx => Ok(InfoResult::Nx(crate::nintendo::nx::info::read_info(
            path,
            opts.keys_path.as_deref(),
            &keys_dirs(Some(basis)),
        )?)),
        DetectedConsole::Nup => Ok(InfoResult::Nup(crate::nintendo::nup::info::read_info(
            path,
        )?)),
        DetectedConsole::Nxar => Ok(InfoResult::Nxar(crate::nintendo::nxar::info::read_info(
            path,
        )?)),
        DetectedConsole::NxRaw => Ok(InfoResult::NxRaw(crate::nintendo::nx::pack::read_raw_info(
            path,
        )?)),
        DetectedConsole::Xbox => Ok(InfoResult::Xbox(crate::microsoft::xbox::read_info(path)?)),
        // sniff_xdvdfs also reports Xenon for a 360 XDVDFS *disc image*
        // (extension .iso/.rvz), not just a .zar container; only the
        // latter is a ZArchive the xenon reader can actually open.
        DetectedConsole::Xenon if !is_zar_extension(path) => {
            Ok(InfoResult::Xbox(crate::microsoft::xbox::read_info(path)?))
        }
        DetectedConsole::Xenon => Ok(InfoResult::Xenon(crate::microsoft::xenon::read_info(path)?)),
        DetectedConsole::XboxFolder => Ok(InfoResult::XboxFolder(
            crate::microsoft::folder::read_info(path)?,
        )),
        DetectedConsole::God => Ok(InfoResult::God(crate::microsoft::xenon::read_god_info(
            path,
        )?)),
        DetectedConsole::X1z => Ok(InfoResult::X1z(crate::microsoft::x1z::read_info(path)?)),
        DetectedConsole::Ps3 if path.is_dir() || is_zar_extension(path) => Ok(InfoResult::Ps3(
            crate::sony::ps3::read_folder_info(path).context("ps3 info")?,
        )),
        DetectedConsole::Ps3 => {
            let key = crate::sony::ps3::Ps3KeySource::new(basis, path, opts.key.clone());
            Ok(InfoResult::Ps3(
                crate::sony::ps3::read_ps3_info(path, &key).context("ps3 info")?,
            ))
        }
        DetectedConsole::Psx => Ok(InfoResult::Psx(crate::sony::read_psx_info(path)?)),
        DetectedConsole::Psp => Ok(InfoResult::Psp(crate::sony::read_psp_info(path)?)),
        DetectedConsole::LaserDisc => Ok(InfoResult::LaserDisc(
            crate::disc::laserdisc::info::read_info(path)?,
        )),
        DetectedConsole::Ntr => Ok(InfoResult::Ntr(crate::nintendo::ntr::info::read_info(
            path,
        )?)),
        DetectedConsole::Retro => Ok(InfoResult::Retro(retro::read_info(path)?)),
        DetectedConsole::Pbp if path.is_dir() => Ok(InfoResult::Pbp(
            crate::sony::psp::info::read_folder_info(path)?,
        )),
        DetectedConsole::Pbp => Ok(InfoResult::Pbp(crate::sony::psp::read_info(path)?)),
        DetectedConsole::Vpk if path.is_dir() => Ok(InfoResult::Vpk(
            crate::sony::vita::vpk::read_folder_info(path, cancel)?,
        )),
        DetectedConsole::Vpk => Ok(InfoResult::Vpk(crate::sony::vita::vpk::read_info(path)?)),
        DetectedConsole::Pkg => Ok(InfoResult::Pkg(crate::sony::vita::pkg::read_info(path)?)),
        DetectedConsole::Ps4Pkg if path.is_dir() || is_zar_extension(path) => Ok(
            InfoResult::Ps4Pkg(crate::sony::ps4::read_folder_info(path)?),
        ),
        DetectedConsole::Ps4Pkg => Ok(InfoResult::Ps4Pkg(crate::sony::ps4::pkg::read_info(path)?)),
        DetectedConsole::Ps5Pkg if path.is_dir() || is_zar_extension(path) => Ok(
            InfoResult::Ps5Pkg(crate::sony::ps5::read_folder_info(path)?),
        ),
        DetectedConsole::Ps5Pkg => Ok(InfoResult::Ps5Pkg(crate::sony::ps5::pkg::read_info(path)?)),
        DetectedConsole::Disc => Ok(InfoResult::Disc(crate::disc::info::read_info(path)?)),
        DetectedConsole::Playlist => Ok(InfoResult::Playlist(crate::playlist::info::read_info(
            path, opts, cancel,
        )?)),
    }
}

/// True for `.zar` (case-insensitive), the only extension `detect_console`
/// ever maps to `Xenon` for an actual ZArchive container.
fn is_zar_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("zar"))
}

/// Console family identified by [`detect_console`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectedConsole {
    Chd,
    Cso,
    Ctr,
    Dol,
    Rvl,
    Wad,
    Wup,
    Nx,
    Nup,
    Nxar,
    NxRaw,
    Xbox,
    Xenon,
    XboxFolder,
    God,
    X1z,
    Ps3,
    Psx,
    Psp,
    LaserDisc,
    Ntr,
    Retro,
    Pbp,
    Vpk,
    Pkg,
    Ps4Pkg,
    Ps5Pkg,
    /// A cue sheet or ISO of a disc no console reader claims.
    Disc,
    Playlist,
}

/// The constant folder label for a detected console, shared by output-path
/// templating and the `organize` runner's fallback naming so both spell each
/// system the same way. Returns `None` for [`DetectedConsole::Psx`],
/// [`DetectedConsole::Retro`] and [`DetectedConsole::XboxFolder`], whose
/// labels depend on parsed metadata, for [`DetectedConsole::Disc`], which
/// names no console, and for [`DetectedConsole::Playlist`], whose entries
/// may be any console.
pub fn console_label(kind: DetectedConsole) -> Option<&'static str> {
    match kind {
        DetectedConsole::Chd => Some("CHD"),
        DetectedConsole::Cso => Some("CSO"),
        DetectedConsole::Ctr => Some("3DS"),
        DetectedConsole::Dol => Some("GameCube"),
        DetectedConsole::Rvl | DetectedConsole::Wad => Some("Wii"),
        DetectedConsole::Wup => Some("WiiU"),
        DetectedConsole::Nx
        | DetectedConsole::Nup
        | DetectedConsole::Nxar
        | DetectedConsole::NxRaw => Some("Switch"),
        DetectedConsole::Xbox => Some("Xbox"),
        DetectedConsole::Xenon | DetectedConsole::God => Some("Xbox 360"),
        DetectedConsole::X1z => Some("Xbox One / Series X|S"),
        DetectedConsole::Ps3 => Some("PS3"),
        DetectedConsole::Psp | DetectedConsole::Pbp => Some("PSP"),
        DetectedConsole::LaserDisc => Some("LaserDisc"),
        DetectedConsole::Ntr => Some("NDS"),
        DetectedConsole::Vpk | DetectedConsole::Pkg => Some("Vita"),
        DetectedConsole::Ps4Pkg => Some("PS4"),
        DetectedConsole::Ps5Pkg => Some("PS5"),
        DetectedConsole::Psx
        | DetectedConsole::Retro
        | DetectedConsole::XboxFolder
        | DetectedConsole::Disc
        | DetectedConsole::Playlist => None,
    }
}

/// Detect which console family a path belongs to. Extension first, magic
/// bytes as a tiebreaker for the disc-image cases where the same extension
/// (`.iso`) could be GameCube or Wii.
pub fn detect_console(path: &Path) -> Result<DetectedConsole> {
    let lower_ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());

    if path.is_dir() {
        let listing = FolderListing::read(path)?;
        return match detect_listed_dir(path, &listing) {
            Some(kind) => Ok(kind),
            None => detect_unclaimed_dir(path, &listing),
        };
    }

    match lower_ext.as_deref() {
        Some("chd") => return Ok(DetectedConsole::Chd),
        Some("cso") | Some("zso") | Some("dax") => return Ok(DetectedConsole::Cso),
        Some("cia") | Some("3ds") | Some("cci") | Some("cxi") | Some("ncch") | Some("zcia")
        | Some("zcci") | Some("zcxi") | Some("bcia") | Some("bcci") | Some("bcxi")
        | Some("z3dsx") | Some("3dsx") => {
            return Ok(DetectedConsole::Ctr);
        }
        Some("nsp") | Some("nsz") | Some("xci") | Some("xcz") | Some("dnsp") | Some("dxci") => {
            return Ok(DetectedConsole::Nx);
        }
        Some("nup") => return Ok(DetectedConsole::Nup),
        Some("nx") => return Ok(DetectedConsole::Nxar),
        Some("wud") | Some("wux") | Some("wua") => return Ok(DetectedConsole::Wup),
        Some("gcm") => return Ok(DetectedConsole::Dol),
        Some("wbfs") => return Ok(DetectedConsole::Rvl),
        Some("wad") => return Ok(DetectedConsole::Wad),
        Some("gcz") | Some("wia") => return sniff_legacy_disc(path),
        Some("xiso") => return Ok(DetectedConsole::Xbox),
        Some("zar") if crate::sony::ps3::is_disc_zar(path) => return Ok(DetectedConsole::Ps3),
        // PS4 goes first, since a PS4 title of a game that is also out on PS5
        // can hold a `param.json` beside its `param.sfo`.
        Some("zar") if crate::sony::ps4::is_title_zar(path) => return Ok(DetectedConsole::Ps4Pkg),
        Some("zar") if crate::sony::ps5::is_game_zar(path) => return Ok(DetectedConsole::Ps5Pkg),
        Some("zar") => return Ok(DetectedConsole::Xenon),
        Some("x1z") => return Ok(DetectedConsole::X1z),
        Some("cue") => return Ok(sniff_cue(path)),
        Some("avi") => return Ok(DetectedConsole::LaserDisc),
        Some("nds") | Some("dsi") => return Ok(DetectedConsole::Ntr),
        Some("pbp") => return Ok(DetectedConsole::Pbp),
        Some("vpk") => return Ok(DetectedConsole::Vpk),
        Some("pkg") => return sniff_pkg(path),
        // A sheet of other images, so it stays out of SUPPORTED_INFO_EXTENSIONS.
        Some("m3u") => return Ok(DetectedConsole::Playlist),
        Some("ngc") => return sniff_ngc(path),
        Some("iso") | Some("rvz") => return sniff_disc_magic(path),
        Some(ext) if retro::RETRO_EXTENSIONS.contains(&ext) => {
            return Ok(DetectedConsole::Retro);
        }
        _ if crate::nintendo::disc::wbfs::reader::split_head(path).is_some() => {
            return Ok(DetectedConsole::Rvl);
        }
        // A Games on Demand header is named after its media id, so only a
        // file without an extension is worth sniffing.
        None if crate::microsoft::xenon::is_god_header(path) => {
            return Ok(DetectedConsole::God);
        }
        _ => {}
    }

    Err(anyhow!(
        "could not detect console for path: {}",
        path.display()
    ))
}

/// The console of a title folder whose layout [`read_info`] reads, or
/// `None` for any other folder. Only file names and one TMD header are
/// read, so a folder walk can afford it.
pub fn detect_dir(path: &Path) -> Option<DetectedConsole> {
    detect_listed_dir(path, &FolderListing::read(path).ok()?)
}

/// The regular files and the folders directly in a folder, from one
/// listing that follows no link. An entry that does not read or whose name
/// is not UTF-8 is left out.
struct FolderListing {
    files: Vec<String>,
    dirs: Vec<String>,
}

impl FolderListing {
    fn read(dir: &Path) -> Result<Self> {
        let mut listing = Self {
            files: Vec::new(),
            dirs: Vec::new(),
        };
        let entries = std::fs::read_dir(dir)
            .with_context(|| format!("cannot list folder: {}", dir.display()))?;
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if kind.is_file() {
                listing.files.push(name);
            } else if kind.is_dir() {
                listing.dirs.push(name);
            }
        }
        Ok(listing)
    }

    fn has_file(&self, name: &str) -> bool {
        self.files
            .iter()
            .any(|file| file.eq_ignore_ascii_case(name))
    }
}

/// [`detect_dir`] on the `listing` of `path`.
fn detect_listed_dir(path: &Path, listing: &FolderListing) -> Option<DetectedConsole> {
    use crate::nintendo::tmd::{Platform, tmd_platform};

    let loadiine = ["meta/meta.xml", "code/app.xml", "code/cos.xml"]
        .iter()
        .all(|name| path.join(name).is_file());
    if loadiine {
        return Some(DetectedConsole::Wup);
    }
    if crate::nintendo::nx::pack::is_raw_dump(path) {
        return Some(DetectedConsole::NxRaw);
    }
    if crate::microsoft::x1z::has_manifest(path) {
        return Some(DetectedConsole::X1z);
    }
    if listing.has_file("default.xbe") || listing.has_file("default.xex") {
        return Some(DetectedConsole::XboxFolder);
    }
    // A Games on Demand title folder, or its content-type folder.
    if path.file_name().is_some_and(|name| name == "00007000")
        || listing.dirs.iter().any(|dir| dir == "00007000")
    {
        return Some(DetectedConsole::God);
    }
    if crate::sony::psp::info::is_folder(path) {
        return Some(DetectedConsole::Pbp);
    }
    if crate::sony::vita::vpk::is_folder(path) {
        return Some(DetectedConsole::Vpk);
    }
    if crate::sony::ps3::is_disc_folder(path) {
        return Some(DetectedConsole::Ps3);
    }
    // PS4 before PS5, as for a `.zar` in [`detect_console`].
    if crate::sony::ps4::is_title_folder(path) {
        return Some(DetectedConsole::Ps4Pkg);
    }
    if crate::sony::ps5::is_game_folder(path) {
        return Some(DetectedConsole::Ps5Pkg);
    }
    let tmd = pick_nus_names(&listing.files)?.tmd;
    // Wii and 3DS CDN folders hold a TMD under the same names.
    match tmd_platform(&path.join(tmd)).ok()??.0 {
        Platform::Wup => Some(DetectedConsole::Wup),
        Platform::Ctr => Some(DetectedConsole::Ctr),
        Platform::Rvl => Some(DetectedConsole::Wad),
    }
}

/// The console of a folder [`detect_dir`] leaves unclaimed, when `info`
/// reads that folder alone. A batch walks into such a folder instead, so
/// every game in it is its own entry.
fn detect_unclaimed_dir(path: &Path, listing: &FolderListing) -> Result<DetectedConsole> {
    // A TMD whose header did not read goes to the Wii U reader, which
    // says what is wrong with it.
    if pick_nus_names(&listing.files).is_some() {
        return Ok(DetectedConsole::Wup);
    }
    // The folder `xenon convert` writes holds the title folder.
    let holds_god_title = listing
        .dirs
        .iter()
        .any(|dir| crate::microsoft::xenon::holds_god_header(&path.join(dir).join("00007000")));
    if holds_god_title {
        return Ok(DetectedConsole::God);
    }
    // Dump tools put the package in a subfolder such as `Mount`.
    if crate::microsoft::x1z::subfolder_has_manifest(path) {
        return Ok(DetectedConsole::X1z);
    }
    // A folder of game folders, as `psx to-pbp` writes, reads its first game.
    if listing
        .dirs
        .iter()
        .any(|dir| path.join(dir).join("EBOOT.PBP").is_file())
    {
        return Ok(DetectedConsole::Pbp);
    }
    Err(anyhow!(
        "{} is not a folder layout info reads. It reads Wii U loadiine folders, Wii U, 3DS \
         and Wii NUS or CDN folders, Switch RAW dumps and firmware folders, extracted Xbox \
         and Xbox 360 games, Games on Demand trees, Xbox One and Xbox Series X|S dump \
         folders, psx to-pbp and PSP extract folders, Vita extract folders, PS3 disc \
         folders, PS4 title folders, and PS5 game folders",
        path.display()
    ))
}

/// A `.pkg` is either the legacy PSN package (`PKG`, PSP/PS3/Vita) or
/// a PS4/PS5 `CNT` container, which a PS5 package may wrap in a FIH or
/// LIH image.
fn sniff_pkg(path: &Path) -> Result<DetectedConsole> {
    use std::fs::File;
    use std::io::Read;

    let mut f = File::open(path)?;
    let mut magic = [0u8; 4];
    if f.read_exact(&mut magic).is_ok() && magic == [0x7F, b'P', b'K', b'G'] {
        return Ok(DetectedConsole::Pkg);
    }

    match crate::sony::ps4::cnt::detect(path)? {
        Some(CntPlatform::Ps4) => Ok(DetectedConsole::Ps4Pkg),
        Some(CntPlatform::Ps5) => Ok(DetectedConsole::Ps5Pkg),
        None => Err(anyhow!(
            "could not detect pkg family for path: {}",
            path.display()
        )),
    }
}

/// `.ngc` is a Neo Geo Pocket Color extension, but GameCube dumps in the
/// wild also use it, so the header has to break the tie.
fn sniff_ngc(path: &Path) -> Result<DetectedConsole> {
    use std::fs::File;
    use std::io::Read;

    let mut f = File::open(path)?;
    let mut head = [0u8; 0x20];
    f.read_exact(&mut head)?;

    if &head[..28] == b"COPYRIGHT BY SNK CORPORATION"
        || &head[..28] == b" LICENSED BY SNK CORPORATION"
    {
        return Ok(DetectedConsole::Retro);
    }
    if head[0x1C..0x20] == [0xC2, 0x33, 0x9F, 0x3D] {
        return Ok(DetectedConsole::Dol);
    }

    Err(anyhow!(
        "ngc file at {} carries neither the Neo Geo Pocket license string nor the GameCube disc magic",
        path.display()
    ))
}

/// Distinguishes GameCube from Wii for a `.gcz` or `.wia` container: opens
/// it through [`crate::nintendo::disc::input::open_disc_input`] to
/// decompress it transparently, then checks the same disc-id magic
/// [`sniff_disc_magic`] uses for a plain `.iso`.
fn sniff_legacy_disc(path: &Path) -> Result<DetectedConsole> {
    use std::io::Read;

    let mut reader = crate::nintendo::disc::input::open_disc_input_with_lookahead(path, 1)?;
    let mut head = [0u8; 0x20];
    reader.read_exact(&mut head)?;

    if head[0x18..0x1C] == [0x5D, 0x1C, 0x9E, 0xA3] {
        return Ok(DetectedConsole::Rvl);
    }
    if head[0x1C..0x20] == [0xC2, 0x33, 0x9F, 0x3D] {
        return Ok(DetectedConsole::Dol);
    }

    Err(anyhow!(
        "disc file at {} does not match GameCube or Wii magic",
        path.display()
    ))
}

/// A cue sheet is a Sega disc when the file its first `FILE` entry names
/// opens with a Sega disc hardware id, and a PlayStation disc when its
/// data track holds a PlayStation-family ISO9660 volume. Any other sheet,
/// including one that cannot be read, is a generic disc.
fn sniff_cue(path: &Path) -> DetectedConsole {
    let sega = crate::sega::cue_first_file(path)
        .and_then(|bin| crate::sega::read_disc_head(&bin))
        .is_ok_and(|head| crate::sega::probe_sega_disc(&head).is_some());
    if sega {
        return DetectedConsole::Retro;
    }
    let playstation = crate::sony::disc_source::CueSectors::open(path)
        .and_then(|mut src| crate::util::iso9660::read_volume(&mut src))
        .is_ok_and(|volume| volume.is_some_and(|v| v.kind != DiscKind::UnknownIso));
    if playstation {
        DetectedConsole::Psx
    } else {
        DetectedConsole::Disc
    }
}

fn sniff_disc_magic(path: &Path) -> Result<DetectedConsole> {
    use std::fs::File;
    use std::io::{Read, Seek, SeekFrom};

    let mut f = File::open(path)?;
    let mut head = [0u8; 4];
    f.read_exact(&mut head)?;

    // RVZ wraps the original disc; route to Wii or GameCube based on
    // the embedded disc id.
    if head == [b'R', b'V', b'Z', 0x01] {
        // RVZ stores the original disc head[0..0x80] at file offset 0x58.
        let mut disc_head = [0u8; 0x80];
        f.seek(SeekFrom::Start(0x58))?;
        f.read_exact(&mut disc_head)?;
        if disc_head[0x18..0x1C] == [0x5D, 0x1C, 0x9E, 0xA3] {
            return Ok(DetectedConsole::Rvl);
        }
        if disc_head[0x1C..0x20] == [0xC2, 0x33, 0x9F, 0x3D] {
            return Ok(DetectedConsole::Dol);
        }
        return Err(anyhow!(
            "rvz file at {} does not embed a Wii or GameCube disc",
            path.display()
        ));
    }

    let mut buf = [0u8; 4];
    f.seek(SeekFrom::Start(0x18))?;
    f.read_exact(&mut buf)?;
    if buf == [0x5D, 0x1C, 0x9E, 0xA3] {
        return Ok(DetectedConsole::Rvl);
    }

    f.seek(SeekFrom::Start(0x1C))?;
    f.read_exact(&mut buf)?;
    if buf == [0xC2, 0x33, 0x9F, 0x3D] {
        return Ok(DetectedConsole::Dol);
    }

    if let Ok(console) = sniff_xdvdfs(&mut f) {
        return Ok(console);
    }

    match crate::util::iso9660::detect_disc_kind_file(&f)? {
        DiscKind::Ps1 | DiscKind::Ps2Cd | DiscKind::Ps2Dvd => return Ok(DetectedConsole::Psx),
        DiscKind::Psp => return Ok(DetectedConsole::Psp),
        DiscKind::Ps3 => return Ok(DetectedConsole::Ps3),
        DiscKind::UnknownIso => {}
    }

    // Saturn, Sega CD, and Dreamcast discs are ISO9660 too; they identify
    // themselves through the hardware id in their first sector instead.
    if let Ok(head) = crate::sega::read_disc_head(path)
        && crate::sega::probe_sega_disc(&head).is_some()
    {
        return Ok(DetectedConsole::Retro);
    }

    if has_ext(path, "iso") {
        return Ok(DetectedConsole::Disc);
    }
    Err(anyhow!(
        "disc file at {} does not match GameCube, Wii, Xbox, Xbox 360, PS3, PS1, PS2, PSP, Saturn, Sega CD, or Dreamcast magic",
        path.display()
    ))
}

/// Distinguishes Original Xbox from Xbox 360 for an `.iso` that missed the
/// GameCube/Wii magic checks above: probes the shared XDVDFS disc
/// filesystem with the widest known base-offset list, then classifies by
/// partition kind. A `Trimmed` (base 0) image carries no base-offset hint,
/// so its root directory is checked for a `default.xex` entry instead.
fn sniff_xdvdfs<R: std::io::Read + std::io::Seek>(reader: &mut R) -> Result<DetectedConsole> {
    use crate::microsoft::xdvdfs::{
        PartitionKind, X360_PROBE_BASES, XdvdfsVolume, walk_root_table,
    };

    let volume = XdvdfsVolume::probe(reader, &X360_PROBE_BASES)?;
    match volume.kind {
        PartitionKind::Xgd1 => Ok(DetectedConsole::Xbox),
        PartitionKind::Xgd2 | PartitionKind::Xgd3 | PartitionKind::X360Extra(_) => {
            Ok(DetectedConsole::Xenon)
        }
        PartitionKind::Trimmed => {
            let mut has_default_xex = false;
            walk_root_table(reader, &volume, |entry| {
                if entry.name_str().eq_ignore_ascii_case("default.xex") {
                    has_default_xex = true;
                }
                Ok(())
            })?;
            Ok(if has_default_xex {
                DetectedConsole::Xenon
            } else {
                DetectedConsole::Xbox
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkg_extension_is_split_by_magic() {
        use crate::sony::ps4::cnt::test_fixtures::{Entry, build_cnt, wrap_fih};

        let dir = tempfile::tempdir().unwrap();
        let entry = |id: u32, name: &'static str| Entry {
            id,
            name: Some(name),
            data: vec![0u8; 8],
            encrypted: false,
        };

        let legacy = dir.path().join("legacy.pkg");
        std::fs::write(&legacy, b"\x7FPKG\x80\x01\x00\x02padding padding").unwrap();
        assert_eq!(detect_console(&legacy).unwrap(), DetectedConsole::Pkg);

        let ps4 = dir.path().join("ps4.pkg");
        std::fs::write(&ps4, build_cnt(0x1A, 0, &[entry(0x1000, "param.sfo")])).unwrap();
        assert_eq!(detect_console(&ps4).unwrap(), DetectedConsole::Ps4Pkg);

        let ps5 = dir.path().join("ps5.pkg");
        let cnt = build_cnt(0x20, 0, &[entry(0x2000, "param.json")]);
        std::fs::write(&ps5, &cnt).unwrap();
        assert_eq!(detect_console(&ps5).unwrap(), DetectedConsole::Ps5Pkg);

        let fih = dir.path().join("fih.pkg");
        std::fs::write(&fih, wrap_fih(&cnt, 0x80, 0x2000, 0x1000)).unwrap();
        assert_eq!(detect_console(&fih).unwrap(), DetectedConsole::Ps5Pkg);

        let junk = dir.path().join("junk.pkg");
        std::fs::write(&junk, b"not a package at all").unwrap();
        let err = detect_console(&junk).unwrap_err().to_string();
        assert!(err.contains("could not detect pkg family"), "{err}");
    }

    #[test]
    fn content_kind_serializes_snake_case_and_displays() {
        assert_eq!(
            serde_json::to_string(&ContentKind::Dlc).expect("serialize"),
            "\"dlc\""
        );
        assert_eq!(ContentKind::Dlc.display_name(), "DLC");
        assert_eq!(ContentKind::Update.display_name(), "Update");
    }

    #[test]
    fn multilingual_primary_prefers_english() {
        let m = MultilingualString::from_pairs([
            (LanguageCode::Japanese, "ジャパン".to_string()),
            (LanguageCode::English, "England".to_string()),
            (LanguageCode::French, "Francais".to_string()),
        ]);
        assert_eq!(m.primary(), Some("England"));
    }

    #[test]
    fn multilingual_primary_falls_back_to_first() {
        let m = MultilingualString::from_pairs([
            (LanguageCode::German, "Deutsch".to_string()),
            (LanguageCode::French, "Francais".to_string()),
        ]);
        assert_eq!(m.primary(), Some("Deutsch"));
    }

    #[test]
    fn multilingual_from_pairs_drops_empty() {
        let m = MultilingualString::from_pairs([
            (LanguageCode::English, "Hi".to_string()),
            (LanguageCode::German, String::new()),
        ]);
        assert_eq!(m.entries.len(), 1);
    }

    #[test]
    fn detect_chd_by_extension() {
        let r = detect_console(Path::new("/tmp/disc.chd")).unwrap();
        assert_eq!(r, DetectedConsole::Chd);
    }

    #[test]
    fn detect_m3u_as_a_playlist_outside_the_supported_extensions() {
        for name in ["game.m3u", "GAME.M3U"] {
            let r = detect_console(Path::new("/tmp").join(name).as_path()).unwrap();
            assert_eq!(r, DetectedConsole::Playlist, "{name}");
        }
        assert!(!SUPPORTED_INFO_EXTENSIONS.contains(&"m3u"));
        assert_eq!(console_label(DetectedConsole::Playlist), None);
    }

    #[test]
    fn info_on_an_m3u_lists_its_discs() {
        use crate::sony::psx::pbp::test_fixtures::{ps1_data_track, write_disc};

        let dir = tempfile::tempdir().unwrap();
        write_disc(dir.path(), "a", &ps1_data_track("SLUS_999.98", 40));
        write_disc(dir.path(), "b", &ps1_data_track("SLUS_999.97", 40));
        let m3u = dir.path().join("game.m3u");
        std::fs::write(&m3u, "a.cue\nb.cue\n").unwrap();

        let info = read_input_info(&m3u, &InfoOptions::default(), &CancelToken::new()).unwrap();
        let InfoResult::Playlist(playlist) = info else {
            panic!("expected a playlist, got {info:?}");
        };
        let ids: Vec<Option<&str>> = playlist
            .entries
            .iter()
            .map(|e| match e.info.as_deref() {
                Some(InfoResult::Psx(psx)) => psx.title_id.as_deref(),
                _ => None,
            })
            .collect();
        assert_eq!(ids, [Some("SLUS-99998"), Some("SLUS-99997")]);
    }

    #[test]
    fn detect_laserdisc_by_extension() {
        let r = detect_console(Path::new("/tmp/capture.avi")).unwrap();
        assert_eq!(r, DetectedConsole::LaserDisc);
    }

    #[test]
    fn detect_ctr_by_extension() {
        for ext in ["cia", "3ds", "cci", "cxi"] {
            let p = format!("/tmp/x.{}", ext);
            let r = detect_console(Path::new(&p)).unwrap();
            assert_eq!(r, DetectedConsole::Ctr, "ext {} should route to Ctr", ext);
        }
    }

    #[test]
    fn detect_compressed_ctr_by_extension() {
        for ext in ["zcia", "zcci", "zcxi", "z3dsx"] {
            let p = format!("/tmp/x.{}", ext);
            let r = detect_console(Path::new(&p)).unwrap();
            assert_eq!(r, DetectedConsole::Ctr, "ext {} should route to Ctr", ext);
        }
    }

    #[test]
    fn detect_dax_by_extension() {
        let r = detect_console(Path::new("/tmp/disc.dax")).unwrap();
        assert_eq!(r, DetectedConsole::Cso);
    }

    #[test]
    fn detect_3dsx_by_extension() {
        let r = detect_console(Path::new("/tmp/homebrew.3dsx")).unwrap();
        assert_eq!(r, DetectedConsole::Ctr);
    }

    #[test]
    fn detect_nx_by_extension() {
        for ext in ["nsp", "nsz", "xci", "xcz", "dnsp", "dxci"] {
            let p = format!("/tmp/x.{}", ext);
            let r = detect_console(Path::new(&p)).unwrap();
            assert_eq!(r, DetectedConsole::Nx, "ext {} should route to Nx", ext);
        }
        assert_eq!(
            detect_console(Path::new("/tmp/x.nup")).unwrap(),
            DetectedConsole::Nup
        );
        assert_eq!(
            detect_console(Path::new("/tmp/x.NX")).unwrap(),
            DetectedConsole::Nxar
        );
    }

    #[test]
    fn detect_xbox_and_xenon_by_extension() {
        let r = detect_console(Path::new("/tmp/game.xiso")).unwrap();
        assert_eq!(r, DetectedConsole::Xbox);
        let r = detect_console(Path::new("/tmp/game.zar")).unwrap();
        assert_eq!(r, DetectedConsole::Xenon);
        let r = detect_console(Path::new("/tmp/game.X1Z")).unwrap();
        assert_eq!(r, DetectedConsole::X1z);
    }

    /// Builds a full 0x800-byte XDVDFS volume descriptor sector.
    fn build_xdvdfs_descriptor(root_sector: u32, root_size: u32) -> Vec<u8> {
        use crate::microsoft::xdvdfs::VOLUME_MAGIC;

        let mut d = vec![0u8; 0x800];
        d[0..20].copy_from_slice(VOLUME_MAGIC);
        d[0x14..0x18].copy_from_slice(&root_sector.to_le_bytes());
        d[0x18..0x1C].copy_from_slice(&root_size.to_le_bytes());
        d[0x1C..0x24].copy_from_slice(&0u64.to_le_bytes());
        d[0x7EC..0x800].copy_from_slice(VOLUME_MAGIC);
        d
    }

    /// A single root-level file dirent with no children.
    fn encode_root_file_dirent(name: &[u8]) -> Vec<u8> {
        let mut e = Vec::with_capacity(14 + name.len());
        e.extend_from_slice(&0u16.to_le_bytes()); // left
        e.extend_from_slice(&0u16.to_le_bytes()); // right
        e.extend_from_slice(&0u32.to_le_bytes()); // start_sector
        e.extend_from_slice(&0u32.to_le_bytes()); // size
        e.push(0); // attributes: plain file
        e.push(name.len() as u8);
        e.extend_from_slice(name);
        e
    }

    /// A trimmed (base-0) XDVDFS image whose root directory holds a single
    /// named file, for the Xbox-vs-Xbox-360 disambiguation tests.
    fn build_trimmed_xdvdfs_iso(root_entry_name: &[u8]) -> Vec<u8> {
        use crate::microsoft::xdvdfs::{SECTOR_SIZE, VOLUME_DESCRIPTOR_SECTOR};

        let root_sector = 40u32;
        let mut root = vec![0xFFu8; SECTOR_SIZE as usize];
        let entry = encode_root_file_dirent(root_entry_name);
        root[0..entry.len()].copy_from_slice(&entry);

        let mut image = vec![0u8; ((root_sector as u64 + 1) * SECTOR_SIZE) as usize];
        let descriptor_off = (VOLUME_DESCRIPTOR_SECTOR as u64 * SECTOR_SIZE) as usize;
        image[descriptor_off..descriptor_off + 0x800]
            .copy_from_slice(&build_xdvdfs_descriptor(root_sector, SECTOR_SIZE as u32));
        let root_off = (root_sector as u64 * SECTOR_SIZE) as usize;
        image[root_off..root_off + root.len()].copy_from_slice(&root);
        image
    }

    #[test]
    fn detect_iso_with_default_xbe_root_is_original_xbox() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.iso");
        std::fs::write(&path, build_trimmed_xdvdfs_iso(b"DEFAULT.XBE")).unwrap();

        let r = detect_console(&path).unwrap();
        assert_eq!(r, DetectedConsole::Xbox);
    }

    #[test]
    fn detect_iso_with_default_xex_root_is_xbox_360() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.iso");
        std::fs::write(&path, build_trimmed_xdvdfs_iso(b"DEFAULT.XEX")).unwrap();

        let r = detect_console(&path).unwrap();
        assert_eq!(r, DetectedConsole::Xenon);
    }

    #[test]
    fn read_info_routes_x360_iso_to_xbox_variant() {
        use crate::microsoft::xdvdfs::PartitionKind;
        use std::io::{Seek, Write};

        const XGD2_BASE: u64 = 0x0FD9_0000;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.iso");
        let trimmed = build_trimmed_xdvdfs_iso(b"DEFAULT.XEX");

        let mut file = std::fs::File::create(&path).unwrap();
        file.seek(std::io::SeekFrom::Start(XGD2_BASE)).unwrap();
        file.write_all(&trimmed).unwrap();
        drop(file);

        let opts = InfoOptions::default();
        match read_info(&path, &opts).unwrap() {
            InfoResult::Xbox(info) => assert_eq!(info.kind, PartitionKind::Xgd2),
            other => panic!("expected Xbox variant, got {other:?}"),
        }
    }

    #[test]
    fn detect_an_unreadable_cue_as_a_generic_disc() {
        let r = detect_console(Path::new("/tmp/game.cue")).expect("detect cue");
        assert_eq!(r, DetectedConsole::Disc);
    }

    /// A cue or iso that is neither PlayStation nor Sega reads as a
    /// generic disc, with or without an ISO9660 volume; any other
    /// extension keeps its own error.
    #[test]
    fn detect_other_cue_and_iso_discs_as_generic_discs() {
        use crate::util::iso9660::test_fixtures::{IsoSpec, make_iso};

        let dir = tempfile::tempdir().expect("temp dir");
        let iso9660 = make_iso(&IsoSpec {
            system_id: b"WIN32",
            volume_sectors: 20,
            root_entries: &[],
            file_content: &[],
        });
        for (name, bytes) in [
            ("iso9660.bin", iso9660.clone()),
            ("raw.bin", vec![0u8; 40 * 2048]),
        ] {
            std::fs::write(dir.path().join(name), bytes).expect("write bin");
            let cue = dir.path().join(name.replace(".bin", ".cue"));
            std::fs::write(
                &cue,
                format!(
                    "FILE \"{name}\" BINARY\r\n  TRACK 01 MODE1/2048\r\n    INDEX 01 00:00:00\r\n"
                ),
            )
            .expect("write cue");
            assert_eq!(detect_console(&cue).expect("detect"), DetectedConsole::Disc);
        }

        let iso = dir.path().join("game.iso");
        std::fs::write(&iso, &iso9660).expect("write iso");
        assert_eq!(detect_console(&iso).expect("detect"), DetectedConsole::Disc);
        let rvz = dir.path().join("game.rvz");
        std::fs::write(&rvz, &iso9660).expect("write rvz");
        assert!(detect_console(&rvz).is_err());
    }

    #[test]
    fn detect_cue_routes_sega_cd_to_retro_and_playstation_to_psx() {
        use crate::util::iso9660::test_fixtures::{IsoSpec, make_iso};

        let dir = tempfile::tempdir().expect("temp dir");

        let mut sega_bin = crate::sega::mcd::tests::cooked_sector();
        sega_bin.resize(2048 * 4, 0);
        std::fs::write(dir.path().join("sega.bin"), &sega_bin).expect("write bin");
        let sega_cue = dir.path().join("sega.cue");
        std::fs::write(
            &sega_cue,
            b"FILE \"sega.bin\" BINARY\r\n  TRACK 01 MODE1/2048\r\n    INDEX 01 00:00:00\r\n",
        )
        .expect("write cue");
        assert_eq!(
            detect_console(&sega_cue).expect("detect console"),
            DetectedConsole::Retro
        );

        std::fs::write(
            dir.path().join("ps1.bin"),
            make_iso(&IsoSpec {
                system_id: b"PLAYSTATION",
                volume_sectors: 250_000,
                root_entries: &[(b"SYSTEM.CNF;1", false)],
                file_content: b"BOOT = cdrom:\\SLUS_000.01;1\r\n",
            }),
        )
        .expect("write bin");
        let ps1_cue = dir.path().join("ps1.cue");
        std::fs::write(
            &ps1_cue,
            b"FILE \"ps1.bin\" BINARY\r\n  TRACK 01 MODE1/2048\r\n    INDEX 01 00:00:00\r\n",
        )
        .expect("write cue");
        assert_eq!(
            detect_console(&ps1_cue).expect("detect console"),
            DetectedConsole::Psx
        );
    }

    #[test]
    fn detect_sega_disc_isos_by_hardware_id() {
        let dir = tempfile::tempdir().expect("temp dir");
        for (name, sector) in [
            ("saturn.iso", crate::sega::saturn::tests::cooked_sector()),
            ("segacd.iso", crate::sega::mcd::tests::cooked_sector()),
            ("dc.iso", crate::sega::katana::tests::cooked_sector()),
            ("saturn_raw.iso", crate::sega::saturn::tests::raw_sector()),
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, &sector).expect("write image");
            assert_eq!(
                detect_console(&path).expect("detect console"),
                DetectedConsole::Retro,
                "{name}"
            );
        }
    }

    #[test]
    fn read_info_routes_a_gdi_to_dreamcast() {
        use retro::RetroDetails;

        let dir = tempfile::tempdir().expect("temp dir");
        let gdi = crate::sega::katana::tests::gdi_fixture(dir.path());

        assert_eq!(
            detect_console(&gdi).expect("detect console"),
            DetectedConsole::Retro
        );
        match read_info(&gdi, &InfoOptions::default()).expect("read gdi info") {
            InfoResult::Retro(retro) => match retro.details {
                RetroDetails::Dreamcast(dc) => assert_eq!(dc.product_number, "T-00001N"),
                other => panic!("expected Dreamcast details, got {other:?}"),
            },
            other => panic!("expected Retro variant, got {other:?}"),
        }
    }

    #[test]
    fn a_switch_only_keys_file_reads_other_consoles() {
        let dir = tempfile::tempdir().expect("temp dir");
        let gdi = crate::sega::katana::tests::gdi_fixture(dir.path());
        let prod = dir.path().join("prod.keys");
        std::fs::write(&prod, "header_key = 0000\n").expect("write prod.keys");
        let opts = InfoOptions {
            keys_path: Some(prod),
            ..Default::default()
        };

        let info = read_info(&gdi, &opts).expect("read gdi info");
        assert!(matches!(info, InfoResult::Retro(_)), "{info:?}");
        let info = read_input_info(&gdi, &opts, &CancelToken::new()).expect("read gdi info");
        assert!(matches!(info, InfoResult::Retro(_)), "{info:?}");
    }

    #[test]
    fn detect_playstation_isos_by_iso9660_probe() {
        use crate::util::iso9660::test_fixtures::{IsoSpec, make_iso};

        let dir = tempfile::tempdir().expect("temp dir");
        for (name, iso, want) in [
            (
                "ps2.iso",
                make_iso(&IsoSpec {
                    system_id: b"PLAYSTATION",
                    volume_sectors: 2_000_000,
                    root_entries: &[(b"SYSTEM.CNF;1", false)],
                    file_content: b"BOOT2 = cdrom0:\\SLUS_203.12;1\r\n",
                }),
                DetectedConsole::Psx,
            ),
            (
                "psp.iso",
                make_iso(&IsoSpec {
                    system_id: b"PSP GAME",
                    volume_sectors: 800_000,
                    root_entries: &[],
                    file_content: &[],
                }),
                DetectedConsole::Psp,
            ),
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, iso).expect("write image");
            assert_eq!(
                detect_console(&path).expect("detect console"),
                want,
                "{name}"
            );
        }
    }

    #[test]
    fn detect_nds_and_sony_handheld_by_extension() {
        for (ext, want) in [
            ("nds", DetectedConsole::Ntr),
            ("dsi", DetectedConsole::Ntr),
            ("pbp", DetectedConsole::Pbp),
            ("vpk", DetectedConsole::Vpk),
            // `.pkg` needs its magic read, so it is covered by
            // `pkg_extension_is_split_by_magic` instead.
        ] {
            let p = format!("/tmp/x.{}", ext);
            assert_eq!(
                detect_console(Path::new(&p)).expect("detect console"),
                want,
                "ext {ext}"
            );
        }
    }

    #[test]
    fn detect_retro_extensions_except_ngc() {
        for ext in retro::RETRO_EXTENSIONS.iter().filter(|e| **e != "ngc") {
            let p = format!("/tmp/x.{}", ext);
            assert_eq!(
                detect_console(Path::new(&p)).expect("detect console"),
                DetectedConsole::Retro,
                "ext {ext}"
            );
        }
    }

    #[test]
    fn detect_ngc_sniffs_neo_geo_pocket_and_gamecube() {
        let dir = tempfile::tempdir().expect("temp dir");

        let ngp = dir.path().join("snk.ngc");
        let mut rom = b"COPYRIGHT BY SNK CORPORATION".to_vec();
        rom.resize(0x100, 0);
        std::fs::write(&ngp, &rom).expect("write ngp");
        assert_eq!(
            detect_console(&ngp).expect("detect console"),
            DetectedConsole::Retro
        );

        let gc = dir.path().join("disc.ngc");
        let mut disc = vec![0u8; 0x100];
        disc[0x1C..0x20].copy_from_slice(&[0xC2, 0x33, 0x9F, 0x3D]);
        std::fs::write(&gc, &disc).expect("write gamecube");
        assert_eq!(
            detect_console(&gc).expect("detect console"),
            DetectedConsole::Dol
        );

        let unknown = dir.path().join("other.ngc");
        std::fs::write(&unknown, vec![0u8; 0x100]).expect("write unknown");
        assert!(detect_console(&unknown).is_err());
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn detect_gcz_and_wia_sniff_legacy_disc() {
        use crate::nintendo::disc::gcz::test_fixtures::make_gcz;
        use crate::nintendo::disc::wia::test_fixtures::make_wia;
        use crate::nintendo::dol::test_fixtures::make_fake_gamecube_iso;
        use crate::nintendo::rvl::test_fixtures::make_fake_wii_iso_with_partition;

        let dir = tempfile::tempdir().expect("temp dir");

        let gc_iso = make_fake_gamecube_iso(0x40000);
        let gcz = dir.path().join("game.gcz");
        std::fs::write(&gcz, make_gcz(&gc_iso, 0x8000, 0)).expect("write gcz");
        assert_eq!(
            detect_console(&gcz).expect("detect console"),
            DetectedConsole::Dol
        );

        let wii_iso = make_fake_wii_iso_with_partition(2);
        let wia = dir.path().join("game.wia");
        std::fs::write(&wia, make_wia(&wii_iso, 3, 0x20_0000)).expect("write wia");
        assert_eq!(
            detect_console(&wia).expect("detect console"),
            DetectedConsole::Rvl
        );
    }

    #[test]
    fn supported_extensions_cover_every_retro_extension() {
        for ext in retro::RETRO_EXTENSIONS {
            assert!(
                SUPPORTED_INFO_EXTENSIONS.contains(ext),
                "missing retro extension {ext}"
            );
        }
    }

    #[test]
    fn info_result_ntr_round_trips_via_json() {
        use crate::nintendo::ntr::info::NtrSecureAreaState;

        let r = InfoResult::Ntr(NtrInfo {
            game_title: "TEST GAME".to_string(),
            game_code: "ARCE".to_string(),
            secure_area: NtrSecureAreaState::Encrypted,
            ..Default::default()
        });
        let s = serde_json::to_string(&r).unwrap();
        assert!(s.contains("\"kind\":\"ntr\""));

        let back: InfoResult = serde_json::from_str(&s).unwrap();
        match back {
            InfoResult::Ntr(n) => {
                assert_eq!(n.game_code, "ARCE");
                assert_eq!(n.secure_area, NtrSecureAreaState::Encrypted);
            }
            _ => panic!("expected Ntr variant"),
        }
    }

    #[test]
    fn info_result_retro_round_trips_via_json() {
        use crate::nintendo::vue::VueInfo;
        use retro::RetroDetails;

        let r = InfoResult::Retro(RetroInfo {
            file_size: 1024,
            details: RetroDetails::VirtualBoy(VueInfo {
                title: "TEST".to_string(),
                maker_code: "01".to_string(),
                game_code: "VTEJ".to_string(),
                version: 0,
            }),
        });
        let s = serde_json::to_string(&r).unwrap();
        assert!(s.contains("\"kind\":\"retro\""));
        assert!(s.contains("\"system\":\"virtual_boy\""));

        let back: InfoResult = serde_json::from_str(&s).unwrap();
        match back {
            InfoResult::Retro(retro) => {
                assert_eq!(retro.file_size, 1024);
                assert!(matches!(retro.details, RetroDetails::VirtualBoy(_)));
            }
            _ => panic!("expected Retro variant"),
        }
    }

    #[test]
    fn detect_dir_recognizes_title_folder_layouts() {
        let other = tempfile::tempdir().unwrap();
        std::fs::write(other.path().join("readme.txt"), b"x").unwrap();
        assert_eq!(detect_dir(other.path()), None);
        let err = detect_console(other.path()).unwrap_err().to_string();
        assert!(err.contains("Switch RAW dumps"), "{err}");
        // A TMD too short to name its console still reads as Wii U, whose
        // reader reports the broken TMD.
        std::fs::write(other.path().join("tmd"), b"short").unwrap();
        assert_eq!(detect_dir(other.path()), None);
        assert_eq!(detect_console(other.path()).unwrap(), DetectedConsole::Wup);

        // An RSA-2048 TMD header: signature type, signature and padding,
        // issuer and versions, then the title ID and later the version.
        let tmd = |title_id: u64| {
            let mut bytes = vec![0u8; 4 + 0x100 + 0x3C + 0x4C + 8 + 0x48 + 2];
            bytes[..4].copy_from_slice(&0x0001_0004u32.to_be_bytes());
            let at = 4 + 0x100 + 0x3C + 0x4C;
            bytes[at..at + 8].copy_from_slice(&title_id.to_be_bytes());
            bytes
        };
        let nus = tempfile::tempdir().unwrap();
        std::fs::write(nus.path().join("title.tmd"), tmd(0x0005_0000_1010_2000)).unwrap();
        assert_eq!(detect_dir(nus.path()), Some(DetectedConsole::Wup));
        for (title_id, console) in [
            (0x0004_0000_0003_0800, Some(DetectedConsole::Ctr)),
            (0x0001_0001_4841_4141, Some(DetectedConsole::Wad)),
        ] {
            let cdn = tempfile::tempdir().unwrap();
            std::fs::write(cdn.path().join("tmd"), tmd(title_id)).unwrap();
            assert_eq!(detect_dir(cdn.path()), console, "{title_id:016x}");
        }

        let loadiine = tempfile::tempdir().unwrap();
        for name in ["meta/meta.xml", "code/app.xml", "code/cos.xml"] {
            let file = loadiine.path().join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, b"").unwrap();
        }
        assert_eq!(detect_dir(loadiine.path()), Some(DetectedConsole::Wup));
    }

    #[tokio::test]
    async fn info_on_a_psx_to_pbp_folder_reads_its_eboot() {
        use crate::sony::psx::pbp::test_fixtures::{ps1_data_track, write_disc};
        use crate::sony::psx::pbp::{PbpOptions, to_pbp};

        let dir = tempfile::tempdir().unwrap();
        let cue = write_disc(dir.path(), "My Game", &ps1_data_track("SLUS_999.99", 40));
        let out = dir.path().join("out");
        let options = PbpOptions::default();
        to_pbp(
            &crate::util::NoProgress,
            &cue,
            &out,
            &options,
            CancelToken::new(),
        )
        .await
        .unwrap();

        // A batch walks into the folder and reads the game folder, so the
        // folder itself is no layout, but a read of it alone takes its game.
        assert_eq!(detect_dir(&out), None);
        assert_eq!(detect_console(&out).unwrap(), DetectedConsole::Pbp);
        let InfoResult::Pbp(info) = read_info(&out, &InfoOptions::default()).unwrap() else {
            panic!("expected PBP info");
        };
        assert_eq!(info.title.as_deref(), Some("My Game"));
        assert_eq!(info.disc_id.as_deref(), Some("SLUS99999"));
    }

    #[test]
    fn info_on_psp_and_vita_extract_folders_reads_their_param_sfo() {
        use crate::util::sfo::test_fixtures::{Val, build_sfo};

        let psp = tempfile::tempdir().unwrap();
        let sfo = build_sfo(&[
            ("DISC_ID", Val::Str("ULUS99999")),
            ("TITLE", Val::Str("PSP Game")),
        ]);
        std::fs::write(psp.path().join("PARAM.SFO"), sfo).unwrap();
        std::fs::write(psp.path().join("DATA.PSP"), b"~PSP").unwrap();
        assert_eq!(detect_dir(psp.path()), Some(DetectedConsole::Pbp));
        let InfoResult::Pbp(info) = read_info(psp.path(), &InfoOptions::default()).unwrap() else {
            panic!("expected PBP info");
        };
        assert!(info.extracted);
        assert_eq!(info.title.as_deref(), Some("PSP Game"));
        assert_eq!(info.disc_id.as_deref(), Some("ULUS99999"));

        let vita = tempfile::tempdir().unwrap();
        let sfo = build_sfo(&[
            ("TITLE", Val::Str("Vita Game")),
            ("TITLE_ID", Val::Str("PCSE99999")),
        ]);
        std::fs::create_dir(vita.path().join("sce_sys")).unwrap();
        std::fs::write(vita.path().join("sce_sys/param.sfo"), sfo).unwrap();
        assert_eq!(detect_dir(vita.path()), Some(DetectedConsole::Vpk));
        let InfoResult::Vpk(info) = read_info(vita.path(), &InfoOptions::default()).unwrap() else {
            panic!("expected VPK info");
        };
        assert!(info.extracted);
        assert_eq!(info.title.as_deref(), Some("Vita Game"));
        assert_eq!(info.title_id.as_deref(), Some("PCSE99999"));
    }

    #[test]
    fn switch_raw_dumps_read_as_nx_raw() {
        use crate::nintendo::nx::models::npdm::tests::npdm;
        use crate::nintendo::nx::test_fixtures::titles;

        let dump = tempfile::tempdir().unwrap();
        let put = |rel: &str, data: &[u8]| {
            let file = dump.path().join(rel);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, data).unwrap();
        };
        put("base/exefs/main.npdm", &npdm(0x300, 0x0400_AAAA_0001_0000));
        put("base/control.nacp", &titles::nacp("Game", "1.0.0"));
        assert_eq!(detect_dir(dump.path()), Some(DetectedConsole::NxRaw));

        let InfoResult::NxRaw(info) = read_info(dump.path(), &InfoOptions::default()).unwrap()
        else {
            panic!("expected nx_raw");
        };
        assert_eq!(info.platform, "Switch 2");
        assert_eq!(info.packages[0].name.as_deref(), Some("Game"));
    }

    #[test]
    fn read_input_info_names_the_archive_member_it_read() {
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let rom = crate::nintendo::agb::tests::fixture();
        let zip_path = dir.path().join("games.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        for name in ["roms/b.gba", "roms/a.gba", "readme.txt"] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(&rom).unwrap();
        }
        zip.finish().unwrap();

        let opts = InfoOptions::default();
        let (info, member) =
            read_input_info_with_member(&zip_path, &opts, &CancelToken::new()).unwrap();
        assert!(matches!(info, InfoResult::Retro(_)));
        let member = member.unwrap();
        assert_eq!(member.name, "roms/a.gba");
        assert_eq!(member.candidates, 2);

        let plain = dir.path().join("game.gba");
        std::fs::write(&plain, &rom).unwrap();
        let (_, member) = read_input_info_with_member(&plain, &opts, &CancelToken::new()).unwrap();
        assert!(member.is_none());
    }

    /// Zips the files of `folder` under `prefix` in the archive.
    #[cfg(feature = "embedded-keys")]
    fn zip_folder(folder: &Path, zip_path: &Path, prefix: &str) {
        use std::io::Write;

        let mut zip = zip::ZipWriter::new(std::fs::File::create(zip_path).unwrap());
        let mut names: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        for name in names {
            zip.start_file(
                format!("{prefix}{name}"),
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zip.write_all(&std::fs::read(folder.join(&name)).unwrap())
                .unwrap();
        }
        zip.finish().unwrap();
    }

    // The fixtures encrypt their tickets under the embedded common keys.
    #[cfg(feature = "embedded-keys")]
    #[test]
    fn an_archived_cdn_title_reads_like_its_folder() {
        use crate::nintendo::ctr::test_fixtures::write_encrypted_cdn_title;
        use crate::nintendo::rvl::test_fixtures::{WiiTicketMode, write_wii_cdn_title};
        use crate::nintendo::wup::test_fixtures::{WupTicketMode, write_wup_cdn_title};

        let dir = tempfile::tempdir().unwrap();
        let wup = dir.path().join("wup");
        write_wup_cdn_title(&wup, 0x0005_0000_1010_2000, WupTicketMode::Ticket, false);
        let wii = dir.path().join("wii");
        write_wii_cdn_title(&wii, 0x0001_0001_5241_4241, WiiTicketMode::Ticket);
        let ctr = dir.path().join("ctr");
        write_encrypted_cdn_title(&ctr, 0x0004_0000_0012_3400, 0x0412, true);

        let opts = InfoOptions::default();
        for (folder, prefix, kind) in [
            (&wup, "", "wup"),
            (&wii, "Title/", "wad"),
            (&ctr, "", "ctr"),
        ] {
            let zip_path = folder.with_extension("zip");
            zip_folder(folder, &zip_path, prefix);
            let from_folder = serde_json::to_value(read_info(folder, &opts).unwrap()).unwrap();
            let (from_zip, member) =
                read_input_info_with_member(&zip_path, &opts, &CancelToken::new()).unwrap();
            assert!(member.is_none());
            assert_eq!(from_folder["kind"], kind);
            assert_eq!(
                serde_json::to_value(&from_zip).unwrap(),
                from_folder,
                "{kind}"
            );
        }
    }

    #[test]
    fn an_archive_without_a_cdn_title_keeps_the_no_matching_member_error() {
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("notes.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        zip.start_file("readme.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"notes").unwrap();
        zip.finish().unwrap();

        let err =
            read_input_info(&zip_path, &InfoOptions::default(), &CancelToken::new()).unwrap_err();
        assert!(err.chain().any(|e| e.is::<NoMatchingMember>()), "{err:#}");
    }

    #[test]
    fn lyx_is_an_info_extension_read_as_a_retro_rom() {
        assert!(SUPPORTED_INFO_EXTENSIONS.contains(&"lyx"));
        assert_eq!(
            detect_console(Path::new("/tmp/game.LYX")).unwrap(),
            DetectedConsole::Retro
        );
    }

    #[test]
    fn wad_is_an_info_extension_read_as_a_wii_title() {
        assert!(SUPPORTED_INFO_EXTENSIONS.contains(&"wad"));
        assert_eq!(
            detect_console(Path::new("/tmp/channel.WAD")).unwrap(),
            DetectedConsole::Wad
        );
    }

    #[test]
    fn split_wbfs_parts_read_as_wii_but_stay_out_of_the_info_extensions() {
        for idx in 1..=9 {
            let ext = format!("wbf{idx}");
            assert!(!SUPPORTED_INFO_EXTENSIONS.contains(&ext.as_str()));
            let part = PathBuf::from(format!("/tmp/game.{ext}"));
            assert_eq!(detect_console(&part).unwrap(), DetectedConsole::Rvl);
        }
        assert_eq!(
            detect_console(Path::new("/tmp/GAME.WBF2")).unwrap(),
            DetectedConsole::Rvl
        );
        assert!(detect_console(Path::new("/tmp/game.wbf0")).is_err());
    }

    #[test]
    fn detect_dir_recognizes_extracted_xbox_folders() {
        for name in ["default.xbe", "default.xex", "DEFAULT.XEX"] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join(name), b"x").unwrap();
            assert_eq!(
                detect_dir(dir.path()),
                Some(DetectedConsole::XboxFolder),
                "{name}"
            );
        }
        // Only a root executable counts, not a folder of that name.
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("default.xbe")).unwrap();
        assert_eq!(detect_dir(dir.path()), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn detect_routes_ps4_folders_and_tells_their_zar_from_an_xbox_one() {
        let work = tempfile::tempdir().unwrap();
        let game = work.path().join("game");
        crate::sony::ps4::tests::write_title_folder(&game, "gd");
        assert_eq!(detect_dir(&game), Some(DetectedConsole::Ps4Pkg));

        let ps4 = work.path().join("ps4.zar");
        let cancel = crate::util::CancelToken::new();
        crate::sony::ps4::to_zar(&game, &ps4, &crate::util::NoProgress, cancel.clone())
            .await
            .unwrap();
        for path in [&game, &ps4] {
            let info = read_info(path, &InfoOptions::default()).unwrap();
            assert!(matches!(info, InfoResult::Ps4Pkg(_)), "{info:?}");
        }

        std::fs::write(game.join("default.xex"), b"x").unwrap();
        std::fs::remove_file(game.join("sce_sys/param.sfo")).unwrap();
        let xbox = work.path().join("xbox.zar");
        crate::microsoft::xenon::pack_zar(&game, &xbox, &crate::util::NoProgress, cancel)
            .await
            .unwrap();
        assert_eq!(detect_console(&xbox).unwrap(), DetectedConsole::Xenon);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn detect_routes_ps3_folders_and_tells_their_zar_from_an_xbox_one() {
        let work = tempfile::tempdir().unwrap();
        let game = work.path().join("game");
        crate::sony::ps3::folder::tests::write_disc_folder(&game);
        assert_eq!(detect_dir(&game), Some(DetectedConsole::Ps3));

        let ps3 = work.path().join("ps3.zar");
        let cancel = crate::util::CancelToken::new();
        crate::sony::ps3::to_zar(&game, &ps3, &crate::util::NoProgress, cancel.clone())
            .await
            .unwrap();
        for path in [&game, &ps3] {
            let info = read_info(path, &InfoOptions::default()).unwrap();
            assert!(matches!(info, InfoResult::Ps3(_)), "{info:?}");
        }

        std::fs::write(game.join("default.xex"), b"x").unwrap();
        std::fs::remove_file(game.join("PS3_DISC.SFB")).unwrap();
        let xbox = work.path().join("xbox.zar");
        crate::microsoft::xenon::pack_zar(&game, &xbox, &crate::util::NoProgress, cancel)
            .await
            .unwrap();
        assert_eq!(detect_console(&xbox).unwrap(), DetectedConsole::Xenon);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn detect_routes_ps5_folders_and_tells_their_zar_from_an_xbox_one() {
        let work = tempfile::tempdir().unwrap();
        let game = work.path().join("game");
        crate::sony::ps5::folder::tests::write_game_folder(&game);
        assert_eq!(detect_dir(&game), Some(DetectedConsole::Ps5Pkg));

        let ps5 = work.path().join("ps5.zar");
        let cancel = crate::util::CancelToken::new();
        crate::sony::ps5::to_zar(&game, &ps5, &crate::util::NoProgress, cancel.clone())
            .await
            .unwrap();
        for path in [&game, &ps5] {
            let info = read_info(path, &InfoOptions::default()).unwrap();
            assert!(matches!(info, InfoResult::Ps5Pkg(_)), "{info:?}");
        }

        std::fs::write(game.join("default.xex"), b"x").unwrap();
        std::fs::remove_file(game.join("sce_sys/param.json")).unwrap();
        let xbox = work.path().join("xbox.zar");
        crate::microsoft::xenon::pack_zar(&game, &xbox, &crate::util::NoProgress, cancel)
            .await
            .unwrap();
        assert_eq!(detect_console(&xbox).unwrap(), DetectedConsole::Xenon);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_ps4_title_that_also_holds_a_param_json_stays_ps4() {
        let work = tempfile::tempdir().unwrap();
        let game = work.path().join("game");
        crate::sony::ps5::folder::tests::write_game_folder(&game);
        crate::sony::ps4::tests::write_title_folder(&game, "gd");
        assert!(!crate::sony::ps5::is_game_folder(&game));

        let zar = work.path().join("game.zar");
        let cancel = crate::util::CancelToken::new();
        crate::sony::ps4::to_zar(&game, &zar, &crate::util::NoProgress, cancel)
            .await
            .unwrap();
        for path in [&game, &zar] {
            assert_eq!(detect_console(path).unwrap(), DetectedConsole::Ps4Pkg);
        }
    }

    #[test]
    fn detect_routes_god_trees_and_only_extensionless_headers() {
        let title = tempfile::tempdir().unwrap();
        let content = title.path().join("00007000");
        std::fs::create_dir(&content).unwrap();
        assert_eq!(detect_dir(title.path()), Some(DetectedConsole::God));
        assert_eq!(detect_dir(&content), Some(DetectedConsole::God));

        let mut live = vec![0u8; 0x348];
        live[..4].copy_from_slice(b"LIVE");
        live[0x344..].copy_from_slice(&0x7000u32.to_be_bytes());
        let header = content.join("11223344");
        std::fs::write(&header, &live).unwrap();
        assert_eq!(detect_console(&header).unwrap(), DetectedConsole::God);
        let named = content.join("header.bin");
        std::fs::write(&named, &live).unwrap();
        assert!(detect_console(&named).is_err());
        let other = content.join("Data0000");
        std::fs::write(&other, b"\0\0\0\0").unwrap();
        assert!(detect_console(&other).is_err());

        // The folder `xenon convert` writes the title folder into is no
        // layout of its own, but a read of it alone finds the title.
        let out = tempfile::tempdir().unwrap();
        let title_content = out.path().join("4541089A").join("00007000");
        std::fs::create_dir_all(&title_content).unwrap();
        std::fs::write(title_content.join("stray"), b"\0\0\0\0").unwrap();
        assert!(detect_console(out.path()).is_err());
        std::fs::write(title_content.join("11223344"), &live).unwrap();
        assert_eq!(detect_dir(out.path()), None);
        assert_eq!(detect_console(out.path()).unwrap(), DetectedConsole::God);
    }

    #[test]
    fn detect_claims_a_dump_folder_by_the_manifest_at_its_root() {
        for name in ["AppxManifest.xml", "MicrosoftGame.Config"] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join(name), b"x").unwrap();
            assert_eq!(detect_dir(dir.path()), Some(DetectedConsole::X1z), "{name}");
            // A back-compat dump keeps the executable of the old console.
            std::fs::write(dir.path().join("default.xex"), b"x").unwrap();
            assert_eq!(detect_dir(dir.path()), Some(DetectedConsole::X1z), "{name}");
        }
    }

    #[test]
    fn detect_claims_a_dump_in_a_subfolder_only_for_a_read_of_that_folder() {
        let library = tempfile::tempdir().unwrap();
        for game in ["A.Game_1.0.0.0_x64__abc", "B.Game_1.0.0.0_x64__abc"] {
            let mount = library.path().join(game).join("Mount");
            std::fs::create_dir_all(&mount).unwrap();
            std::fs::write(mount.join("AppxManifest.xml"), b"x").unwrap();
            let dump = library.path().join(game);
            assert_eq!(detect_dir(&dump), None);
            assert_eq!(detect_console(&dump).unwrap(), DetectedConsole::X1z);
            assert_eq!(detect_dir(&mount), Some(DetectedConsole::X1z));
        }
        assert_eq!(detect_dir(library.path()), None);
        assert!(detect_console(library.path()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn an_unlistable_folder_names_itself_in_the_error() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let listed = std::fs::read_dir(&locked).is_ok();
        let err = detect_console(&locked).map(|_| ()).unwrap_err();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Root lists any folder, so there is nothing to check.
        if !listed {
            assert!(
                format!("{err:#}").contains(&locked.display().to_string()),
                "{err:#}"
            );
        }
    }

    #[test]
    fn detect_unknown_extension_errors() {
        let err = detect_console(Path::new("/tmp/unknown.bin"));
        assert!(err.is_err());
    }

    #[test]
    fn read_info_propagates_io_error_for_missing_file() {
        let opts = InfoOptions::default();
        let err = read_info(Path::new("/nonexistent.cia"), &opts).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("ctr info") || msg.contains("No such file"));
    }

    #[test]
    fn info_result_round_trips_via_json() {
        let r = InfoResult::Chd(ChdInfo {
            version: 5,
            physical_bytes: 12345,
            ..Default::default()
        });
        let s = serde_json::to_string(&r).unwrap();
        let back: InfoResult = serde_json::from_str(&s).unwrap();
        match back {
            InfoResult::Chd(c) => assert_eq!(c.physical_bytes, 12345),
            _ => panic!("expected Chd variant"),
        }
    }

    #[test]
    fn info_result_xbox_round_trips_via_json() {
        use crate::microsoft::xdvdfs::PartitionKind;

        let r = InfoResult::Xbox(XisoInfo {
            kind: PartitionKind::Trimmed,
            base: 0,
            root_sector: 40,
            root_size: 2048,
            file_count: 3,
            dir_count: 1,
            total_file_bytes: 12345,
            image_size: 999_999,
            xbe: Some(crate::microsoft::xbox::XbeInfo {
                title_name: "Test Game".to_string(),
                icon: Some(Image::new(vec![0x89, b'P', b'N', b'G'], 128, 128)),
                ..Default::default()
            }),
            xex: None,
            root_entries: Vec::new(),
        });
        let s = serde_json::to_string(&r).unwrap();
        // The variant tag and the struct's own (renamed) kind field must
        // not collide on the wire.
        assert!(s.contains("\"kind\":\"xbox\""));
        assert!(s.contains("\"partition_kind\":\"trimmed\""));

        let back: InfoResult = serde_json::from_str(&s).unwrap();
        match back {
            InfoResult::Xbox(x) => {
                assert_eq!(x.kind, PartitionKind::Trimmed);
                assert_eq!(x.file_count, 3);
                let xbe = x.xbe.expect("xbe");
                assert_eq!(xbe.title_name, "Test Game");
                assert_eq!(xbe.icon.expect("icon").width, 128);
                assert!(x.xex.is_none());
            }
            _ => panic!("expected Xbox variant"),
        }
    }

    #[test]
    fn info_result_xenon_round_trips_via_json() {
        let r = InfoResult::Xenon(ZarInfo {
            file_count: 2,
            dir_count: 1,
            logical_size: 100,
            compressed_size: 50,
            block_count: 4,
            has_default_xex: true,
            xbe: None,
            xex: None,
            root_entries: Vec::new(),
        });
        let s = serde_json::to_string(&r).unwrap();
        assert!(s.contains("\"kind\":\"xenon\""));

        let back: InfoResult = serde_json::from_str(&s).unwrap();
        match back {
            InfoResult::Xenon(z) => {
                assert_eq!(z.logical_size, 100);
                assert!(z.has_default_xex);
                assert!(z.xex.is_none());
            }
            _ => panic!("expected Xenon variant"),
        }
    }

    #[test]
    fn info_result_x1z_round_trips_via_json() {
        let r = InfoResult::X1z(X1zInfo {
            content: X1zContent::Dlc,
            platform: "Xbox One".to_string(),
            display_name: Some("Track Pack".to_string()),
            identity_name: None,
            publisher: None,
            version: "1.0.0.0".to_string(),
            package_full_name: None,
            title_id: None,
            scid: None,
            executable: None,
            file_count: Some(2),
            total_file_bytes: Some(100),
            icon: None,
            container: None,
        });
        let s = serde_json::to_string(&r).unwrap();
        assert!(s.contains("\"kind\":\"x1z\""));

        let back: InfoResult = serde_json::from_str(&s).unwrap();
        match back {
            InfoResult::X1z(x) => {
                assert_eq!(x.content, X1zContent::Dlc);
                assert_eq!(x.file_count, Some(2));
            }
            _ => panic!("expected X1z variant"),
        }
    }

    #[test]
    fn info_result_nx_round_trips_via_json() {
        use crate::nintendo::nx::info::NxFullInfo;

        const ID: u64 = 0x01AB_CDEF_0123_4801;

        let r = InfoResult::Nx(NxInfo {
            full: Some(NxFullInfo {
                application_title_id: ID,
                application_title_id_hex: format!("{:016X}", ID),
                ..Default::default()
            }),
            ..Default::default()
        });
        let s = serde_json::to_string(&r).unwrap();
        assert!(s.contains("\"application_title_id_hex\":\"01ABCDEF01234801\""));

        let back: InfoResult = serde_json::from_str(&s).unwrap();
        match back {
            InfoResult::Nx(nx) => {
                let full = nx.full.expect("full info");
                assert_eq!(full.application_title_id, ID);
                assert_eq!(full.application_title_id_hex, "01ABCDEF01234801");
            }
            _ => panic!("expected Nx variant"),
        }
    }

    #[test]
    fn info_result_dol_round_trips_via_json() {
        use crate::nintendo::dol::info::DolFstEntry;

        let r = InfoResult::Dol(DolInfo {
            game_id: "GALE01".to_string(),
            fst_root: vec![DolFstEntry {
                name: "opening.bnr".to_string(),
                size: 1496,
                is_dir: false,
            }],
            fst_file_count: 1,
            fst_dir_count: 0,
            ..Default::default()
        });
        let s = serde_json::to_string(&r).unwrap();
        assert!(s.contains("\"fst_root\""));

        let back: InfoResult = serde_json::from_str(&s).unwrap();
        match back {
            InfoResult::Dol(d) => {
                assert_eq!(d.fst_root.len(), 1);
                assert_eq!(d.fst_root[0].name, "opening.bnr");
                assert_eq!(d.fst_file_count, 1);
            }
            _ => panic!("expected Dol variant"),
        }
    }

    #[test]
    fn info_result_ctr_round_trips_via_json() {
        use crate::nintendo::ctr::info::{CtrContentEntry, CtrPartitionEntry};

        let r = InfoResult::Ctr(CtrInfo {
            ncsd_partitions: vec![CtrPartitionEntry {
                index: 0,
                name: "Game".to_string(),
                offset: 0x4000,
                size: 0x100000,
            }],
            cia_contents: vec![CtrContentEntry {
                index: 0,
                content_id: "00000000".to_string(),
                size: 12345,
                encrypted: true,
            }],
            ..Default::default()
        });
        let s = serde_json::to_string(&r).unwrap();

        let back: InfoResult = serde_json::from_str(&s).unwrap();
        match back {
            InfoResult::Ctr(c) => {
                assert_eq!(c.ncsd_partitions.len(), 1);
                assert_eq!(c.ncsd_partitions[0].name, "Game");
                assert_eq!(c.cia_contents.len(), 1);
                assert_eq!(c.cia_contents[0].content_id, "00000000");
            }
            _ => panic!("expected Ctr variant"),
        }
    }

    #[test]
    fn info_result_wup_round_trips_via_json() {
        use crate::nintendo::wup::info::WupDiscPartition;

        let r = InfoResult::Wup(WupInfo {
            disc_partitions: vec![WupDiscPartition {
                name: "GM12345678".to_string(),
                kind: "Game".to_string(),
                start_sector: 40,
            }],
            ..Default::default()
        });
        let s = serde_json::to_string(&r).unwrap();

        let back: InfoResult = serde_json::from_str(&s).unwrap();
        match back {
            InfoResult::Wup(w) => {
                assert_eq!(w.disc_partitions.len(), 1);
                assert_eq!(w.disc_partitions[0].name, "GM12345678");
                assert_eq!(w.disc_partitions[0].kind, "Game");
            }
            _ => panic!("expected Wup variant"),
        }
    }

    #[test]
    fn info_result_ps3_round_trips_via_json() {
        use crate::sony::ps3::info::Ps3RootEntry;

        let r = InfoResult::Ps3(Ps3Info {
            icon: Some(Image::new(vec![0x89, b'P', b'N', b'G'], 128, 128)),
            root_files: vec![Ps3RootEntry {
                name: "PS3_GAME".to_string(),
                size: 2048,
                is_dir: true,
            }],
            encrypted: Some(true),
            ..Default::default()
        });
        let s = serde_json::to_string(&r).unwrap();

        let back: InfoResult = serde_json::from_str(&s).unwrap();
        match back {
            InfoResult::Ps3(p) => {
                let icon = p.icon.expect("icon");
                assert_eq!(icon.width, 128);
                assert_eq!(p.root_files.len(), 1);
                assert_eq!(p.root_files[0].name, "PS3_GAME");
                assert_eq!(p.encrypted, Some(true));
            }
            _ => panic!("expected Ps3 variant"),
        }
    }

    mod firmware {
        use super::super::*;
        use crate::nintendo::nx::models::cnmt::CNMT_TYPE_APPLICATION;
        use crate::nintendo::nx::models::nca::{CONTENT_TYPE_DATA, CONTENT_TYPE_PROGRAM};
        use crate::nintendo::nx::test_fixtures::{
            TEST_HEADER_KEY, TEST_KAK_APPLICATION_00, build_meta_nca, build_nca, build_test_nsp,
            noise, pfs0_section, romfs_image, romfs_section, synthetic_keyset,
        };
        use crate::runner::models::RunData;
        use crate::util::NoProgress;
        use std::io::Write;

        const GAME_TITLE: u64 = 0x0100_5151_0000_0000;

        type Files = Vec<(String, Vec<u8>)>;

        fn hex_name(byte: u8, suffix: &str) -> String {
            format!("{}{suffix}", format!("{byte:02x}").repeat(16))
        }

        /// The SystemUpdate meta, the SystemVersion meta and its data NCA
        /// whose RomFS `file` says 23.0.1.
        fn firmware_files() -> Files {
            let mut sysver = vec![0u8; 0x100];
            sysver[..3].copy_from_slice(&[23, 0, 1]);
            sysver[0x68..0x6E].copy_from_slice(b"23.0.1");
            let data = build_nca(
                CONTENT_TYPE_DATA,
                0x0100_0000_0000_0809,
                [0; 16],
                &[romfs_section(&romfs_image(&[("file", sysver)]).0)],
            );
            vec![
                (
                    hex_name(0x22, ".cnmt.nca"),
                    build_meta_nca(0x0100_0000_0000_0816, 0, 0x03, &[[0x44; 16]]),
                ),
                (
                    hex_name(0x44, ".cnmt.nca"),
                    build_meta_nca(0x0100_0000_0000_0809, 0, 0x02, &[[0x99; 16]]),
                ),
                (hex_name(0x99, ".nca"), data),
            ]
        }

        fn game_files() -> Files {
            let program = build_nca(
                CONTENT_TYPE_PROGRAM,
                GAME_TITLE,
                [0; 16],
                &[pfs0_section(&[("main".into(), noise(0x1000, 3))])],
            );
            vec![
                (
                    hex_name(0x66, ".cnmt.nca"),
                    build_meta_nca(GAME_TITLE, 0, CNMT_TYPE_APPLICATION, &[[0x77; 16]]),
                ),
                (hex_name(0x77, ".nca"), program),
            ]
        }

        fn write_folder(root: &Path, files: &[(String, Vec<u8>)]) {
            std::fs::create_dir_all(root).unwrap();
            for (name, data) in files {
                std::fs::write(root.join(name), data).unwrap();
            }
        }

        fn write_zip(path: &Path, entries: &[(String, Vec<u8>)]) {
            let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (name, data) in entries {
                zip.start_file(name.as_str(), opts).unwrap();
                zip.write_all(data).unwrap();
            }
            zip.finish().unwrap();
        }

        fn keys_opts(dir: &Path) -> InfoOptions {
            let path = dir.join("prod.keys");
            std::fs::write(
                &path,
                format!(
                    "header_key = {}\nkey_area_key_application_00 = {}\n",
                    hex::encode(TEST_HEADER_KEY),
                    hex::encode(TEST_KAK_APPLICATION_00)
                ),
            )
            .unwrap();
            InfoOptions {
                keys_path: Some(path),
                ..Default::default()
            }
        }

        /// A Switch keyset holding none of the keys an NCA needs, so no
        /// default `prod.keys` on the machine is picked up either.
        fn no_keys_opts(dir: &Path) -> InfoOptions {
            let path = dir.join("empty.keys");
            std::fs::write(&path, format!("master_key_source = {}\n", "00".repeat(16))).unwrap();
            InfoOptions {
                keys_path: Some(path),
                ..Default::default()
            }
        }

        /// An explicit keys path that does not exist.
        fn missing_keys_opts(dir: &Path) -> InfoOptions {
            InfoOptions {
                keys_path: Some(dir.join("missing.keys")),
                ..Default::default()
            }
        }

        fn assert_names_missing(err: &anyhow::Error, dir: &Path) {
            assert!(
                matches!(
                    err.downcast_ref::<crate::keys::KeysError>(),
                    Some(crate::keys::KeysError::Missing(path)) if *path == dir.join("missing.keys")
                ),
                "{err:?}"
            );
        }

        fn assert_firmware(result: InfoResult, decrypted: bool) {
            match result {
                InfoResult::NxFirmware(info) => {
                    assert_eq!(info.version, "23.0.1");
                    assert_eq!(info.nca_count, 3);
                    assert_eq!(info.title_count, 2);
                    assert_eq!(info.decrypted, decrypted);
                }
                other => panic!("expected NxFirmware, got {other:?}"),
            }
        }

        fn assert_game(result: InfoResult) {
            match result {
                InfoResult::Nx(nx) => assert_eq!(nx.nca_names.len(), 2),
                other => panic!("expected Nx, got {other:?}"),
            }
        }

        #[test]
        fn firmware_folder_reads_as_firmware() {
            let dir = tempfile::tempdir().unwrap();
            let folder = dir.path().join("Firmware 23.0.1");
            write_folder(&folder, &firmware_files());

            let result = read_info(&folder, &keys_opts(dir.path())).unwrap();
            assert_firmware(result, false);
        }

        #[test]
        fn firmware_folder_one_level_down_reads_as_firmware() {
            let dir = tempfile::tempdir().unwrap();
            let dump = dir.path().join("dump");
            write_folder(&dump.join("Firmware 23.0.1"), &firmware_files());

            let result = read_info(&dump, &keys_opts(dir.path())).unwrap();
            assert_firmware(result, false);
        }

        #[test]
        fn sibling_firmware_folders_read_only_the_first() {
            let dir = tempfile::tempdir().unwrap();
            let dump = dir.path().join("dump");
            // The same NCA names in both: reading across them would clash.
            write_folder(&dump.join("Firmware 23.0.1"), &firmware_files());
            write_folder(&dump.join("Firmware 23.0.1 copy"), &firmware_files());

            let result = read_info(&dump, &keys_opts(dir.path())).unwrap();
            assert_firmware(result, false);
        }

        #[test]
        fn encrypted_firmware_folder_without_keys_names_the_keys_file() {
            let dir = tempfile::tempdir().unwrap();
            let folder = dir.path().join("fw");
            write_folder(&folder, &firmware_files());

            let opts = missing_keys_opts(dir.path());
            let err = read_info(&folder, &opts).unwrap_err();
            assert_names_missing(&err, dir.path());
            let keys = opts.keys_path.as_deref();
            assert!(matches!(
                firmware_info(&folder, keys, &folder, &CancelToken::new()),
                Err(NxError::KeyfileMissing(_))
            ));
        }

        #[test]
        fn wii_u_folder_still_reads_as_wii_u() {
            let dir = tempfile::tempdir().unwrap();
            let title = dir.path().join("title");
            for sub in ["code", "content", "meta"] {
                std::fs::create_dir_all(title.join(sub)).unwrap();
            }
            std::fs::write(title.join("meta").join("meta.xml"), b"<menu/>").unwrap();
            std::fs::write(
                title.join("code").join("app.xml"),
                b"<app><title_id>0005000E10102000</title_id><title_version>32</title_version></app>",
            )
            .unwrap();
            std::fs::write(title.join("code").join("cos.xml"), b"<cos/>").unwrap();
            // An NCA below the top level does not make a folder firmware.
            std::fs::write(title.join("content").join("x.nca"), noise(0x100, 1)).unwrap();

            match read_info(&title, &InfoOptions::default()).unwrap() {
                InfoResult::Wup(wup) => assert_eq!(wup.title_id, 0x0005_000E_1010_2000),
                other => panic!("expected Wup, got {other:?}"),
            }
        }

        #[test]
        fn firmware_zip_reads_as_firmware() {
            let dir = tempfile::tempdir().unwrap();
            let archive = dir.path().join("Firmware 23.0.1.zip");
            let prefixed: Files = firmware_files()
                .into_iter()
                .map(|(name, data)| (format!("Firmware 23.0.1/{name}"), data))
                .collect();
            write_zip(&archive, &prefixed);

            let result =
                read_input_info(&archive, &keys_opts(dir.path()), &CancelToken::new()).unwrap();
            assert_firmware(result, false);
        }

        #[test]
        fn console_keys_file_falls_back_to_the_prod_keys_beside_the_input() {
            let dir = tempfile::tempdir().unwrap();
            let archive = dir.path().join("fw.zip");
            write_zip(&archive, &firmware_files());
            keys_opts(dir.path());
            let console = dir.path().join("aes_keys.txt");
            std::fs::write(&console, ":AES\nslot0x2CKeyX = 00\n").unwrap();

            let info =
                firmware_info(&archive, Some(&console), &archive, &CancelToken::new()).unwrap();
            assert_eq!(info.nca_count, 3);
        }

        #[test]
        fn zip_with_nsp_and_stray_nca_reads_the_nsp() {
            let dir = tempfile::tempdir().unwrap();
            let archive = dir.path().join("game.zip");
            let stray = game_files().swap_remove(1);
            write_zip(
                &archive,
                &[
                    ("game.nsp".to_string(), build_test_nsp(&game_files())),
                    stray,
                ],
            );

            for opts in [keys_opts(dir.path()), no_keys_opts(dir.path())] {
                let result = read_input_info(&archive, &opts, &CancelToken::new()).unwrap();
                assert_game(result);
            }
        }

        #[tokio::test]
        async fn decrypted_firmware_dnsp_reads_without_keys() {
            let dir = tempfile::tempdir().unwrap();
            let folder = dir.path().join("fw");
            write_folder(&folder, &firmware_files());
            let dnsp = dir.path().join("fw.dnsp");
            crate::nintendo::nx::decrypt_firmware_async(
                folder,
                dnsp.clone(),
                synthetic_keyset(),
                true,
                &NoProgress,
                CancelToken::new(),
            )
            .await
            .unwrap();

            let result = read_info(&dnsp, &no_keys_opts(dir.path())).unwrap();
            assert_firmware(result, true);
        }

        #[test]
        fn game_nsp_and_dnsp_still_read_as_games() {
            let dir = tempfile::tempdir().unwrap();
            let nsp = dir.path().join("game.nsp");
            std::fs::write(&nsp, build_test_nsp(&game_files())).unwrap();
            let dnsp = dir.path().join("game.dnsp");
            crate::nintendo::nx::decrypt_container(
                &nsp,
                &dnsp,
                &synthetic_keyset(),
                &NoProgress,
                None,
            )
            .unwrap();

            assert_game(read_info(&nsp, &keys_opts(dir.path())).unwrap());
            assert_game(read_info(&dnsp, &keys_opts(dir.path())).unwrap());
            assert_game(read_info(&dnsp, &no_keys_opts(dir.path())).unwrap());
        }

        #[test]
        fn game_dnsp_failing_the_firmware_read_keeps_its_game_info() {
            let dir = tempfile::tempdir().unwrap();
            // Encrypted NCAs read without keys, and a short NCA entry.
            let encrypted = dir.path().join("encrypted.dnsp");
            std::fs::write(&encrypted, build_test_nsp(&game_files())).unwrap();
            let mut files = game_files();
            files[1].1.truncate(0x400);
            let short = dir.path().join("short.dnsp");
            std::fs::write(&short, build_test_nsp(&files)).unwrap();

            for (path, opts) in [
                (&encrypted, no_keys_opts(dir.path())),
                (&short, keys_opts(dir.path())),
            ] {
                let keys = opts.keys_path.as_deref();
                assert!(
                    !matches!(
                        firmware_info(path, keys, path, &CancelToken::new()),
                        Ok(_) | Err(NxError::NotFirmware(_))
                    ),
                    "{}",
                    path.display()
                );
                let before =
                    InfoResult::Nx(crate::nintendo::nx::info::read_info(path, keys, &[]).unwrap());
                assert_eq!(
                    serde_json::to_value(read_info(path, &opts).unwrap()).unwrap(),
                    serde_json::to_value(before).unwrap(),
                    "{}",
                    path.display()
                );
            }
        }

        #[test]
        fn encrypted_firmware_zip_without_keys_names_the_keys_file() {
            let dir = tempfile::tempdir().unwrap();
            let archive = dir.path().join("fw.zip");
            write_zip(&archive, &firmware_files());

            let err = read_input_info(
                &archive,
                &missing_keys_opts(dir.path()),
                &CancelToken::new(),
            )
            .unwrap_err();
            assert_names_missing(&err, dir.path());
        }

        #[test]
        fn cancelled_firmware_folder_read_stops() {
            let dir = tempfile::tempdir().unwrap();
            let folder = dir.path().join("fw");
            write_folder(&folder, &firmware_files());
            let cancel = CancelToken::new();
            cancel.cancel();

            let err = read_info_cancellable(&folder, &keys_opts(dir.path()), &cancel).unwrap_err();
            assert!(
                matches!(err.downcast_ref::<NxError>(), Some(NxError::Cancelled(_))),
                "{err:?}"
            );
        }

        #[tokio::test]
        async fn runner_info_op_reads_a_firmware_zip() {
            let dir = tempfile::tempdir().unwrap();
            let archive = dir.path().join("fw.zip");
            write_zip(&archive, &firmware_files());
            let keys = keys_opts(dir.path()).keys_path.unwrap();
            let req = serde_json::json!({
                "operation": "info",
                "input": archive,
                "options": { "keys": keys }
            });

            let res = crate::runner::run_json(&req.to_string(), CancelToken::new()).await;
            assert!(res.ok, "{res:?}");
            match res.data {
                Some(RunData::Info(out)) => assert_firmware(out.info, false),
                other => panic!("expected info data, got {other:?}"),
            }
        }
    }
}
