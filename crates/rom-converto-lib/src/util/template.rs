//! Output-path templating from decoded ROM metadata.
//!
//! Resolves a user template string such as `{console}/{title}.{ext}` against
//! the metadata rom-converto already extracts, producing a sanitized relative
//! path. No external DAT is consulted; every token comes from the in-tool
//! [`InfoResult`], except the DAT-sourced tokens below, which the organize
//! op's DAT-matching pass fills in on [`TemplateTokens`] when a Playmatch
//! hash-verified match exists.
//!
//! Supported tokens: `{title}`, `{titleId}`, `{region}`, `{console}`,
//! `{serial}`, `{ext}`, `{basename}`, `{version}`, `{displayVersion}`,
//! `{latestVersion}`, `{contentCounts}`,
//! `{contentType}`, `{baseTitleId}`, `{disc}`, `{contentId}`,
//! `{language}`, `{type}`, `{dat}`, `{game}`, `{input_dir}` (the unit's
//! directory relative to the scan root; unlike every other token, its `/`
//! separators are kept, so a nested source layout is mirrored rather than
//! flattened), and one token per
//! [`frontends::FRONTENDS`](crate::util::frontends::FRONTENDS) entry
//! (e.g. `{es}`), which resolves to that frontend's ROM-root folder name
//! for [`TemplateTokens::frontend_console`], or an empty string when the
//! frontend has no folder for that console (the segment is left out).
//! `{title}`, `{titleId}` and `{serial}` fall back to the input basename,
//! `{baseTitleId}` to what `{titleId}` resolves to, and `{displayVersion}`
//! and `{latestVersion}` to `{version}`; every other missing token
//! (`{contentCounts}` outside Switch inputs included) resolves to the empty
//! string, and a template whose every component resolves empty is an error.
//! `{token:lower}` resolves to the token's value in lowercase. Unknown tokens
//! are left as literal text, and so is a token with any other modifier.

use crate::info::{
    ContentKind, DetectedConsole, InfoResult, NupInfo, NxRawInfo, Ps3Info, PspInfo, PsxInfo,
    X1zContent, console_label, retro::RetroDetails,
};
use crate::microsoft::xbox::XbeInfo;
use crate::microsoft::xex::XexInfo;
use crate::nintendo::nx::info::CnmtTitleKind;
use crate::sony::DiscContent;
use crate::util::frontends;
use anyhow::{Result, bail};
use std::path::{Path, PathBuf};

pub(crate) const MAX_COMPONENT_BYTES: usize = 200;

const WINDOWS_RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM0", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
    "COM8", "COM9", "LPT0", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Metadata values substitutable into an output path template.
#[derive(Clone)]
pub struct TemplateTokens {
    pub title: Option<String>,
    pub title_id: Option<String>,
    /// DAT primary region code when a `GameRef` matched; else the in-tool
    /// header region.
    pub region: Option<String>,
    pub console: Option<String>,
    /// The label frontend folder tokens resolve against, never `{console}`:
    /// the console label refined to a Color system by the cartridge header
    /// or the input extension, or the DAT platform label when the organize
    /// match overwrites the console fallback.
    pub frontend_console: Option<String>,
    pub serial: Option<String>,
    pub ext: String,
    pub basename: String,
    /// `{version}`: the title, disc, or header version as the console
    /// stores it.
    pub version: Option<String>,
    /// `{displayVersion}`: the human-facing version, where the console
    /// stores one apart from [`Self::version`].
    pub display_version: Option<String>,
    /// `{contentType}`: Game, Update, DLC, and the like.
    pub content_type: Option<String>,
    /// `{baseTitleId}`: the base game's title ID for an update or DLC, else
    /// the title's own ID, in the `{titleId}` format. `None` when unknown.
    pub base_title_id: Option<String>,
    /// `{disc}`: the 1-based disc number.
    pub disc: Option<String>,
    /// `{contentId}`: the PlayStation package content ID.
    pub content_id: Option<String>,
    /// `{language}`: the DAT match's first tagged language, else its
    /// primary region's main language.
    pub language: Option<String>,
    /// `{type}`: the DAT match's release-type label (e.g. "Retail",
    /// "BIOS", "Beta").
    pub game_type: Option<String>,
    /// `{dat}`: the matched DAT file's name.
    pub dat: Option<String>,
    /// `{game}`: the matched game's DAT name.
    pub game: Option<String>,
    /// `{input_dir}`: the unit's directory relative to the scan root.
    pub input_dir: Option<String>,
    /// `{latestVersion}`: the newest update version among the titles, else
    /// the title's own version.
    pub latest_version: Option<String>,
    /// `{contentCounts}`: Switch title counts such as `1G+1U+8D`.
    pub content_counts: Option<String>,
}

