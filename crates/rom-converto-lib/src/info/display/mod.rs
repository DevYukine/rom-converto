//! The normalized `display` block: one title, publisher, description, icon
//! and background per [`InfoResult`], picked the same way for every format
//! so consumers need no per-console code.

use super::retro::RetroDetails;
use super::{
    ArchiveMemberInfo, CtrInfo, DiscContent, DolInfo, Image, InfoResult, MultilingualString,
    NtrInfo, NxInfo, NxarInfo, RvlInfo, WadInfo, WupInfo,
};
use crate::microsoft::xbox::XbeInfo;
use crate::microsoft::xex::XexInfo;
use crate::nintendo::ntr::info::NtrBannerInfo;
use crate::nintendo::nup::info::NupPackageInfo;
use crate::util::maker_codes::lookup_maker;
use serde::{Deserialize, Serialize};

/// What to show for a file, picked from its format-specific metadata.
/// Every field is `None` when the format carries nothing for it. Text is
/// trimmed, free of NULs and has each whitespace run collapsed to one space.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct InfoDisplay {
    /// The game name from the title metadata, English first, else the header name.
    pub title: Option<String>,
    /// The publisher from the title metadata, English first, else the maker name.
    pub publisher: Option<String>,
    /// The long blurb from a GameCube banner; no other format carries one.
    pub description: Option<String>,
    /// The image the console's own menu shows for the title, GameCube and Wii banners included.
    pub icon: Option<Image>,
    /// The full-screen backdrop, where the format carries one.
    pub background: Option<Image>,
}

/// An [`InfoResult`] with its [`InfoDisplay`], serialized as the info
/// fields plus a `display` key. `info --json`, the runner and the GUI emit
/// this shape.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct InfoOutput {
    #[serde(flatten)]
    pub info: InfoResult,
    pub display: InfoDisplay,
    /// The archive member read, when the input was an archive.
    // Boxed so the runner's payload enum stays small.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub archive_member: Option<Box<ArchiveMemberInfo>>,
}

impl From<InfoResult> for InfoOutput {
    fn from(info: InfoResult) -> Self {
        let display = info.display();
        Self {
            info,
            display,
            archive_member: None,
        }
    }
}

impl InfoResult {
    /// Picks the display fields for this result.
    pub fn display(&self) -> InfoDisplay {
        match self {
            InfoResult::Ctr(info) => ctr(info),
            InfoResult::Ntr(info) => ntr(info),
            InfoResult::Dol(info) => dol(info),
            InfoResult::Rvl(info) => rvl(info),
            InfoResult::Wad(info) => wad(info),
            InfoResult::Wup(info) => wup(info),
            InfoResult::Nx(info) => nx(info),
            InfoResult::Nup(info) => nup(&info.packages, &info.icon),
            InfoResult::NxRaw(info) => nup(&info.packages, &info.icon),
            InfoResult::Nxar(info) => nxar(info),
            InfoResult::Xbox(info) => xbox(info.xbe.as_ref(), info.xex.as_ref()),
            InfoResult::Xenon(info) => xbox(info.xbe.as_ref(), info.xex.as_ref()),
            InfoResult::XboxFolder(info) => xbox(info.xbe.as_ref(), info.xex.as_ref()),
            InfoResult::God(info) => title_and_art(&info.title_name, &info.icon, &None),
            InfoResult::X1z(info) => InfoDisplay {
                publisher: clean_opt(&info.publisher),
                ..title_and_art(&info.display_name, &info.icon, &None)
            },
            InfoResult::Psp(info) => title_and_art(&info.title, &info.icon, &info.background),
            InfoResult::Pbp(info) => title_and_art(&info.title, &info.icon, &info.background),
            InfoResult::Ps3(info) => title_and_art(&info.title, &info.icon, &info.background),
            InfoResult::Vpk(info) => title_and_art(&info.title, &info.icon, &info.background),
            InfoResult::Pkg(info) => title_and_art(&info.title, &info.icon, &info.background),
            InfoResult::Ps4Pkg(info) => title_and_art(&info.title, &info.icon, &info.background),
            InfoResult::Ps5Pkg(info) => title_and_art(&info.title, &info.icon, &info.background),
            InfoResult::Chd(info) => disc(&info.content),
            InfoResult::Cso(info) => disc(&info.content),
            InfoResult::Retro(info) => retro(&info.details),
            // The first entry that read stands for the playlist's game.
            InfoResult::Playlist(info) => info
                .entries
                .iter()
                .find_map(|e| e.info.as_deref())
                .map(InfoResult::display)
                .unwrap_or_default(),
            InfoResult::Psx(_)
            | InfoResult::NxFirmware(_)
            | InfoResult::LaserDisc(_)
            | InfoResult::Disc(_) => InfoDisplay::default(),
        }
    }
}