impl TemplateTokens {
    /// Builds tokens from `info`, falling back to `input`'s basename and
    /// `output_ext` when metadata is missing or `info` is `None`. The
    /// DAT-sourced fields (`region` aside) start empty; the organize DAT
    /// match pass fills them in once a `GameRef` exists.
    pub fn new(info: Option<&InfoResult>, input: &Path, output_ext: &str) -> Self {
        let basename = input
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("output")
            .to_string();
        let ext = output_ext.trim_start_matches('.').to_string();

        let mut tokens = Self {
            title: None,
            title_id: None,
            region: None,
            console: None,
            frontend_console: None,
            serial: None,
            ext,
            basename,
            version: None,
            display_version: None,
            content_type: None,
            base_title_id: None,
            disc: None,
            content_id: None,
            language: None,
            game_type: None,
            dat: None,
            game: None,
            input_dir: None,
            latest_version: None,
            content_counts: None,
        };

        let input_ext = input
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        let Some(info) = info else {
            return tokens;
        };

        match info {
            InfoResult::Ctr(c) => {
                tokens.title = ctr_title(c);
                tokens.title_id = non_empty(c.title_id.clone());
                tokens.region = c
                    .smdh
                    .as_ref()
                    .and_then(|s| s.region_names.first().cloned())
                    .and_then(non_empty);
                tokens.console = console_label(DetectedConsole::Ctr).map(str::to_string);
                tokens.serial = non_empty(c.product_code.clone());
                tokens.version = c.title_version.map(|v| v.to_string());
                tokens.display_version = c.title_version.map(ctr_display_version);
                tokens.content_type = kind_name(c.content_kind);
                tokens.base_title_id = u64::from_str_radix(&c.title_id, 16)
                    .ok()
                    .map(|id| format!("{:016X}", base_title_id(id)));
            }
            InfoResult::Dol(d) => {
                tokens.title = d
                    .banner
                    .as_ref()
                    .and_then(|b| english_title(&b.titles, |t| (&t.language, &t.short_game_name)))
                    .or_else(|| non_empty(d.game_name.clone()));
                tokens.title_id = non_empty(d.game_id.clone());
                tokens.region = non_empty(d.region.clone());
                tokens.console = console_label(DetectedConsole::Dol).map(str::to_string);
                tokens.serial = non_empty(d.game_id.clone());
                tokens.version = Some(d.disc_version.to_string());
                tokens.disc = Some((u16::from(d.disc_number) + 1).to_string());
            }
            InfoResult::Rvl(r) => {
                tokens.title = r
                    .imet_names
                    .as_ref()
                    .and_then(|m| m.primary())
                    .map(str::to_string)
                    .and_then(non_empty)
                    .or_else(|| non_empty(r.game_name.clone()));
                tokens.title_id = r
                    .tmd
                    .as_ref()
                    .map(|t| format!("{:016X}", t.title_id))
                    .or_else(|| non_empty(r.game_id.clone()));
                tokens.region = non_empty(r.region.clone());
                tokens.console = console_label(DetectedConsole::Rvl).map(str::to_string);
                tokens.serial = non_empty(r.game_id.clone());
                tokens.version = Some(r.disc_version.to_string());
                tokens.disc = Some((u16::from(r.disc_number) + 1).to_string());
            }
            InfoResult::Wad(w) => {
                tokens.title = w
                    .imet_names
                    .as_ref()
                    .and_then(|m| m.primary())
                    .map(str::to_string)
                    .and_then(non_empty);
                tokens.title_id = non_empty(w.title_id.clone());
                tokens.region = non_empty(w.region.clone());
                tokens.console = console_label(DetectedConsole::Wad).map(str::to_string);
                tokens.version = Some(w.title_version.to_string());
            }
            InfoResult::Wup(w) => {
                tokens.title = w
                    .meta
                    .as_ref()
                    .and_then(|m| m.long_names.primary())
                    .map(str::to_string)
                    .and_then(non_empty);
                tokens.title_id = non_empty(w.title_id_hex.clone());
                tokens.region = w
                    .meta
                    .as_ref()
                    .map(|m| m.region_names.join(", "))
                    .and_then(non_empty);
                tokens.console = console_label(DetectedConsole::Wup).map(str::to_string);
                tokens.serial = w.meta.as_ref().and_then(|m| m.product_code.clone());
                tokens.version = Some(w.title_version.to_string());
                tokens.content_type = kind_name(w.content_kind);
                tokens.base_title_id = tokens
                    .title_id
                    .as_ref()
                    .map(|_| format!("{:016X}", base_title_id(w.title_id)));
            }
            InfoResult::Nx(n) => {
                if let Some(f) = &n.full {
                    tokens.title = f.control.as_ref().and_then(|c| nx_title(&c.titles));
                    tokens.title_id = Some(format!("{:016X}", f.application_title_id));
                    tokens.version = Some(f.title_version.to_string());
                    tokens.display_version = f
                        .control
                        .as_ref()
                        .and_then(|c| non_empty(c.display_version.clone()));
                    tokens.content_type = (f.title_kind != CnmtTitleKind::Unknown)
                        .then(|| f.title_kind.display_name().to_string());
                    tokens.base_title_id = Some(format!(
                        "{:016X}",
                        f.base_application_id.unwrap_or(f.application_title_id)
                    ));
                    (tokens.latest_version, tokens.content_counts) =
                        nx_latest_version_and_counts(f.title_entries());
                }
                tokens.console = console_label(DetectedConsole::Nx).map(str::to_string);
            }
            InfoResult::NxFirmware(f) => {
                tokens.console = console_label(DetectedConsole::Nx).map(str::to_string);
                tokens.version = non_empty(f.version.clone());
            }
            InfoResult::Nup(NupInfo { packages, .. })
            | InfoResult::NxRaw(NxRawInfo { packages, .. }) => {
                tokens.console = console_label(DetectedConsole::Nup).map(str::to_string);
                if let Some(p) = packages.first() {
                    tokens.title = p.name.clone().and_then(non_empty);
                    tokens.title_id = p.program_id.clone().and_then(non_empty);
                    tokens.version = Some(p.version.to_string());
                    tokens.display_version = p.display_version.clone().and_then(non_empty);
                    tokens.content_type = kind_name(match p.kind.as_str() {
                        "base" => Some(ContentKind::Game),
                        "update" => Some(ContentKind::Update),
                        "addon" => Some(ContentKind::Dlc),
                        _ => None,
                    });
                }
            }
            InfoResult::Nxar(_) => {
                tokens.console = console_label(DetectedConsole::Nxar).map(str::to_string);
            }
            InfoResult::Chd(c) => {
                fill_disc_content(&mut tokens, c.content.as_ref());
                tokens.console = console_label(DetectedConsole::Chd).map(str::to_string);
            }
            InfoResult::Cso(c) => {
                fill_disc_content(&mut tokens, c.content.as_ref());
                tokens.console = console_label(DetectedConsole::Cso).map(str::to_string);
            }
            InfoResult::Xbox(x) => {
                tokens.console = console_label(DetectedConsole::Xbox).map(str::to_string);
                fill_xbe_or_xex(&mut tokens, x.xbe.as_ref(), x.xex.as_ref());
            }
            InfoResult::XboxFolder(f) => {
                tokens.console = Some(f.platform.clone());
                fill_xbe_or_xex(&mut tokens, f.xbe.as_ref(), f.xex.as_ref());
            }
            InfoResult::God(g) => {
                tokens.console = console_label(DetectedConsole::God).map(str::to_string);
                fill_title_meta(
                    &mut tokens,
                    g.title_name.clone().and_then(non_empty),
                    &format!("{:08X}", g.title_id),
                    &[],
                );
            }
            InfoResult::Xenon(z) => {
                tokens.console = console_label(DetectedConsole::Xenon).map(str::to_string);
                if let Some(xex) = &z.xex {
                    fill_xex(&mut tokens, xex);
                }
            }
            InfoResult::X1z(x) => {
                tokens.console = console_label(DetectedConsole::X1z).map(str::to_string);
                fill_title_meta(
                    &mut tokens,
                    x.display_name.clone().and_then(non_empty),
                    x.title_id.as_deref().unwrap_or_default(),
                    &[],
                );
                tokens.version = non_empty(x.version.clone());
                tokens.content_type = kind_name(match x.content {
                    X1zContent::Base => Some(ContentKind::Game),
                    X1zContent::Update => Some(ContentKind::Update),
                    X1zContent::Dlc => Some(ContentKind::Dlc),
                    X1zContent::Bundle => None,
                });
            }
            InfoResult::Ps3(p) => {
                fill_ps3(&mut tokens, p);
                tokens.console = console_label(DetectedConsole::Ps3).map(str::to_string);
            }
            InfoResult::Psx(p) => {
                fill_psx(&mut tokens, p);
                tokens.console = match p.console.as_str() {
                    "PS1" | "PS2" => Some(p.console.clone()),
                    _ => None,
                };
            }
            InfoResult::Psp(p) => {
                fill_psp(&mut tokens, p);
                tokens.console = console_label(DetectedConsole::Psp).map(str::to_string);
            }
            InfoResult::LaserDisc(_) => {
                tokens.console = console_label(DetectedConsole::LaserDisc).map(str::to_string);
            }
            // A generic disc names no console and carries no title metadata.
            InfoResult::Disc(_) => {}
            InfoResult::Ntr(n) => {
                tokens.title = n
                    .banner
                    .as_ref()
                    .and_then(|b| b.titles.primary())
                    .map(str::to_string)
                    .and_then(non_empty)
                    .or_else(|| non_empty(n.game_title.clone()));
                tokens.title_id = non_empty(n.game_code.clone());
                tokens.console = console_label(DetectedConsole::Ntr).map(str::to_string);
                tokens.serial = non_empty(n.game_code.clone());
                tokens.version = Some(n.rom_version.to_string());
            }
            InfoResult::Pbp(p) => {
                tokens.title = p.title.clone().and_then(non_empty);
                tokens.title_id = p.disc_id.clone().and_then(non_empty);
                tokens.console = console_label(DetectedConsole::Pbp).map(str::to_string);
                tokens.serial = p.disc_id.clone().and_then(non_empty);
                tokens.version = p.disc_version.clone().and_then(non_empty);
                tokens.content_type = kind_name(p.content_kind);
            }
            InfoResult::Vpk(v) => {
                tokens.title = v.title.clone().and_then(non_empty);
                tokens.title_id = v.title_id.clone().and_then(non_empty);
                tokens.console = console_label(DetectedConsole::Vpk).map(str::to_string);
                tokens.serial = v.title_id.clone().and_then(non_empty);
                tokens.version = v.app_ver.clone().and_then(non_empty);
                tokens.content_type = kind_name(v.content_kind);
                tokens.content_id = v.content_id.clone().and_then(non_empty);
            }
            InfoResult::Pkg(p) => {
                tokens.title = p.title.clone().and_then(non_empty);
                tokens.title_id = p.title_id.clone().and_then(non_empty);
                tokens.console = console_label(DetectedConsole::Pkg).map(str::to_string);
                tokens.serial = p.title_id.clone().and_then(non_empty);
                tokens.content_type = kind_name(p.content_kind);
                tokens.content_id = non_empty(p.content_id.clone());
            }
            InfoResult::Ps4Pkg(p) => {
                tokens.title = p.title.clone().and_then(non_empty);
                tokens.title_id = p.title_id.clone().and_then(non_empty);
                tokens.console = console_label(DetectedConsole::Ps4Pkg).map(str::to_string);
                tokens.serial = p.title_id.clone().and_then(non_empty);
                tokens.version = p
                    .app_ver
                    .clone()
                    .and_then(non_empty)
                    .or_else(|| p.version.clone().and_then(non_empty));
                tokens.content_type = kind_name(p.content_kind);
                tokens.content_id = non_empty(p.content_id.clone());
            }
            InfoResult::Ps5Pkg(p) => {
                tokens.title = p.title.clone().and_then(non_empty);
                tokens.title_id = p.title_id.clone().and_then(non_empty);
                tokens.console = console_label(DetectedConsole::Ps5Pkg).map(str::to_string);
                tokens.serial = p.title_id.clone().and_then(non_empty);
                tokens.version = p.content_version.clone().and_then(non_empty);
                tokens.content_type = kind_name(p.content_kind);
                tokens.content_id = non_empty(p.content_id.clone());
            }
            // A playlist carries no title data of its own.
            InfoResult::Playlist(_) => {}
            // Cartridge-era and Sega disc systems carry their console label on
            // the RetroDetails variant, and none of them is a conversion
            // target, so only the header version is derived besides it.
            InfoResult::Retro(r) => {
                tokens.console = Some(retro_label(&r.details).to_string());
                tokens.version = retro_version(&r.details);
                fill_retro_meta(&mut tokens, &r.details);
            }
        }

        tokens.frontend_console = frontend_console_label(tokens.console.as_deref(), &input_ext);
        if let InfoResult::Retro(r) = info {
            let color = match &r.details {
                RetroDetails::GameBoy(dmg) => {
                    matches!(dmg.cgb_flag, 0x80 | 0xC0).then_some("Game Boy Color")
                }
                RetroDetails::WonderSwan(ws) => ws.color.then_some("WonderSwan Color"),
                RetroDetails::NeoGeoPocket(ngp) => {
                    (ngp.machine == 0x10).then_some("Neo Geo Pocket Color")
                }
                _ => None,
            };
            if let Some(label) = color {
                tokens.frontend_console = Some(label.to_string());
            }
        }

        tokens.title = tokens.title.and_then(|t| non_empty(t.trim().to_string()));
        tokens
    }
}

/// The frontend folder lookup label for a console: `.gbc`, `.wsc` and
/// `.ngc` inputs name the Color systems their mono labels would hide.
pub(crate) fn frontend_console_label(console: Option<&str>, input_ext: &str) -> Option<String> {
    console.map(|label| {
        match (label, input_ext) {
            ("Game Boy", "gbc") => "Game Boy Color",
            ("WonderSwan", "wsc") => "WonderSwan Color",
            ("Neo Geo Pocket", "ngc") => "Neo Geo Pocket Color",
            _ => label,
        }
        .to_string()
    })
}

/// The folder label for a cartridge-era or Sega disc system, keyed by the
/// [`RetroDetails`] variant the header parse produced.
pub(crate) fn retro_label(details: &RetroDetails) -> &'static str {
    match details {
        RetroDetails::Nes(_) | RetroDetails::NesHeaderless => "NES",
        RetroDetails::Snes(_) => "SNES",
        RetroDetails::N64(_) => "N64",
        RetroDetails::GameBoy(_) => "Game Boy",
        RetroDetails::Gba(_) => "Game Boy Advance",
        RetroDetails::MegaDrive(_) => "Mega Drive",
        RetroDetails::MasterSystem(_) => "Master System",
        RetroDetails::GameGear(_) => "Game Gear",
        RetroDetails::VirtualBoy(_) => "Virtual Boy",
        RetroDetails::WonderSwan(_) => "WonderSwan",
        RetroDetails::NeoGeoPocket(_) => "Neo Geo Pocket",
        RetroDetails::Lynx(_) | RetroDetails::LynxHeaderless => "Lynx",
        RetroDetails::Atari7800(_) | RetroDetails::Atari7800Headerless => "Atari 7800",
        RetroDetails::Sega32x(_) => "32X",
        RetroDetails::Fds(_) => "Famicom Disk System",
        RetroDetails::SegaSaturn(_) => "Saturn",
        RetroDetails::SegaCd(_) => "Sega CD",
        RetroDetails::Dreamcast(_) => "Dreamcast",
    }
}

/// The console label for a cartridge file extension, using the same strings
/// as [`retro_label`], for callers that only have a file name (a header
/// parse may be unavailable). `None` for extensions that are not cartridge
/// formats.
pub(crate) fn retro_label_for_ext(ext: &str) -> Option<&'static str> {
    match ext.to_ascii_lowercase().as_str() {
        "nes" => Some("NES"),
        "sfc" | "smc" => Some("SNES"),
        "z64" | "n64" | "v64" => Some("N64"),
        "gb" | "gbc" => Some("Game Boy"),
        "gba" => Some("Game Boy Advance"),
        "md" | "gen" | "smd" => Some("Mega Drive"),
        "32x" => Some("32X"),
        "sms" => Some("Master System"),
        "gg" => Some("Game Gear"),
        "vb" => Some("Virtual Boy"),
        "ws" | "wsc" => Some("WonderSwan"),
        "ngp" | "ngc" => Some("Neo Geo Pocket"),
        "lnx" => Some("Lynx"),
        "a78" => Some("Atari 7800"),
        "fds" => Some("Famicom Disk System"),
        _ => None,
    }
}

fn non_empty(s: String) -> Option<String> {
    if s.trim().is_empty() { None } else { Some(s) }
}

fn kind_name(kind: Option<ContentKind>) -> Option<String> {
    kind.map(|k| k.display_name().to_string())
}