fn clean(text: &str) -> Option<String> {
    let text = text.replace('\0', "");
    let cleaned = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!cleaned.is_empty()).then_some(cleaned)
}

fn clean_opt(text: &Option<String>) -> Option<String> {
    text.as_deref().and_then(clean)
}

fn primary(text: &MultilingualString) -> Option<String> {
    text.primary().and_then(clean)
}

fn maker(code: &str) -> Option<String> {
    lookup_maker(code).map(str::to_string)
}

fn english_first<T>(entries: &[T], language: impl Fn(&T) -> &str) -> Option<&T> {
    ["English", "AmericanEnglish", "BritishEnglish"]
        .into_iter()
        .find_map(|want| entries.iter().find(|entry| language(entry) == want))
        .or_else(|| entries.first())
}

fn title_and_art(
    title: &Option<String>,
    icon: &Option<Image>,
    background: &Option<Image>,
) -> InfoDisplay {
    InfoDisplay {
        title: clean_opt(title),
        icon: icon.clone(),
        background: background.clone(),
        ..Default::default()
    }
}

// A DSiWare title has no SMDH, so it falls back to its SRL banner.
fn ctr(info: &CtrInfo) -> InfoDisplay {
    let entry = info
        .smdh
        .as_ref()
        .and_then(|smdh| english_first(&smdh.titles, |t| &t.language));
    let (banner_title, banner_publisher) = banner_title_and_publisher(info.srl_banner.as_ref());
    InfoDisplay {
        title: entry
            .and_then(|t| clean(&t.short_description).or_else(|| clean(&t.long_description)))
            .or(banner_title),
        publisher: entry
            .and_then(|t| clean(&t.publisher))
            .or(banner_publisher)
            .or_else(|| clean_opt(&info.maker_name)),
        icon: info
            .icon
            .clone()
            .or_else(|| info.srl_banner.as_ref().map(|banner| banner.icon.clone())),
        ..Default::default()
    }
}

fn ntr(info: &NtrInfo) -> InfoDisplay {
    let (title, publisher) = banner_title_and_publisher(info.banner.as_ref());
    InfoDisplay {
        title: title.or_else(|| clean(&info.game_title)),
        publisher: publisher.or_else(|| maker(&info.maker_code)),
        icon: info.banner.as_ref().map(|banner| banner.icon.clone()),
        ..Default::default()
    }
}

// The banner title holds the name on its first lines and the publisher on
// the last one, so a two-line or longer banner is split there.
fn banner_title_and_publisher(banner: Option<&NtrBannerInfo>) -> (Option<String>, Option<String>) {
    let mut lines: Vec<String> = banner
        .and_then(|banner| banner.titles.primary())
        .unwrap_or_default()
        .split('\n')
        .filter_map(clean)
        .collect();
    let publisher = if lines.len() > 1 { lines.pop() } else { None };
    let title = (!lines.is_empty()).then(|| lines.join(" "));
    (title, publisher)
}

fn dol(info: &DolInfo) -> InfoDisplay {
    let entry = info
        .banner
        .as_ref()
        .and_then(|banner| english_first(&banner.titles, |t| &t.language));
    InfoDisplay {
        title: entry
            .and_then(|t| clean(&t.long_game_name).or_else(|| clean(&t.short_game_name)))
            .or_else(|| clean(&info.game_name)),
        publisher: entry
            .and_then(|t| clean(&t.long_maker).or_else(|| clean(&t.short_maker)))
            .or_else(|| clean_opt(&info.maker_name)),
        description: entry.and_then(|t| clean(&t.description)),
        icon: info.banner_image.clone(),
        background: None,
    }
}

fn rvl(info: &RvlInfo) -> InfoDisplay {
    InfoDisplay {
        title: info
            .imet_names
            .as_ref()
            .and_then(primary)
            .or_else(|| clean(&info.game_name)),
        publisher: clean_opt(&info.maker_name),
        icon: info.image.clone(),
        ..Default::default()
    }
}

fn wad(info: &WadInfo) -> InfoDisplay {
    InfoDisplay {
        title: info.imet_names.as_ref().and_then(primary),
        icon: info.image.clone(),
        ..Default::default()
    }
}