/// The base game's title ID for a 3DS or Wii U update or DLC title ID:
/// the game high word with the same low 32 bits. Any other ID is its own
/// base.
pub(crate) fn base_title_id(title_id: u64) -> u64 {
    let low = title_id & 0xFFFF_FFFF;
    match title_id >> 32 {
        0x0004_000E | 0x0004_008C => 0x0004_0000 << 32 | low,
        0x0005_000E | 0x0005_000C => 0x0005_0000 << 32 | low,
        _ => title_id,
    }
}

/// A 3DS TMD title version as `major.minor.micro`.
pub(crate) fn ctr_display_version(version: u16) -> String {
    format!(
        "{}.{}.{}",
        version >> 10,
        (version >> 4) & 0x3F,
        version & 0xF
    )
}

/// `{title}`, `{titleId}`, `{serial}` and `{region}` for a title whose ID
/// code doubles as its serial.
fn fill_title_meta(
    tokens: &mut TemplateTokens,
    title: Option<String>,
    id: &str,
    regions: &[String],
) {
    tokens.title = title;
    tokens.title_id = non_empty(id.to_string());
    tokens.serial = tokens.title_id.clone();
    tokens.region = non_empty(regions.join(", "));
}

/// The metadata tokens from a root `default.xbe`, else a `default.xex`.
fn fill_xbe_or_xex(tokens: &mut TemplateTokens, xbe: Option<&XbeInfo>, xex: Option<&XexInfo>) {
    if let Some(xbe) = xbe {
        fill_title_meta(
            tokens,
            non_empty(xbe.title_name.clone()),
            &xbe.title_id_code,
            &xbe.region_names,
        );
        tokens.version = Some(xbe.version.to_string());
        // The XBE certificate counts discs from 0.
        tokens.disc = Some((u64::from(xbe.disc_number) + 1).to_string());
    } else if let Some(xex) = xex {
        fill_xex(tokens, xex);
    }
}

/// The metadata tokens from an Xbox 360 XEX. Its disc number counts from 1;
/// 0 means the header carries none.
fn fill_xex(tokens: &mut TemplateTokens, xex: &XexInfo) {
    fill_title_meta(
        tokens,
        xex.title_name.clone().and_then(non_empty),
        &xex.title_id_hex,
        &xex.region_names,
    );
    tokens.version = non_empty(xex.version.clone());
    tokens.disc = (xex.disc_number > 0).then(|| xex.disc_number.to_string());
}

fn fill_ps3(tokens: &mut TemplateTokens, p: &Ps3Info) {
    tokens.title = p.title.clone().and_then(non_empty);
    tokens.title_id = p.title_id.clone().and_then(non_empty);
    tokens.region = p.region.clone().and_then(non_empty);
    tokens.serial = p.title_id.clone().and_then(non_empty);
    tokens.version = p
        .app_ver
        .clone()
        .and_then(non_empty)
        .or_else(|| p.version.clone().and_then(non_empty));
    tokens.content_type = kind_name(p.content_kind);
}

fn fill_psx(tokens: &mut TemplateTokens, p: &PsxInfo) {
    tokens.title_id = p.title_id.clone().and_then(non_empty);
    tokens.serial = p.title_id.clone().and_then(non_empty);
    tokens.version = p.version.clone().and_then(non_empty);
}

fn fill_psp(tokens: &mut TemplateTokens, p: &PspInfo) {
    tokens.title = p.title.clone().and_then(non_empty);
    tokens.title_id = p.title_id.clone().and_then(non_empty);
    tokens.serial = p.title_id.clone().and_then(non_empty);
    tokens.version = p.version.clone().and_then(non_empty);
    tokens.content_type = kind_name(p.content_kind);
}

/// The PlayStation metadata tokens of the disc inside a CHD or CSO.
fn fill_disc_content(tokens: &mut TemplateTokens, content: Option<&DiscContent>) {
    match content {
        Some(DiscContent::Psx(p)) => fill_psx(tokens, p),
        Some(DiscContent::Psp(p)) => fill_psp(tokens, p),
        Some(DiscContent::Ps3(p)) => fill_ps3(tokens, p),
        Some(DiscContent::Retro(_) | DiscContent::Volume(_)) | None => {}
    }
}

/// `{title}`, `{titleId}`, `{serial}` and `{region}` from a cartridge or Sega
/// disc header, for the systems whose header stores them.
fn fill_retro_meta(tokens: &mut TemplateTokens, details: &RetroDetails) {
    let regions = |r: &[String]| non_empty(r.join(", "));
    let id = |s: &str| non_empty(s.to_string());
    let (title, code, region) = match details {
        RetroDetails::Snes(i) => (id(&i.title), None, i.region.clone()),
        RetroDetails::N64(i) => (id(&i.internal_name), id(&i.game_id), i.region.clone()),
        RetroDetails::GameBoy(i) => (id(&i.title), None, i.destination_name.clone()),
        RetroDetails::Gba(i) => (id(&i.title), id(&i.game_code), i.region.clone()),
        RetroDetails::MegaDrive(i) | RetroDetails::Sega32x(i) => (
            id(&i.overseas_title).or_else(|| id(&i.domestic_title)),
            id(&i.serial),
            regions(&i.region),
        ),
        // An unset header reads as product code 0.
        RetroDetails::MasterSystem(i) | RetroDetails::GameGear(i) => (
            None,
            (i.product_code != 0).then(|| i.product_code.to_string()),
            i.region.clone(),
        ),
        RetroDetails::VirtualBoy(i) => (id(&i.title), id(&i.game_code), None),
        RetroDetails::NeoGeoPocket(i) => (id(&i.title), None, None),
        RetroDetails::Lynx(i) => (id(&i.cart_name), None, None),
        RetroDetails::Atari7800(i) => (id(&i.title), None, None),
        RetroDetails::SegaSaturn(i) => (id(&i.title), id(&i.product_number), regions(&i.regions)),
        RetroDetails::SegaCd(i) => (
            id(&i.overseas_title).or_else(|| id(&i.domestic_title)),
            id(&i.serial),
            regions(&i.region),
        ),
        RetroDetails::Dreamcast(i) => (id(&i.title), id(&i.product_number), regions(&i.regions)),
        RetroDetails::Nes(_)
        | RetroDetails::WonderSwan(_)
        | RetroDetails::Fds(_)
        | RetroDetails::NesHeaderless
        | RetroDetails::LynxHeaderless
        | RetroDetails::Atari7800Headerless => (None, None, None),
    };
    tokens.title = title;
    tokens.title_id = code.clone();
    tokens.serial = code;
    tokens.region = region.and_then(non_empty);
}

/// The header version of a cartridge or Sega disc, for the systems whose
/// header stores one.
fn retro_version(details: &RetroDetails) -> Option<String> {
    match details {
        RetroDetails::Snes(i) => Some(i.version.to_string()),
        RetroDetails::N64(i) => Some(i.version.to_string()),
        RetroDetails::GameBoy(i) => Some(i.version.to_string()),
        RetroDetails::Gba(i) => Some(i.version.to_string()),
        RetroDetails::MasterSystem(i) | RetroDetails::GameGear(i) => Some(i.version.to_string()),
        RetroDetails::VirtualBoy(i) => Some(i.version.to_string()),
        RetroDetails::WonderSwan(i) => Some(i.version.to_string()),
        RetroDetails::Atari7800(i) => Some(i.version.to_string()),
        RetroDetails::Lynx(i) => Some(i.version.to_string()),
        RetroDetails::Dreamcast(i) => non_empty(i.version.clone()),
        RetroDetails::SegaSaturn(i) => non_empty(i.version.clone()),
        _ => None,
    }
}

fn english_title<T, F>(titles: &[T], pick: F) -> Option<String>
where
    F: Fn(&T) -> (&String, &String),
{
    titles
        .iter()
        .find(|t| pick(t).0 == "English")
        .map(|t| pick(t).1.clone())
        .or_else(|| titles.first().map(|t| pick(t).1.clone()))
        .and_then(non_empty)
}

fn ctr_title(c: &crate::info::CtrInfo) -> Option<String> {
    let smdh = c.smdh.as_ref()?;
    smdh.titles
        .iter()
        .find(|t| t.language == "English")
        .map(|t| t.short_description.clone())
        .or_else(|| smdh.titles.first().map(|t| t.short_description.clone()))
        .and_then(non_empty)
}

fn nx_title(titles: &[crate::nintendo::nx::info::NxNacpTitle]) -> Option<String> {
    titles
        .iter()
        .find(|t| {
            matches!(
                t.language.as_str(),
                "AmericanEnglish" | "BritishEnglish" | "English"
            )
        })
        .map(|t| t.name.clone())
        .or_else(|| titles.first().map(|t| t.name.clone()))
        .and_then(non_empty)
}

/// Substitutes `tokens` into `template` and sanitizes the result into a
/// filesystem-safe relative path.
///
/// # Errors
/// Returns an error if `template` is absolute or any component resolves to
/// `..`.
pub fn apply_template(template: &str, tokens: &TemplateTokens) -> Result<PathBuf> {
    if template.starts_with('/') || template.starts_with('\\') || has_drive_prefix(template) {
        bail!("output template must resolve to a relative path without parent traversal");
    }

    let substituted = substitute(template, tokens);

    let mut out = PathBuf::new();
    let parts: Vec<&str> = substituted.split(['/', '\\']).collect();
    // A literal trailing separator ends the template, not its last name. Only
    // {input_dir} adds separators and never a trailing one, so counting the
    // template's trailing separators back from the end finds its final name.
    let trailing = template
        .split(['/', '\\'])
        .rev()
        .take_while(|raw| raw.is_empty())
        .count();
    let last = parts.len().checked_sub(1 + trailing);
    for (i, raw) in parts.iter().enumerate() {
        let trimmed = raw.trim();
        if trimmed == ".." {
            bail!("output template must resolve to a relative path without parent traversal");
        }
        let component = if trimmed.is_empty() || trimmed == "." {
            String::new()
        } else {
            sanitize_component(raw)
        };
        if component.is_empty() {
            // A dropped last name would collapse the output onto its parent
            // folder; empty middle parts fold away.
            if Some(i) == last {
                bail!("output template resolved its final component to an empty name");
            }
            continue;
        }
        out.push(component);
    }

    if out.as_os_str().is_empty() {
        bail!("output template resolved to an empty path");
    }

    Ok(out)
}

/// Sanitizes an untrusted string into a safe filename stem: path
/// separators and other illegal filename characters become `_`, control
/// characters are dropped, and Windows reserved names get a suffix. Use
/// for embedded metadata (title IDs, game IDs) that becomes part of an
/// output filename, so a hostile ROM cannot steer the write path.
pub fn sanitize_file_stem(stem: &str) -> String {
    sanitize_component(stem)
}

fn has_drive_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn substitute(template: &str, tokens: &TemplateTokens) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) => {
                let name = &after[..close];
                let (token, lower) = match name.strip_suffix(":lower") {
                    Some(token) => (token, true),
                    None => (name, false),
                };
                match resolve_token(token, tokens) {
                    Some(value) if lower => out.push_str(&value.to_lowercase()),
                    Some(value) => out.push_str(&value),
                    None => {
                        out.push('{');
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[close + 1..];
            }
            None => {
                out.push_str(&rest[open..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

fn resolve_token(name: &str, tokens: &TemplateTokens) -> Option<String> {
    // `input_dir` names a real (trusted) relative directory, possibly with
    // several components; apply_template's per-component split/sanitize
    // pass below still guards it, so it skips the separator neutralization
    // every other (metadata-sourced) token gets.
    if name == "input_dir" {
        return Some(tokens.input_dir.clone().unwrap_or_default());
    }
    let value = match name {
        "title" => tokens
            .title
            .clone()
            .unwrap_or_else(|| tokens.basename.clone()),
        "titleId" => tokens
            .title_id
            .clone()
            .unwrap_or_else(|| tokens.basename.clone()),
        "serial" => tokens
            .serial
            .clone()
            .unwrap_or_else(|| tokens.basename.clone()),
        "region" => tokens.region.clone().unwrap_or_default(),
        "console" => tokens.console.clone().unwrap_or_default(),
        "ext" => tokens.ext.clone(),
        "basename" => tokens.basename.clone(),
        "version" => tokens.version.clone().unwrap_or_default(),
        "displayVersion" => tokens
            .display_version
            .clone()
            .or_else(|| tokens.version.clone())
            .unwrap_or_default(),
        "latestVersion" => tokens
            .latest_version
            .clone()
            .or_else(|| tokens.version.clone())
            .unwrap_or_default(),
        "contentCounts" => tokens.content_counts.clone().unwrap_or_default(),
        "contentType" => tokens.content_type.clone().unwrap_or_default(),
        "baseTitleId" => tokens
            .base_title_id
            .clone()
            .or_else(|| tokens.title_id.clone())
            .unwrap_or_else(|| tokens.basename.clone()),
        "disc" => tokens.disc.clone().unwrap_or_default(),
        "contentId" => tokens.content_id.clone().unwrap_or_default(),
        "language" => tokens.language.clone().unwrap_or_default(),
        "type" => tokens.game_type.clone().unwrap_or_default(),
        "dat" => tokens.dat.clone().unwrap_or_default(),
        "game" => tokens.game.clone().unwrap_or_default(),
        _ if frontends::is_frontend(name) => {
            let console_label = tokens.frontend_console.as_deref().unwrap_or("");
            frontends::frontend_dir(name, console_label)
                .map(str::to_string)
                .unwrap_or_default()
        }
        _ => return None,
    };
    Some(neutralize_separators(&value))
}

/// `{latestVersion}` and `{contentCounts}` for a set of Switch titles given
/// as `(title_id, kind, version)`. Entries dedupe per `(title_id, kind)`
/// keeping the highest version. The version is the highest Patch version,
/// `None` without a Patch. The counts read like `1G+1U+8D` (Application,
/// Patch, AddOnContent) with zero parts left out, `None` when nothing
/// counted; other kinds are ignored.
pub(crate) fn nx_latest_version_and_counts(
    titles: impl IntoIterator<Item = (u64, CnmtTitleKind, u32)>,
) -> (Option<String>, Option<String>) {
    let mut unique: Vec<(u64, CnmtTitleKind, u32)> = Vec::new();
    for (id, kind, version) in titles {
        match unique.iter_mut().find(|(i, k, _)| *i == id && *k == kind) {
            Some(entry) => entry.2 = entry.2.max(version),
            None => unique.push((id, kind, version)),
        }
    }

    let count = |kind| unique.iter().filter(|(_, k, _)| *k == kind).count();
    let counts = [
        (count(CnmtTitleKind::Application), 'G'),
        (count(CnmtTitleKind::Patch), 'U'),
        (count(CnmtTitleKind::AddOnContent), 'D'),
    ]
    .iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, c)| format!("{n}{c}"))
    .collect::<Vec<_>>()
    .join("+");

    let latest = unique
        .iter()
        .filter(|(_, k, _)| *k == CnmtTitleKind::Patch)
        .map(|(_, _, v)| *v)
        .max()
        .map(|v| v.to_string());

    (latest, (!counts.is_empty()).then_some(counts))
}

fn neutralize_separators(s: &str) -> String {
    s.chars()
        .map(|c| if c == '/' || c == '\\' { '_' } else { c })
        .collect()
}

fn sanitize_component(s: &str) -> String {
    let mut cleaned = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_control() {
            continue;
        }
        match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => cleaned.push('_'),
            _ => cleaned.push(c),
        }
    }

    let cleaned = cleaned.trim_end_matches(['.', ' ']).to_string();
    let mut cleaned = truncate_bytes(&cleaned, MAX_COMPONENT_BYTES);

    let stem = cleaned.split('.').next().unwrap_or(&cleaned);
    if WINDOWS_RESERVED.contains(&stem.to_ascii_uppercase().as_str()) {
        cleaned.push('_');
    }

    cleaned
}

/// `s` cut to at most `max` bytes without splitting a character.
pub(crate) fn truncate_bytes(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atari::handy::HandyInfo;
    use crate::bandai::ws::WsInfo;
    use crate::info::{
        ChdInfo, CsoInfo, CtrInfo, DolInfo, InfoResult, NtrInfo, NupInfo, NxFirmwareInfo, NxInfo,
        PbpInfo, PkgInfo, Ps3Info, Ps4PkgInfo, Ps5PkgInfo, PspInfo, PsxInfo, RetroInfo, RvlInfo,
        VpkInfo, WupInfo, XisoInfo, ZarInfo, retro::RetroDetails,
    };
    use crate::microsoft::xbox::XbeInfo;
    use crate::microsoft::xdvdfs::PartitionKind;
    use crate::nintendo::agb::AgbInfo;
    use crate::nintendo::ctr::info::{CtrSmdhInfo, CtrSmdhTitle};
    use crate::nintendo::dmg::DmgInfo;
    use crate::nintendo::nup::info::NupPackageInfo;
    use crate::nintendo::nx::info::{NxControl, NxFullInfo, NxNacpTitle};
    use crate::sega::saturn::SaturnInfo;
    use crate::sega::sms::SmsInfo;
    use crate::snk::ngp::NgpInfo;

    fn tokens(title: Option<&str>) -> TemplateTokens {
        TemplateTokens {
            title: title.map(str::to_string),
            title_id: Some("ABCD".to_string()),
            region: Some("USA".to_string()),
            console: Some("Wii".to_string()),
            frontend_console: Some("Wii".to_string()),
            serial: Some("RMCE01".to_string()),
            ext: "rvz".to_string(),
            basename: "game01".to_string(),
            version: Some("2".to_string()),
            display_version: Some("1.0.2".to_string()),
            content_type: Some("Game".to_string()),
            base_title_id: Some("ABC0".to_string()),
            disc: Some("1".to_string()),
            content_id: Some("UP0001-ABCD00000_00-0000000000000000".to_string()),
            language: Some("EN".to_string()),
            game_type: Some("Retail".to_string()),
            dat: Some("Nintendo - Wii".to_string()),
            game: Some("Mario Kart Wii".to_string()),
            input_dir: Some("wii/mario".to_string()),
            latest_version: None,
            content_counts: None,
        }
    }

    #[test]
    fn substitutes_all_present_tokens() {
        let t = tokens(Some("Mario"));
        let p = apply_template("{console}/{title}.{ext}", &t).unwrap();
        assert_eq!(p, PathBuf::from("Wii/Mario.rvz"));
    }

    #[test]
    fn missing_title_falls_back_to_basename() {
        let t = tokens(None);
        let p = apply_template("{title}.{ext}", &t).unwrap();
        assert_eq!(p, PathBuf::from("game01.rvz"));
    }

    #[test]
    fn missing_region_collapses_component() {
        let mut t = tokens(Some("Mario"));
        t.region = None;
        let p = apply_template("{region}/{title}.{ext}", &t).unwrap();
        assert_eq!(p, PathBuf::from("Mario.rvz"));
    }

    #[test]
    fn ext_uses_output_extension() {
        let t = TemplateTokens::new(None, Path::new("game.iso"), "rvz");
        let p = apply_template("{basename}.{ext}", &t).unwrap();
        assert_eq!(p, PathBuf::from("game.rvz"));
    }

    #[test]
    fn basename_is_input_stem() {
        let t = TemplateTokens::new(None, Path::new("/roms/Super Game.iso"), "rvz");
        assert_eq!(t.basename, "Super Game");
    }

    #[test]
    fn token_internal_separator_does_not_split() {
        let mut t = tokens(Some("a/b"));
        t.title = Some("a/b".to_string());
        let p = apply_template("{title}.{ext}", &t).unwrap();
        assert_eq!(p, PathBuf::from("a_b.rvz"));
    }

    #[test]
    fn illegal_chars_are_replaced() {
        let mut t = tokens(None);
        t.title = Some("a<b>c:d\"e|f?g*h".to_string());
        let p = apply_template("{title}.{ext}", &t).unwrap();
        assert_eq!(p, PathBuf::from("a_b_c_d_e_f_g_h.rvz"));
    }

    #[test]
    fn sanitize_file_stem_neutralizes_traversal() {
        assert_eq!(sanitize_file_stem("../../etc/passwd"), ".._.._etc_passwd");
        assert_eq!(sanitize_file_stem("AB:CD\\EF"), "AB_CD_EF");
        assert_eq!(sanitize_file_stem("GAME01"), "GAME01");
    }

    #[test]
    fn windows_reserved_name_suffixed() {
        let mut t = tokens(None);
        t.title = Some("CON".to_string());
        let p = apply_template("{title}", &t).unwrap();
        assert_eq!(p, PathBuf::from("CON_"));
    }

    #[test]
    fn over_length_component_truncated() {
        let mut t = tokens(None);
        t.title = Some("a".repeat(500));
        let p = apply_template("{title}", &t).unwrap();
        let comp = p.to_str().unwrap();
        assert!(comp.len() <= MAX_COMPONENT_BYTES);
        assert!(std::str::from_utf8(comp.as_bytes()).is_ok());
    }

    #[test]
    fn parent_traversal_rejected() {
        let t = tokens(Some("Mario"));
        assert!(apply_template("../{title}.{ext}", &t).is_err());
    }

    #[test]
    fn absolute_path_rejected() {
        let t = tokens(Some("Mario"));
        assert!(apply_template("/etc/passwd.{ext}", &t).is_err());
    }

    #[test]
    fn drive_prefix_rejected() {
        let t = tokens(Some("Mario"));
        assert!(apply_template("C:\\windows\\{title}", &t).is_err());
    }

    #[test]
    fn unicode_title_preserved() {
        let mut t = tokens(None);
        t.title = Some("スーパーマリオ".to_string());
        let p = apply_template("{title}.{ext}", &t).unwrap();
        assert_eq!(p, PathBuf::from("スーパーマリオ.rvz"));
    }

    #[test]
    fn control_chars_stripped() {
        let mut t = tokens(None);
        t.title = Some("a\u{7}b".to_string());
        let p = apply_template("{title}.{ext}", &t).unwrap();
        assert_eq!(p, PathBuf::from("ab.rvz"));
    }

    #[test]
    fn unknown_token_left_literal() {
        let t = tokens(Some("Mario"));
        let p = apply_template("{bogus}-{title}.{ext}", &t).unwrap();
        assert_eq!(p, PathBuf::from("{bogus}-Mario.rvz"));
    }

    /// Lowercasing happens before the path is split and sanitized, so no
    /// guard sees a value it did not check.
    #[test]
    fn a_lowercased_value_is_still_sanitized() {
        let render = |title: &str| apply_template("{title:lower}", &tokens(Some(title)));
        assert!(render("..").is_err());
        assert_eq!(render("CON").unwrap(), PathBuf::from("con_"));
        assert_eq!(render("A/B:C").unwrap(), PathBuf::from("a_b_c"));
        // This letter grows from two bytes to three in lowercase.
        let long = render(&"İ".repeat(100)).unwrap();
        assert!(long.as_os_str().len() <= MAX_COMPONENT_BYTES);
    }

    #[test]
    fn dat_tokens_resolve() {
        let t = tokens(Some("Mario"));
        let p = apply_template("{type}/{language}/{dat}/{game}.{ext}", &t).unwrap();
        assert_eq!(
            p,
            PathBuf::from("Retail/EN/Nintendo - Wii/Mario Kart Wii.rvz")
        );
    }

    #[test]
    fn missing_dat_tokens_collapse_to_empty() {
        let mut t = tokens(Some("Mario"));
        t.language = None;
        t.game_type = None;
        t.dat = None;
        t.game = None;
        let p = apply_template("{type}{language}{dat}{game}{title}.{ext}", &t).unwrap();
        assert_eq!(p, PathBuf::from("Mario.rvz"));
    }

    #[test]
    fn frontend_token_resolves_known_console() {
        let mut t = tokens(Some("Mario"));
        t.console = Some("NES".to_string());
        t.frontend_console = Some("NES".to_string());
        let p = apply_template("{es}/{title}.{ext}", &t).unwrap();
        assert_eq!(p, PathBuf::from("nes/Mario.rvz"));
    }

    #[test]
    fn frontend_token_resolves_the_refined_label() {
        let mut t = tokens(Some("Mario"));
        t.console = Some("Game Boy".to_string());
        t.frontend_console = Some("Game Boy Color".to_string());
        let p = apply_template("{es}/{title}.{ext}", &t).unwrap();
        assert_eq!(p, PathBuf::from("gbc/Mario.rvz"));
    }

    /// A CHD unit whose DAT match names a platform resolves the frontend
    /// folders of that platform's row, where the generic CHD label has
    /// none.
    #[test]
    fn chd_unit_with_a_dat_platform_resolves_frontend_folders() {
        let mut t = TemplateTokens::new(
            Some(&InfoResult::Chd(ChdInfo::default())),
            Path::new("game.chd"),
            "",
        );
        assert_eq!(t.console.as_deref(), Some("CHD"));
        assert!(t.frontend_console.as_deref() == Some("CHD"));
        // No frontend documents a folder for the generic label, so its
        // segment collapses.
        assert_eq!(
            apply_template("{es}/{title}", &t).unwrap(),
            PathBuf::from("game")
        );

        // The organize DAT pass writes the matched platform label over the
        // generic CHD label in both fields.
        t.console = Some("Sega Saturn".to_string());
        t.frontend_console = Some("Sega Saturn".to_string());
        assert_eq!(
            apply_template("{es}/{title}", &t).unwrap(),
            PathBuf::from("saturn/game")
        );
    }

    /// A minimal Game Boy cartridge header payload.
    fn dmg_info(cgb_flag: u8) -> DmgInfo {
        DmgInfo {
            logo_valid: true,
            title: "ZELDA".to_string(),
            manufacturer_code: None,
            cgb_flag,
            cgb: None,
            sgb_flag: 0,
            cart_type: 0,
            cart_type_name: None,
            rom_bytes: None,
            ram_bytes: None,
            destination: 0,
            destination_name: None,
            licensee: "01".to_string(),
            version: 0,
            header_checksum: 0,
            computed_header_checksum: 0,
            header_checksum_valid: true,
            global_checksum: 0,
            computed_global_checksum: 0,
            global_checksum_valid: true,
        }
    }

    fn ws_info() -> WsInfo {
        WsInfo {
            publisher_id: 0,
            color: false,
            game_id: 0,
            save_type: 0,
            save: None,
            version: 0,
            checksum: 0,
            computed_checksum: 0,
            checksum_valid: false,
        }
    }

    fn ngp_info() -> NgpInfo {
        NgpInfo {
            license: "SNK".to_string(),
            startup_address: 0,
            catalog_id: 0,
            subcatalog_id: 0,
            machine: 0,
            machine_name: None,
            title: "GAME".to_string(),
        }
    }

    /// Frontend folders come from the Color rows for `.gbc`, `.wsc` and
    /// `.ngc` inputs and for a CGB-capable Game Boy header, while
    /// `{console}` keeps its mono label.
    #[test]
    fn frontend_folders_use_the_color_labels() {
        let folders = |ext: &str, details: RetroDetails| {
            let t = TemplateTokens::new(
                Some(&InfoResult::Retro(RetroInfo {
                    file_size: 0,
                    details,
                })),
                Path::new(&format!("game{ext}")),
                "",
            );
            (
                t.console.clone(),
                t.frontend_console.clone(),
                apply_template("{es}", &t).unwrap(),
            )
        };

        let (console, frontend, folder) = folders(".gbc", RetroDetails::GameBoy(dmg_info(0x00)));
        assert_eq!(console.as_deref(), Some("Game Boy"));
        assert_eq!(frontend.as_deref(), Some("Game Boy Color"));
        assert_eq!(folder, PathBuf::from("gbc"));

        // The CGB flags 0x80 (enhanced) and 0xC0 (exclusive) both name the
        // Color system, whatever the extension.
        let (console, frontend, folder) = folders(".gb", RetroDetails::GameBoy(dmg_info(0x80)));
        assert_eq!(console.as_deref(), Some("Game Boy"));
        assert_eq!(frontend.as_deref(), Some("Game Boy Color"));
        assert_eq!(folder, PathBuf::from("gbc"));
        let (console, frontend, folder) = folders(".gb", RetroDetails::GameBoy(dmg_info(0xC0)));
        assert_eq!(console.as_deref(), Some("Game Boy"));
        assert_eq!(frontend.as_deref(), Some("Game Boy Color"));
        assert_eq!(folder, PathBuf::from("gbc"));

        // A DMG-only header on a .gb input stays mono.
        let (console, frontend, folder) = folders(".gb", RetroDetails::GameBoy(dmg_info(0x00)));
        assert_eq!(console.as_deref(), Some("Game Boy"));
        assert_eq!(frontend.as_deref(), Some("Game Boy"));
        assert_eq!(folder, PathBuf::from("gb"));

        let (console, frontend, folder) = folders(".wsc", RetroDetails::WonderSwan(ws_info()));
        assert_eq!(console.as_deref(), Some("WonderSwan"));
        assert_eq!(frontend.as_deref(), Some("WonderSwan Color"));
        assert_eq!(folder, PathBuf::from("wonderswancolor"));

        let (console, frontend, folder) = folders(".ngc", RetroDetails::NeoGeoPocket(ngp_info()));
        assert_eq!(console.as_deref(), Some("Neo Geo Pocket"));
        assert_eq!(frontend.as_deref(), Some("Neo Geo Pocket Color"));
        assert_eq!(folder, PathBuf::from("ngpc"));

        // The parsed color flags name the Color systems whatever the
        // extension, and their mono headers stay mono.
        let color_ws = WsInfo {
            color: true,
            ..ws_info()
        };
        let (console, frontend, folder) = folders(".ws", RetroDetails::WonderSwan(color_ws));
        assert_eq!(console.as_deref(), Some("WonderSwan"));
        assert_eq!(frontend.as_deref(), Some("WonderSwan Color"));
        assert_eq!(folder, PathBuf::from("wonderswancolor"));
        let (_, frontend, folder) = folders(".ws", RetroDetails::WonderSwan(ws_info()));
        assert_eq!(frontend.as_deref(), Some("WonderSwan"));
        assert_eq!(folder, PathBuf::from("wonderswan"));

        let color_ngp = NgpInfo {
            machine: 0x10,
            ..ngp_info()
        };
        let (console, frontend, folder) = folders(".ngp", RetroDetails::NeoGeoPocket(color_ngp));
        assert_eq!(console.as_deref(), Some("Neo Geo Pocket"));
        assert_eq!(frontend.as_deref(), Some("Neo Geo Pocket Color"));
        assert_eq!(folder, PathBuf::from("ngpc"));
        let (_, frontend, folder) = folders(".ngp", RetroDetails::NeoGeoPocket(ngp_info()));
        assert_eq!(frontend.as_deref(), Some("Neo Geo Pocket"));
        assert_eq!(folder, PathBuf::from("ngp"));
    }

    #[test]
    fn frontend_token_empty_for_unknown_console() {
        let mut t = tokens(Some("Mario"));
        t.console = Some("PS5".to_string());
        t.frontend_console = Some("PS5".to_string());
        let p = apply_template("{es}{title}.{ext}", &t).unwrap();
        assert_eq!(p, PathBuf::from("Mario.rvz"));
    }

    #[test]
    fn input_dir_token_resolves() {
        let t = tokens(Some("Mario"));
        let p = apply_template("{input_dir}/{title}.{ext}", &t).unwrap();
        assert_eq!(p, PathBuf::from("wii/mario/Mario.rvz"));
    }

    #[test]
    fn nx_without_keys_falls_back() {
        let info = InfoResult::Nx(NxInfo {
            full: None,
            ..Default::default()
        });
        let t = TemplateTokens::new(Some(&info), Path::new("game.nsp"), "nsz");
        assert!(t.title.is_none());
        assert!(t.title_id.is_none());
        assert_eq!(t.console.as_deref(), Some("Switch"));
        let p = apply_template("{title}.{ext}", &t).unwrap();
        assert_eq!(p, PathBuf::from("game.nsz"));
    }

    #[test]
    fn nx_with_control_prefers_english() {
        let info = InfoResult::Nx(NxInfo {
            full: Some(NxFullInfo {
                application_title_id: 0x0100000000010000,
                control: Some(NxControl {
                    titles: vec![
                        NxNacpTitle {
                            language: "Japanese".to_string(),
                            name: "マリオ".to_string(),
                            publisher: "N".to_string(),
                        },
                        NxNacpTitle {
                            language: "AmericanEnglish".to_string(),
                            name: "Mario".to_string(),
                            publisher: "N".to_string(),
                        },
                    ],
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        });
        let t = TemplateTokens::new(Some(&info), Path::new("game.nsp"), "nsz");
        assert_eq!(t.title.as_deref(), Some("Mario"));
        assert_eq!(t.title_id.as_deref(), Some("0100000000010000"));
    }

    #[test]
    fn ctr_prefers_english_smdh_title() {
        let info = InfoResult::Ctr(CtrInfo {
            title_id: "0004000000030600".to_string(),
            product_code: "CTR-P-AXXE".to_string(),
            smdh: Some(CtrSmdhInfo {
                titles: vec![
                    CtrSmdhTitle {
                        language: "Japanese".to_string(),
                        short_description: "ジャパン".to_string(),
                        long_description: String::new(),
                        publisher: String::new(),
                    },
                    CtrSmdhTitle {
                        language: "English".to_string(),
                        short_description: "Super Mario".to_string(),
                        long_description: String::new(),
                        publisher: String::new(),
                    },
                ],
                region_names: vec!["USA".to_string()],
                ..Default::default()
            }),
            ..Default::default()
        });
        let t = TemplateTokens::new(Some(&info), Path::new("game.cia"), "z3ds");
        assert_eq!(t.title.as_deref(), Some("Super Mario"));
        assert_eq!(t.region.as_deref(), Some("USA"));
        assert_eq!(t.serial.as_deref(), Some("CTR-P-AXXE"));
        assert_eq!(t.console.as_deref(), Some("3DS"));
    }

    #[test]
    fn dol_falls_back_to_game_name_without_banner() {
        let info = InfoResult::Dol(DolInfo {
            game_id: "GALE01".to_string(),
            game_name: "Smash Bros".to_string(),
            region: "NTSC".to_string(),
            banner: None,
            ..Default::default()
        });
        let t = TemplateTokens::new(Some(&info), Path::new("game.iso"), "rvz");
        assert_eq!(t.title.as_deref(), Some("Smash Bros"));
        assert_eq!(t.serial.as_deref(), Some("GALE01"));
        assert_eq!(t.console.as_deref(), Some("GameCube"));
    }

    #[test]
    fn none_info_yields_only_basename_and_ext() {
        let t = TemplateTokens::new(None, Path::new("game.iso"), "rvz");
        assert!(t.title.is_none());
        assert!(t.title_id.is_none());
        assert!(t.region.is_none());
        assert!(t.console.is_none());
        assert!(t.serial.is_none());
        assert_eq!(t.ext, "rvz");
        assert_eq!(t.basename, "game");
    }

    /// A minimal SMS header payload; Master System and Game Gear share it.
    fn sms_info() -> SmsInfo {
        SmsInfo {
            header_offset: 0x1ff0,
            product_code: 0,
            version: 0,
            region_code: 4,
            region: None,
            rom_size_code: 0,
            rom_size_kb: None,
            checksum: 0,
            computed_checksum: 0,
            checksum_valid: false,
        }
    }

    #[test]
    fn retro_console_comes_from_details_variant() {
        let console_for = |details: RetroDetails| {
            TemplateTokens::new(
                Some(&InfoResult::Retro(RetroInfo {
                    file_size: 0,
                    details,
                })),
                Path::new("game.rom"),
                "zip",
            )
            .console
        };
        assert_eq!(
            console_for(RetroDetails::Lynx(HandyInfo {
                bank0_page_size: 512,
                bank1_page_size: 0,
                version: 1,
                cart_name: "Chip's Challenge".to_string(),
                manufacturer: "Atari".to_string(),
                rotation: 0,
                rotation_name: None,
            }))
            .as_deref(),
            Some("Lynx")
        );
        assert_eq!(
            console_for(RetroDetails::MasterSystem(sms_info())).as_deref(),
            Some("Master System")
        );
        assert_eq!(
            console_for(RetroDetails::GameGear(sms_info())).as_deref(),
            Some("Game Gear")
        );
    }

    /// `{version}`, `{displayVersion}`, `{contentType}`, `{baseTitleId}`,
    /// `{disc}` and `{contentId}` of `info` read from `input`, resolved.
    fn resolved(info: InfoResult, input: &str) -> [String; 6] {
        let t = TemplateTokens::new(Some(&info), Path::new(input), "out");
        [
            "version",
            "displayVersion",
            "contentType",
            "baseTitleId",
            "disc",
            "contentId",
        ]
        .map(|name| resolve_token(name, &t).unwrap())
    }

    #[test]
    fn nx_helper_dedupes_keeping_the_newest_version() {
        let (latest, counts) = nx_latest_version_and_counts([
            (1, CnmtTitleKind::Application, 0),
            (2, CnmtTitleKind::Patch, 65536),
            (2, CnmtTitleKind::Patch, 131072),
            (3, CnmtTitleKind::AddOnContent, 0),
            (4, CnmtTitleKind::AddOnContent, 0),
        ]);
        assert_eq!(latest.as_deref(), Some("131072"));
        assert_eq!(counts.as_deref(), Some("1G+1U+2D"));
    }

    #[test]
    fn an_empty_final_component_is_an_error_but_empty_middles_fold() {
        let t = tokens(Some("..."));
        assert!(apply_template("Switch/{title}", &t).is_err());
        let t = tokens(Some("\u{1}"));
        assert!(apply_template("Switch/{title}", &t).is_err());
        assert_eq!(
            apply_template("a/{title}/b", &t).unwrap(),
            PathBuf::from("a/b")
        );
    }

    #[test]
    fn a_directory_input_is_named_by_its_file_stem() {
        // Organize and every older template read a folder's stem; only the
        // runner's game and title folders swap in the whole name.
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Super Mario Bros. Wonder");
        std::fs::create_dir(&folder).unwrap();
        let t = TemplateTokens::new(None, &folder, "xci");
        assert_eq!(t.basename, "Super Mario Bros");
        let t = TemplateTokens::new(None, Path::new("Game v1.2.nsp"), "xci");
        assert_eq!(t.basename, "Game v1.2");
    }

    #[test]
    fn a_final_part_that_resolves_to_nothing_is_refused() {
        let t = tokens(Some("."));
        for template in [
            "Switch/{title}",
            "Switch/{title}/",
            "Switch/ ",
            "Switch/x/.",
        ] {
            let err = apply_template(template, &t).unwrap_err();
            assert!(
                err.to_string().contains("final component"),
                "{template}: {err}"
            );
        }
        // Empty middle parts still fold away.
        let t = tokens(Some("Game"));
        assert_eq!(
            apply_template("Switch//./{title}/", &t).unwrap(),
            PathBuf::from("Switch/Game")
        );
    }

    #[test]
    fn a_final_token_that_resolves_to_nothing_is_refused() {
        let mut t = tokens(Some(""));
        t.content_type = None;
        for template in ["Switch/{contentType}", "Switch/{title}/"] {
            let err = apply_template(template, &t).unwrap_err();
            assert!(
                err.to_string().contains("final component"),
                "{template}: {err}"
            );
        }
        let err = apply_template("", &t).unwrap_err();
        assert!(err.to_string().contains("empty path"), "{err}");
        // An empty middle token still folds away.
        t.title = Some("Game".to_string());
        t.region = None;
        assert_eq!(
            apply_template("{console}/{region}/{title}.{ext}", &t).unwrap(),
            PathBuf::from("Wii/Game.rvz")
        );
    }

    #[test]
    fn nx_helper_omits_zero_parts() {
        let counts = |kinds: &[CnmtTitleKind]| {
            nx_latest_version_and_counts(kinds.iter().enumerate().map(|(i, k)| (i as u64, *k, 0))).1
        };
        assert_eq!(counts(&[CnmtTitleKind::Application]).as_deref(), Some("1G"));
        assert_eq!(
            counts(&[CnmtTitleKind::Application, CnmtTitleKind::AddOnContent]).as_deref(),
            Some("1G+1D")
        );
        assert_eq!(counts(&[CnmtTitleKind::Patch]).as_deref(), Some("1U"));
    }

    #[test]
    fn nx_helper_ignores_other_kinds_and_empty_input() {
        let (latest, counts) = nx_latest_version_and_counts([
            (1, CnmtTitleKind::Application, 7),
            (2, CnmtTitleKind::Delta, 9),
            (3, CnmtTitleKind::SystemUpdate, 9),
            (4, CnmtTitleKind::Unknown, 9),
        ]);
        assert_eq!(latest, None);
        assert_eq!(counts.as_deref(), Some("1G"));
        assert_eq!(nx_latest_version_and_counts([]), (None, None));
        assert_eq!(
            nx_latest_version_and_counts([(1, CnmtTitleKind::Delta, 1)]),
            (None, None)
        );
    }

    fn strings<const N: usize>(values: [&str; N]) -> [String; N] {
        values.map(str::to_string)
    }

    #[test]
    fn new_tokens_resolve_from_their_fields() {
        let t = tokens(Some("Mario"));
        let p = apply_template(
            "{version}/{displayVersion}/{contentType}/{baseTitleId}/{disc}/{contentId}",
            &t,
        )
        .unwrap();
        assert_eq!(
            p,
            PathBuf::from("2/1.0.2/Game/ABC0/1/UP0001-ABCD00000_00-0000000000000000")
        );
    }

    #[test]
    fn missing_new_tokens_fall_back() {
        let mut t = tokens(Some("Mario"));
        t.version = None;
        t.display_version = None;
        t.content_type = None;
        t.base_title_id = None;
        t.disc = None;
        t.content_id = None;
        let template = "{version}{displayVersion}{contentType}{disc}{contentId}-{baseTitleId}";
        assert_eq!(
            apply_template(template, &t).unwrap(),
            PathBuf::from("-ABCD")
        );

        t.title_id = None;
        assert_eq!(
            apply_template(template, &t).unwrap(),
            PathBuf::from("-game01")
        );

        t.version = Some("7".to_string());
        assert_eq!(
            apply_template("{displayVersion}", &t).unwrap(),
            PathBuf::from("7")
        );
    }

    #[test]
    fn none_info_leaves_the_new_tokens_unset() {
        let t = TemplateTokens::new(None, Path::new("game.iso"), "rvz");
        assert!(t.version.is_none());
        assert!(t.display_version.is_none());
        assert!(t.content_type.is_none());
        assert!(t.base_title_id.is_none());
        assert!(t.disc.is_none());
        assert!(t.content_id.is_none());
    }

    #[test]
    fn nx_tokens_come_from_the_cnmt_and_nacp() {
        let nx = |kind, base, display: &str| {
            InfoResult::Nx(NxInfo {
                full: Some(NxFullInfo {
                    application_title_id: 0x0100_0000_0001_0800,
                    title_version: 65536,
                    title_kind: kind,
                    base_application_id: base,
                    control: Some(NxControl {
                        display_version: display.to_string(),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            })
        };
        assert_eq!(
            resolved(
                nx(CnmtTitleKind::Patch, Some(0x0100_0000_0001_0000), "1.0.1"),
                "update.nsp"
            ),
            strings(["65536", "1.0.1", "Update", "0100000000010000", "", ""])
        );
        assert_eq!(
            resolved(nx(CnmtTitleKind::Application, None, ""), "game.nsp"),
            strings(["65536", "65536", "Game", "0100000000010800", "", ""])
        );
        assert_eq!(
            resolved(nx(CnmtTitleKind::Unknown, None, "1.0.0"), "game.nsp")[2],
            ""
        );
        // Without keys nothing is read, so the base id falls back like the
        // title id.
        assert_eq!(
            resolved(InfoResult::Nx(NxInfo::default()), "game.nsp"),
            strings(["", "", "", "game", "", ""])
        );
    }

    #[test]
    fn nx_firmware_and_nup_tokens() {
        let firmware = InfoResult::NxFirmware(NxFirmwareInfo {
            version: "23.0.1".to_string(),
            major: 23,
            minor: 0,
            micro: 1,
            nca_count: 0,
            title_count: 0,
            decrypted: false,
        });
        assert_eq!(
            resolved(firmware, "fw.zip"),
            strings(["23.0.1", "23.0.1", "", "fw", "", ""])
        );

        let nup = |kind: &str, display: Option<&str>| {
            InfoResult::Nup(NupInfo {
                packages: vec![
                    NupPackageInfo {
                        kind: kind.to_string(),
                        version: 131072,
                        display_version: display.map(str::to_string),
                        ..Default::default()
                    },
                    NupPackageInfo {
                        kind: "base".to_string(),
                        version: 0,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            })
        };
        assert_eq!(
            resolved(nup("update", Some("1.2.0")), "game.nup"),
            strings(["131072", "1.2.0", "Update", "game", "", ""])
        );
        assert_eq!(
            resolved(nup("base", None), "g.nup")[..3],
            strings(["131072", "131072", "Game"])
        );
        assert_eq!(resolved(nup("addon", None), "g.nup")[2], "DLC");
        assert_eq!(resolved(nup("other", None), "g.nup")[2], "");
    }

    #[test]
    fn ctr_tokens_come_from_the_tmd_and_title_id() {
        let ctr = |title_id: &str, version, kind| {
            InfoResult::Ctr(CtrInfo {
                title_id: title_id.to_string(),
                title_version: version,
                content_kind: kind,
                ..Default::default()
            })
        };
        assert_eq!(
            resolved(
                ctr("0004000E00030600", Some(0x0412), Some(ContentKind::Update)),
                "update.cia"
            ),
            strings(["1042", "1.1.2", "Update", "0004000000030600", "", ""])
        );
        assert_eq!(
            resolved(
                ctr("0004008C00030600", Some(0), Some(ContentKind::Dlc)),
                "dlc.cia"
            ),
            strings(["0", "0.0.0", "DLC", "0004000000030600", "", ""])
        );
        // A cart carries no TMD, so no version.
        assert_eq!(
            resolved(
                ctr("0004000000030600", None, Some(ContentKind::Game)),
                "game.3ds"
            ),
            strings(["", "", "Game", "0004000000030600", "", ""])
        );
        // 3DSX has no title id at all.
        assert_eq!(
            resolved(ctr("", None, None), "app.3dsx"),
            strings(["", "", "", "app", "", ""])
        );
    }

    #[test]
    fn wup_tokens_map_updates_and_dlc_to_the_base_id() {
        let wup = |title_id: u64, kind| {
            InfoResult::Wup(WupInfo {
                title_id,
                title_id_hex: format!("{title_id:016X}"),
                content_kind: kind,
                title_version: 48,
                ..Default::default()
            })
        };
        assert_eq!(
            resolved(
                wup(0x0005_000E_1010_1000, Some(ContentKind::Update)),
                "u.wua"
            ),
            strings(["48", "48", "Update", "0005000010101000", "", ""])
        );
        assert_eq!(
            resolved(wup(0x0005_000C_1010_1000, Some(ContentKind::Dlc)), "d.wua")[3],
            "0005000010101000"
        );
        assert_eq!(
            resolved(wup(0x0005_0000_1010_1000, Some(ContentKind::Game)), "g.wua")[3],
            "0005000010101000"
        );
    }

    #[test]
    fn disc_tokens_count_from_one() {
        let dol = InfoResult::Dol(DolInfo {
            disc_number: 1,
            disc_version: 2,
            ..Default::default()
        });
        assert_eq!(
            resolved(dol, "g.iso"),
            strings(["2", "2", "", "g", "2", ""])
        );
        let rvl = InfoResult::Rvl(RvlInfo {
            disc_number: 0,
            disc_version: 1,
            ..Default::default()
        });
        assert_eq!(
            resolved(rvl, "g.iso"),
            strings(["1", "1", "", "g", "1", ""])
        );
    }

    #[test]
    fn ntr_and_retro_tokens_use_the_header_version() {
        let ntr = InfoResult::Ntr(NtrInfo {
            rom_version: 2,
            ..Default::default()
        });
        assert_eq!(resolved(ntr, "g.nds")[..2], strings(["2", "2"]));

        let retro = |details| {
            InfoResult::Retro(RetroInfo {
                file_size: 0,
                details,
            })
        };
        let mut dmg = dmg_info(0);
        dmg.version = 3;
        assert_eq!(resolved(retro(RetroDetails::GameBoy(dmg)), "g.gb")[0], "3");
        assert_eq!(
            resolved(retro(RetroDetails::GameGear(sms_info())), "g.gg")[0],
            "0"
        );
        assert_eq!(
            resolved(
                retro(RetroDetails::SegaSaturn(SaturnInfo {
                    sector_size: 2048,
                    hardware_id: String::new(),
                    maker_id: String::new(),
                    product_number: String::new(),
                    version: "V1.001".to_string(),
                    release_date: String::new(),
                    device_info: String::new(),
                    area_symbols: String::new(),
                    regions: Vec::new(),
                    peripheral_symbols: String::new(),
                    peripherals: Vec::new(),
                    title: String::new(),
                })),
                "g.cue"
            )[0],
            "V1.001"
        );
        // Neo Geo Pocket headers carry no version.
        assert_eq!(
            resolved(retro(RetroDetails::NeoGeoPocket(ngp_info())), "g.ngp")[0],
            ""
        );
    }

    #[test]
    fn sony_tokens() {
        let psx = InfoResult::Psx(PsxInfo {
            console: "PS2".to_string(),
            version: Some("1.01".to_string()),
            ..Default::default()
        });
        assert_eq!(resolved(psx, "g.iso")[..3], strings(["1.01", "1.01", ""]));

        let psp = InfoResult::Psp(PspInfo {
            version: Some("1.02".to_string()),
            content_kind: Some(ContentKind::Game),
            ..Default::default()
        });
        assert_eq!(
            resolved(psp, "g.iso")[..3],
            strings(["1.02", "1.02", "Game"])
        );

        let pbp = InfoResult::Pbp(PbpInfo {
            physical_bytes: 0,
            version: 0x10000,
            title: None,
            disc_id: None,
            disc_version: Some("1.00".to_string()),
            category: None,
            category_label: None,
            content_kind: Some(ContentKind::Update),
            psp_system_ver: None,
            parental_level: None,
            region: None,
            icon: None,
            background: None,
            segments: Vec::new(),
            psar_kind: None,
            discs: Vec::new(),
            extracted: false,
        });
        assert_eq!(
            resolved(pbp, "EBOOT.PBP")[..3],
            strings(["1.00", "1.00", "Update"])
        );

        let ps3 = |app_ver: Option<&str>| {
            InfoResult::Ps3(Ps3Info {
                app_ver: app_ver.map(str::to_string),
                version: Some("01.00".to_string()),
                content_kind: Some(ContentKind::Game),
                ..Default::default()
            })
        };
        assert_eq!(
            resolved(ps3(Some("01.02")), "g.iso")[..3],
            strings(["01.02", "01.02", "Game"])
        );
        assert_eq!(resolved(ps3(None), "g.iso")[0], "01.00");

        let vpk = InfoResult::Vpk(VpkInfo {
            app_ver: Some("01.05".to_string()),
            content_id: Some("PCSE00001".to_string()),
            content_kind: Some(ContentKind::Game),
            ..Default::default()
        });
        assert_eq!(
            resolved(vpk, "g.vpk"),
            strings(["01.05", "01.05", "Game", "g", "", "PCSE00001"])
        );

        let pkg = InfoResult::Pkg(PkgInfo {
            content_id: "UP0001-NPUB00001_00-0000000000000001".to_string(),
            content_kind: Some(ContentKind::Dlc),
            ..Default::default()
        });
        assert_eq!(
            resolved(pkg, "g.pkg"),
            strings([
                "",
                "",
                "DLC",
                "g",
                "",
                "UP0001-NPUB00001_00-0000000000000001"
            ])
        );

        let ps4 = |app_ver: Option<&str>| {
            InfoResult::Ps4Pkg(Ps4PkgInfo {
                content_id: "UP0001-CUSA00001_00-0000000000000001".to_string(),
                app_ver: app_ver.map(str::to_string),
                version: Some("01.00".to_string()),
                content_kind: Some(ContentKind::Update),
                ..Default::default()
            })
        };
        assert_eq!(
            resolved(ps4(Some("01.03")), "g.pkg"),
            strings([
                "01.03",
                "01.03",
                "Update",
                "g",
                "",
                "UP0001-CUSA00001_00-0000000000000001"
            ])
        );
        assert_eq!(resolved(ps4(None), "g.pkg")[0], "01.00");

        let ps5 = InfoResult::Ps5Pkg(Ps5PkgInfo {
            content_id: "UP0001-PPSA00001_00-0000000000000001".to_string(),
            content_version: Some("01.000.002".to_string()),
            content_kind: Some(ContentKind::Game),
            ..Default::default()
        });
        assert_eq!(
            resolved(ps5, "g.pkg"),
            strings([
                "01.000.002",
                "01.000.002",
                "Game",
                "g",
                "",
                "UP0001-PPSA00001_00-0000000000000001"
            ])
        );
    }

    fn xex_info(disc_number: u8) -> XexInfo {
        XexInfo {
            title_id: 0,
            title_id_hex: String::new(),
            media_id: 0,
            version: "1.0.3.0".to_string(),
            version_raw: 0,
            base_version: String::new(),
            base_version_raw: 0,
            disc_number,
            disc_count: 2,
            platform: 0,
            original_pe_name: None,
            region: 0,
            region_names: Vec::new(),
            allowed_media: 0,
            title_name: None,
            icon: None,
        }
    }

    fn xiso(xbe: Option<XbeInfo>, xex: Option<XexInfo>) -> InfoResult {
        InfoResult::Xbox(XisoInfo {
            kind: PartitionKind::Trimmed,
            base: 0,
            root_sector: 0,
            root_size: 0,
            file_count: 0,
            dir_count: 0,
            total_file_bytes: 0,
            image_size: 0,
            xbe,
            xex,
            root_entries: Vec::new(),
        })
    }

    #[test]
    fn xbox_tokens_count_discs_from_one() {
        let xbe = XbeInfo {
            version: 3,
            disc_number: 0,
            ..Default::default()
        };
        assert_eq!(
            resolved(xiso(Some(xbe), None), "g.iso"),
            strings(["3", "3", "", "g", "1", ""])
        );
        assert_eq!(
            resolved(xiso(None, Some(xex_info(2))), "g.iso"),
            strings(["1.0.3.0", "1.0.3.0", "", "g", "2", ""])
        );
        let zar = |xex| {
            InfoResult::Xenon(ZarInfo {
                file_count: 0,
                dir_count: 0,
                logical_size: 0,
                compressed_size: 0,
                block_count: 0,
                has_default_xex: true,
                xbe: None,
                xex,
                root_entries: Vec::new(),
            })
        };
        assert_eq!(
            resolved(zar(Some(xex_info(1))), "g.zar"),
            strings(["1.0.3.0", "1.0.3.0", "", "g", "1", ""])
        );
        // A XEX without execution info reports disc 0, which names none.
        assert_eq!(resolved(zar(Some(xex_info(0))), "g.zar")[4], "");
    }

    #[test]
    fn base_title_id_maps_only_3ds_and_wii_u_add_ons() {
        for (id, base) in [
            (0x0004_000E_0003_0600, 0x0004_0000_0003_0600),
            (0x0004_008C_0003_0600, 0x0004_0000_0003_0600),
            (0x0004_0000_0003_0600, 0x0004_0000_0003_0600),
            (0x0004_0010_0002_0000, 0x0004_0010_0002_0000),
            (0x0005_000E_1010_1000, 0x0005_0000_1010_1000),
            (0x0005_000C_1010_1000, 0x0005_0000_1010_1000),
            (0x0005_0002_1010_1000, 0x0005_0002_1010_1000),
            (0x0100_0000_0001_0800, 0x0100_0000_0001_0800),
        ] {
            assert_eq!(base_title_id(id), base, "{id:016X}");
        }
    }

    /// `{title}`, `{titleId}`, `{serial}` and `{region}` of `info`.
    fn meta(info: InfoResult) -> [String; 4] {
        let t = TemplateTokens::new(Some(&info), Path::new("g.bin"), "out");
        ["title", "titleId", "serial", "region"].map(|name| resolve_token(name, &t).unwrap())
    }

    fn retro(details: RetroDetails) -> InfoResult {
        InfoResult::Retro(RetroInfo {
            file_size: 0,
            details,
        })
    }

    #[test]
    fn xbox_meta_comes_from_the_xbe_or_the_xex() {
        let xbe = XbeInfo {
            title_name: "Halo".to_string(),
            title_id_code: "MS-004".to_string(),
            region_names: vec!["North America".to_string(), "Japan".to_string()],
            ..Default::default()
        };
        assert_eq!(
            meta(xiso(Some(xbe), None)),
            strings(["Halo", "MS-004", "MS-004", "North America, Japan"])
        );
        let xex = XexInfo {
            title_name: Some("Halo 3".to_string()),
            title_id_hex: "4D5307E6".to_string(),
            region_names: vec!["NTSC-U".to_string()],
            ..xex_info(1)
        };
        assert_eq!(
            meta(xiso(None, Some(xex.clone()))),
            strings(["Halo 3", "4D5307E6", "4D5307E6", "NTSC-U"])
        );
        let zar = InfoResult::Xenon(ZarInfo {
            file_count: 0,
            dir_count: 0,
            logical_size: 0,
            compressed_size: 0,
            block_count: 0,
            has_default_xex: true,
            xbe: None,
            xex: Some(xex),
            root_entries: Vec::new(),
        });
        assert_eq!(
            meta(zar),
            strings(["Halo 3", "4D5307E6", "4D5307E6", "NTSC-U"])
        );
    }

    #[test]
    fn xbox_folder_and_god_tokens_name_their_console_and_title() {
        let console = |info: &InfoResult| {
            TemplateTokens::new(Some(info), Path::new("g"), "out")
                .console
                .unwrap_or_default()
        };
        let xbe = XbeInfo {
            title_name: "Halo".to_string(),
            title_id_code: "MS-004".to_string(),
            version: 3,
            disc_number: 0,
            ..Default::default()
        };
        let xbox = InfoResult::XboxFolder(crate::info::XboxFolderInfo {
            platform: "Xbox".to_string(),
            total_file_bytes: 0,
            xbe: Some(xbe),
            xex: None,
        });
        assert_eq!(console(&xbox), "Xbox");
        assert_eq!(
            meta(xbox.clone()),
            strings(["Halo", "MS-004", "MS-004", ""])
        );
        assert_eq!(
            resolved(xbox, "g"),
            strings(["3", "3", "", "MS-004", "1", ""])
        );

        let xex = XexInfo {
            title_name: Some("Halo 3".to_string()),
            title_id_hex: "4D5307E6".to_string(),
            region_names: vec!["NTSC-U".to_string()],
            ..xex_info(1)
        };
        let x360 = InfoResult::XboxFolder(crate::info::XboxFolderInfo {
            platform: "Xbox 360".to_string(),
            total_file_bytes: 0,
            xbe: None,
            xex: Some(xex),
        });
        assert_eq!(console(&x360), "Xbox 360");
        assert_eq!(
            meta(x360),
            strings(["Halo 3", "4D5307E6", "4D5307E6", "NTSC-U"])
        );

        let god = InfoResult::God(crate::info::GodInfo {
            title_id: 0x4D53_07E6,
            media_id: 0x1122_3344,
            title_name: Some("Halo 3".to_string()),
            icon: None,
            physical_bytes: 0,
        });
        assert_eq!(console(&god), "Xbox 360");
        assert_eq!(meta(god), strings(["Halo 3", "4D5307E6", "4D5307E6", ""]));
    }

    #[test]
    fn x1z_tokens_name_the_console_title_and_version() {
        let info = InfoResult::X1z(crate::info::X1zInfo {
            content: X1zContent::Dlc,
            platform: "Xbox One".to_string(),
            display_name: Some("Contoso Racer".to_string()),
            identity_name: None,
            publisher: None,
            version: "1.0.0.20".to_string(),
            package_full_name: None,
            title_id: Some("1A2B3C4D".to_string()),
            scid: None,
            executable: None,
            file_count: None,
            total_file_bytes: None,
            icon: None,
            container: None,
        });
        let tokens = TemplateTokens::new(Some(&info), Path::new("g.x1z"), "x1z");
        assert_eq!(
            apply_template("{console}/{title} [{titleId}] {contentType}.{ext}", &tokens).unwrap(),
            Path::new("Xbox One _ Series X_S/Contoso Racer [1A2B3C4D] DLC.x1z")
        );
        assert_eq!(
            meta(info.clone()),
            strings(["Contoso Racer", "1A2B3C4D", "1A2B3C4D", ""])
        );
        assert_eq!(resolved(info, "g.x1z")[0], "1.0.0.20");
    }

    #[test]
    fn retro_meta_comes_from_the_header() {
        let gba = AgbInfo {
            title: "TESTGAME".to_string(),
            game_code: "ATSE".to_string(),
            region: Some("USA".to_string()),
            maker_code: String::new(),
            version: 0,
            header_checksum: 0,
            computed_header_checksum: 0,
            header_checksum_valid: true,
            logo_valid: true,
            save_type: None,
        };
        assert_eq!(
            meta(retro(RetroDetails::Gba(gba))),
            strings(["TESTGAME", "ATSE", "ATSE", "USA"])
        );
        let saturn = SaturnInfo {
            sector_size: 2048,
            hardware_id: String::new(),
            maker_id: String::new(),
            product_number: "MK-81000".to_string(),
            version: String::new(),
            release_date: String::new(),
            device_info: String::new(),
            area_symbols: String::new(),
            regions: vec!["Japan".to_string(), "USA".to_string()],
            peripheral_symbols: String::new(),
            peripherals: Vec::new(),
            title: "NIGHTS".to_string(),
        };
        assert_eq!(
            meta(retro(RetroDetails::SegaSaturn(saturn))),
            strings(["NIGHTS", "MK-81000", "MK-81000", "Japan, USA"])
        );
        let mut sms = sms_info();
        sms.product_code = 7012;
        sms.region = Some("Export".to_string());
        assert_eq!(
            meta(retro(RetroDetails::MasterSystem(sms))),
            strings(["g", "7012", "7012", "Export"])
        );
        // An unset product code falls back to the basename.
        assert_eq!(
            meta(retro(RetroDetails::GameGear(sms_info()))),
            strings(["g", "g", "g", ""])
        );
        let mut dmg = dmg_info(0);
        dmg.destination_name = Some("Japan".to_string());
        assert_eq!(
            meta(retro(RetroDetails::GameBoy(dmg))),
            strings(["ZELDA", "g", "g", "Japan"])
        );
    }

    #[test]
    fn chd_and_cso_take_the_inner_disc_metadata_and_keep_their_console() {
        let chd = InfoResult::Chd(ChdInfo {
            content: Some(DiscContent::Psx(PsxInfo {
                console: "PS1".to_string(),
                title_id: Some("SLUS_000.01".to_string()),
                version: Some("1.00".to_string()),
                ..Default::default()
            })),
            ..Default::default()
        });
        let t = TemplateTokens::new(Some(&chd), Path::new("g.chd"), "chd");
        assert_eq!(t.console.as_deref(), Some("CHD"));
        assert_eq!(t.serial.as_deref(), Some("SLUS_000.01"));
        assert_eq!(t.version.as_deref(), Some("1.00"));

        let cso = InfoResult::Cso(CsoInfo {
            content: Some(DiscContent::Psp(PspInfo {
                title: Some("Patapon".to_string()),
                title_id: Some("UCUS98711".to_string()),
                content_kind: Some(ContentKind::Game),
                ..Default::default()
            })),
            ..Default::default()
        });
        let t = TemplateTokens::new(Some(&cso), Path::new("g.cso"), "cso");
        assert_eq!(t.console.as_deref(), Some("CSO"));
        assert_eq!(t.title.as_deref(), Some("Patapon"));
        assert_eq!(t.title_id.as_deref(), Some("UCUS98711"));
        assert_eq!(t.content_type.as_deref(), Some("Game"));
    }

    #[test]
    fn nup_title_and_id_come_from_the_first_package() {
        let nup = InfoResult::Nup(NupInfo {
            packages: vec![NupPackageInfo {
                kind: "base".to_string(),
                name: Some("Zelda".to_string()),
                program_id: Some("01007EF00011E000".to_string()),
                ..Default::default()
            }],
            ..Default::default()
        });
        assert_eq!(meta(nup), strings(["Zelda", "01007EF00011E000", "g", ""]));
    }
}