fn wup(info: &WupInfo) -> InfoDisplay {
    let meta = info.meta.as_ref();
    InfoDisplay {
        title: meta.and_then(|m| primary(&m.long_names).or_else(|| primary(&m.short_names))),
        publisher: meta.and_then(|m| primary(&m.publishers).or_else(|| clean_opt(&m.company_name))),
        icon: info.image.clone(),
        background: info.background.clone(),
        ..Default::default()
    }
}

fn nx(info: &NxInfo) -> InfoDisplay {
    let control = info.full.as_ref().and_then(|full| full.control.as_ref());
    let entry = control.and_then(|c| english_first(&c.titles, |t| &t.language));
    InfoDisplay {
        title: entry.and_then(|t| clean(&t.name)),
        publisher: entry.and_then(|t| clean(&t.publisher)),
        icon: control.and_then(|c| c.icon.clone()),
        ..Default::default()
    }
}

/// Display fields of a NUP or RAW dump: the base package, else the first.
fn nup(packages: &[NupPackageInfo], icon: &Option<Image>) -> InfoDisplay {
    let package = packages
        .iter()
        .find(|p| p.kind == "base")
        .or_else(|| packages.first());
    InfoDisplay {
        title: package.and_then(|p| clean_opt(&p.name)),
        publisher: package.and_then(|p| clean_opt(&p.publisher)),
        icon: icon.clone(),
        ..Default::default()
    }
}

fn nxar(info: &NxarInfo) -> InfoDisplay {
    let app = info.apps.first();
    InfoDisplay {
        title: app.and_then(|a| clean_opt(&a.title)),
        publisher: app.and_then(|a| clean_opt(&a.publisher)),
        icon: info.icon.clone(),
        ..Default::default()
    }
}

// The root `default.xbe` wins over a `default.xex`.
fn xbox(xbe: Option<&XbeInfo>, xex: Option<&XexInfo>) -> InfoDisplay {
    InfoDisplay {
        title: xbe
            .and_then(|x| clean(&x.title_name))
            .or_else(|| xex.and_then(|x| clean_opt(&x.title_name))),
        icon: xbe
            .and_then(|x| x.icon.as_ref())
            .or_else(|| xex.and_then(|x| x.icon.as_ref()))
            .cloned(),
        ..Default::default()
    }
}

fn disc(content: &Option<DiscContent>) -> InfoDisplay {
    match content {
        Some(DiscContent::Psp(info)) => title_and_art(&info.title, &info.icon, &info.background),
        Some(DiscContent::Ps3(info)) => title_and_art(&info.title, &info.icon, &info.background),
        Some(DiscContent::Retro(details)) => retro(details),
        Some(DiscContent::Psx(_) | DiscContent::Volume(_)) | None => InfoDisplay::default(),
    }
}

fn retro(details: &RetroDetails) -> InfoDisplay {
    let (title, publisher) = match details {
        RetroDetails::Snes(i) => (clean(&i.title), None),
        RetroDetails::N64(i) => (clean(&i.internal_name), None),
        RetroDetails::GameBoy(i) => (clean(&i.title), None),
        RetroDetails::Gba(i) => (clean(&i.title), maker(&i.maker_code)),
        RetroDetails::MegaDrive(i) | RetroDetails::Sega32x(i) => (
            clean(&i.overseas_title).or_else(|| clean(&i.domestic_title)),
            None,
        ),
        RetroDetails::VirtualBoy(i) => (clean(&i.title), maker(&i.maker_code)),
        RetroDetails::NeoGeoPocket(i) => (clean(&i.title), None),
        RetroDetails::Lynx(i) => (clean(&i.cart_name), clean(&i.manufacturer)),
        RetroDetails::Atari7800(i) => (clean(&i.title), None),
        RetroDetails::Fds(i) => (i.sides.first().and_then(|s| clean(&s.game_name)), None),
        RetroDetails::SegaSaturn(i) => (clean(&i.title), None),
        RetroDetails::SegaCd(i) => (
            clean(&i.overseas_title).or_else(|| clean(&i.domestic_title)),
            None,
        ),
        RetroDetails::Dreamcast(i) => (clean(&i.title), clean(&i.maker_name)),
        RetroDetails::Nes(_)
        | RetroDetails::NesHeaderless
        | RetroDetails::LynxHeaderless
        | RetroDetails::Atari7800Headerless
        | RetroDetails::MasterSystem(_)
        | RetroDetails::GameGear(_)
        | RetroDetails::WonderSwan(_) => (None, None),
    };
    InfoDisplay {
        title,
        publisher,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests;
