//! Acceptance tests for the display block.

use super::*;
use crate::info::retro::RetroDetails;
use crate::info::{
    ChdInfo, CsoInfo, CtrInfo, DiscContent, DolInfo, Image, InfoResult, LanguageCode, LdAviInfo,
    MultilingualString, NtrInfo, NupInfo, NxInfo, NxarInfo, PbpInfo, Ps3Info, PspInfo, PsxInfo,
    RetroInfo, RvlInfo, WupInfo, XisoInfo, ZarInfo,
};
use crate::microsoft::xbox::XbeInfo;
use crate::microsoft::xdvdfs::PartitionKind;
use crate::microsoft::xex::XexInfo;
use crate::nintendo::agb::AgbInfo;
use crate::nintendo::ctr::info::{CtrSmdhInfo, CtrSmdhTitle};
use crate::nintendo::dol::info::{GcBannerInfo, GcBannerTitleInfo};
use crate::nintendo::hvc::HvcInfo;
use crate::nintendo::ntr::info::NtrBannerInfo;
use crate::nintendo::nup::info::NupPackageInfo;
use crate::nintendo::nx::info::{NxControl, NxFullInfo, NxNacpTitle};
use crate::nintendo::nxar::info::NxarAppInfo;
use crate::nintendo::wup::info::WupMetaInfo;
use crate::sony::psp::pbp::test_fixtures::build_pbp;
use crate::util::CancelToken;
use crate::util::sfo::test_fixtures::{Val, build_sfo};
use serde_json::json;
use std::collections::BTreeSet;

/// A PNG with a real signature and IHDR, the only part `Image::from_png` reads.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    out.extend_from_slice(&13u32.to_be_bytes());
    out.extend_from_slice(b"IHDR");
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&[8, 6, 0, 0, 0]);
    out
}

fn image(width: u32, height: u32) -> Image {
    Image::new(png(width, height), width, height)
}

fn size(img: &Option<Image>) -> Option<(u32, u32)> {
    img.as_ref().map(|i| (i.width, i.height))
}

fn multi(pairs: &[(LanguageCode, &str)]) -> MultilingualString {
    MultilingualString::from_pairs(pairs.iter().map(|(lang, text)| (*lang, text.to_string())))
}

fn assert_empty(display: &InfoDisplay) {
    assert!(
        display.title.is_none()
            && display.publisher.is_none()
            && display.description.is_none()
            && display.icon.is_none()
            && display.background.is_none(),
        "{display:?}"
    );
}

fn ntr_banner(text: &str) -> NtrBannerInfo {
    NtrBannerInfo {
        banner_version: 1,
        titles: multi(&[(LanguageCode::English, text)]),
        banner_crc16: 0,
        banner_crc16_computed: 0,
        banner_crc16_valid: true,
        icon: image(32, 32),
    }
}

fn ntr(maker_code: &str, banner: Option<NtrBannerInfo>) -> InfoResult {
    InfoResult::Ntr(NtrInfo {
        game_title: "TEST GAME".to_string(),
        maker_code: maker_code.to_string(),
        banner,
        ..Default::default()
    })
}

fn ctr_title(language: &str, short: &str, long: &str, publisher: &str) -> CtrSmdhTitle {
    CtrSmdhTitle {
        language: language.to_string(),
        short_description: short.to_string(),
        long_description: long.to_string(),
        publisher: publisher.to_string(),
    }
}

fn ctr_with_titles(titles: Vec<CtrSmdhTitle>) -> InfoResult {
    InfoResult::Ctr(CtrInfo {
        smdh: Some(CtrSmdhInfo {
            titles,
            ..Default::default()
        }),
        ..Default::default()
    })
}

fn xex(title: Option<&str>, icon: Option<Image>) -> XexInfo {
    XexInfo {
        title_id: 0,
        title_id_hex: String::new(),
        media_id: 0,
        version: String::new(),
        version_raw: 0,
        base_version: String::new(),
        base_version_raw: 0,
        disc_number: 0,
        disc_count: 0,
        platform: 0,
        original_pe_name: None,
        region: 0,
        region_names: Vec::new(),
        allowed_media: 0,
        title_name: title.map(str::to_string),
        icon,
    }
}

fn xbox(xbe: Option<XbeInfo>, xex_info: Option<XexInfo>) -> InfoResult {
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
        xex: xex_info,
        root_entries: Vec::new(),
    })
}

fn eboot() -> Vec<u8> {
    let sfo = build_sfo(&[
        ("DISC_ID", Val::Str("ULUS99999")),
        ("TITLE", Val::Str("Display Test")),
    ]);
    build_pbp(
        0x0001_0000,
        &[&sfo, &png(144, 80), &[], &[], &png(480, 272), &[], &[], &[]],
    )
}

#[test]
fn output_json_puts_display_next_to_kind_and_detail_fields() {
    let info = InfoResult::Ntr(NtrInfo {
        game_code: "ARCE".to_string(),
        banner: Some(ntr_banner("Game Title\nPublisher Co")),
        ..Default::default()
    });

    let value = serde_json::to_value(InfoOutput::from(info)).unwrap();

    assert_eq!(value["kind"], "ntr");
    assert_eq!(value["game_code"], "ARCE");
    assert_eq!(value["display"]["title"], "Game Title");
    assert_eq!(value["display"]["publisher"], "Publisher Co");
    let keys: BTreeSet<&str> = value["display"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        BTreeSet::from(["background", "description", "icon", "publisher", "title"])
    );
}

#[test]
fn kinds_without_metadata_serialize_null_display_keys() {
    let info = InfoResult::Psx(PsxInfo::default());

    let value = serde_json::to_value(InfoOutput::from(info)).unwrap();

    assert_eq!(value["kind"], "psx");
    assert_eq!(
        value["display"],
        json!({
            "title": null,
            "publisher": null,
            "description": null,
            "icon": null,
            "background": null
        })
    );
    assert_empty(&InfoResult::LaserDisc(LdAviInfo::default()).display());
}

#[test]
fn image_serializes_png_as_padded_standard_base64() {
    let img = Image::new(b"\x89PNG\r\n\x1a\n".to_vec(), 144, 80);

    let value = serde_json::to_value(&img).unwrap();

    assert_eq!(
        value,
        json!({"png_base64": "iVBORw0KGgo=", "width": 144, "height": 80})
    );
}

#[test]
fn image_json_round_trips_to_the_same_bytes_and_size() {
    let bytes: Vec<u8> = (0..=255).collect();
    let value = serde_json::to_value(Image::new(bytes.clone(), 480, 272)).unwrap();
    assert!(value["png_base64"].is_string(), "{value}");
    assert!(value.get("png_bytes").is_none(), "{value}");

    let back: Image = serde_json::from_value(value).unwrap();

    assert_eq!(back.png_bytes, bytes);
    assert_eq!((back.width, back.height), (480, 272));
}

#[test]
fn ntr_three_line_banner_splits_title_and_publisher() {
    let info = ntr(
        "08",
        Some(ntr_banner("  Super\n  Test   Game \n\n Publisher Co  ")),
    );

    let d = info.display();

    assert_eq!(d.title.as_deref(), Some("Super Test Game"));
    assert_eq!(d.publisher.as_deref(), Some("Publisher Co"));
    assert_eq!(size(&d.icon), Some((32, 32)));
}

#[test]
fn ntr_two_line_banner_takes_last_line_as_publisher() {
    let d = ntr("08", Some(ntr_banner("Game Title\nPublisher Co"))).display();

    assert_eq!(d.title.as_deref(), Some("Game Title"));
    assert_eq!(d.publisher.as_deref(), Some("Publisher Co"));
}

#[test]
fn ntr_one_line_banner_falls_back_to_maker_name() {
    let d = ntr("01", Some(ntr_banner("Only Title"))).display();

    assert_eq!(d.title.as_deref(), Some("Only Title"));
    assert_eq!(d.publisher.as_deref(), Some("Nintendo"));
}

#[test]
fn ntr_without_banner_uses_header_title_and_no_icon() {
    let d = ntr("01", None).display();

    assert_eq!(d.title.as_deref(), Some("TEST GAME"));
    assert!(d.icon.is_none());
}

#[test]
fn ctr_english_title_wins_over_japanese_first() {
    let info = ctr_with_titles(vec![
        ctr_title("Japanese", "ジャパン", "ジャパン長", "日本社"),
        ctr_title("English", "Short Name", "Long Name", "Pub Ltd"),
    ]);

    let d = info.display();

    assert_eq!(d.title.as_deref(), Some("Short Name"));
    assert_eq!(d.publisher.as_deref(), Some("Pub Ltd"));
    assert!(d.description.is_none());
}

#[test]
fn ctr_falls_back_to_long_description_and_maker_name() {
    let info = InfoResult::Ctr(CtrInfo {
        smdh: Some(CtrSmdhInfo {
            titles: vec![ctr_title("English", "", "Long Name", "")],
            ..Default::default()
        }),
        maker_name: Some("Maker".to_string()),
        ..Default::default()
    });

    let d = info.display();

    assert_eq!(d.title.as_deref(), Some("Long Name"));
    assert_eq!(d.publisher.as_deref(), Some("Maker"));
}

#[test]
fn ctr_text_is_trimmed_and_nul_free() {
    let info = ctr_with_titles(vec![ctr_title(
        "English",
        " Game\0 Name\n\n",
        "",
        "Pub\0lisher\r\n  Co ",
    )]);

    let d = info.display();

    assert_eq!(d.title.as_deref(), Some("Game Name"));
    assert_eq!(d.publisher.as_deref(), Some("Publisher Co"));
}

#[test]
fn ctr_icon_is_the_large_icon_not_small_icon() {
    let info = InfoResult::Ctr(CtrInfo {
        icon: Some(image(48, 48)),
        small_icon: Some(image(24, 24)),
        ..Default::default()
    });

    let d = info.display();

    assert_eq!(size(&d.icon), Some((48, 48)));
}

#[test]
fn dsiware_cia_takes_title_publisher_and_icon_from_its_srl_banner() {
    let info = InfoResult::Ctr(CtrInfo {
        maker_name: Some("Maker".to_string()),
        srl_banner: Some(ntr_banner("DSi Game\nPublisher Co")),
        ..Default::default()
    });

    let d = info.display();

    assert_eq!(d.title.as_deref(), Some("DSi Game"));
    assert_eq!(d.publisher.as_deref(), Some("Publisher Co"));
    assert_eq!(size(&d.icon), Some((32, 32)));
}

#[test]
fn dol_banner_english_names_and_collapsed_description() {
    let info = InfoResult::Dol(DolInfo {
        game_name: "GNAME".to_string(),
        maker_name: Some("Maker".to_string()),
        banner: Some(GcBannerInfo {
            format: "BNR2".to_string(),
            titles: vec![
                GcBannerTitleInfo {
                    language: "German".to_string(),
                    short_game_name: "Kurz".to_string(),
                    short_maker: "Kurz Maker".to_string(),
                    long_game_name: "Deutscher Titel".to_string(),
                    long_maker: "Deutscher Hersteller".to_string(),
                    description: "Deutsch".to_string(),
                },
                GcBannerTitleInfo {
                    language: "English".to_string(),
                    short_game_name: "Short".to_string(),
                    short_maker: "Short Maker".to_string(),
                    long_game_name: "Super  Test\n Game".to_string(),
                    long_maker: "Nintendo EAD".to_string(),
                    description: "A game\n\n about   jumping ".to_string(),
                },
            ],
        }),
        banner_image: Some(image(96, 32)),
        ..Default::default()
    });

    let d = info.display();

    assert_eq!(d.title.as_deref(), Some("Super Test Game"));
    assert_eq!(d.publisher.as_deref(), Some("Nintendo EAD"));
    assert_eq!(d.description.as_deref(), Some("A game about jumping"));
    assert_eq!(size(&d.icon), Some((96, 32)));
}

#[test]
fn dol_without_banner_falls_back_to_header_names() {
    let info = InfoResult::Dol(DolInfo {
        game_name: "Header Name".to_string(),
        maker_name: Some("Header Maker".to_string()),
        ..Default::default()
    });

    let d = info.display();

    assert_eq!(d.title.as_deref(), Some("Header Name"));
    assert_eq!(d.publisher.as_deref(), Some("Header Maker"));
    assert!(d.description.is_none());
    assert!(d.icon.is_none());
}

#[test]
fn rvl_title_uses_imet_name_and_banner_icon() {
    let info = InfoResult::Rvl(RvlInfo {
        game_name: "RVL FALLBACK".to_string(),
        maker_name: Some("Nintendo".to_string()),
        imet_names: Some(multi(&[(LanguageCode::English, "Wii Title")])),
        image: Some(image(128, 128)),
        ..Default::default()
    });

    let d = info.display();

    assert_eq!(d.title.as_deref(), Some("Wii Title"));
    assert_eq!(d.publisher.as_deref(), Some("Nintendo"));
    assert_eq!(size(&d.icon), Some((128, 128)));
}

#[test]
fn nx_english_first_picks_american_english_over_japanese() {
    let info = InfoResult::Nx(NxInfo {
        full: Some(NxFullInfo {
            control: Some(NxControl {
                titles: vec![
                    NxNacpTitle {
                        language: "Japanese".to_string(),
                        name: "ゲーム".to_string(),
                        publisher: "JP Publisher".to_string(),
                    },
                    NxNacpTitle {
                        language: "AmericanEnglish".to_string(),
                        name: "American Game".to_string(),
                        publisher: "US Publisher".to_string(),
                    },
                ],
                icon: Some(image(256, 256)),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    });

    let d = info.display();

    assert_eq!(d.title.as_deref(), Some("American Game"));
    assert_eq!(d.publisher.as_deref(), Some("US Publisher"));
    assert_eq!(size(&d.icon), Some((256, 256)));
}

#[test]
fn nup_picks_base_package_over_update_listed_first() {
    let info = InfoResult::Nup(NupInfo {
        packages: vec![
            NupPackageInfo {
                kind: "update".to_string(),
                name: Some("Update Name".to_string()),
                publisher: Some("Update Publisher".to_string()),
                ..Default::default()
            },
            NupPackageInfo {
                kind: "base".to_string(),
                name: Some("Base Name".to_string()),
                publisher: Some("Base Publisher".to_string()),
                ..Default::default()
            },
        ],
        icon: Some(image(128, 128)),
        ..Default::default()
    });

    let d = info.display();

    assert_eq!(d.title.as_deref(), Some("Base Name"));
    assert_eq!(d.publisher.as_deref(), Some("Base Publisher"));
    assert_eq!(size(&d.icon), Some((128, 128)));
}

#[test]
fn xbox_title_and_icon_fall_back_from_xbe_to_xex() {
    let fallback = xbox(
        Some(XbeInfo {
            title_name: "  \0 ".to_string(),
            ..Default::default()
        }),
        Some(xex(Some("XEX Title"), Some(image(64, 64)))),
    )
    .display();

    assert_eq!(fallback.title.as_deref(), Some("XEX Title"));
    assert_eq!(size(&fallback.icon), Some((64, 64)));

    let preferred = xbox(
        Some(XbeInfo {
            title_name: "XBE Title".to_string(),
            icon: Some(image(32, 32)),
            ..Default::default()
        }),
        Some(xex(Some("XEX Title"), Some(image(64, 64)))),
    )
    .display();

    assert_eq!(preferred.title.as_deref(), Some("XBE Title"));
    assert_eq!(size(&preferred.icon), Some((32, 32)));
}

#[test]
fn xenon_takes_title_and_icon_from_xex() {
    let info = InfoResult::Xenon(ZarInfo {
        file_count: 1,
        dir_count: 0,
        logical_size: 0,
        compressed_size: 0,
        block_count: 0,
        has_default_xex: true,
        xbe: None,
        xex: Some(xex(Some("Xenon Title"), Some(image(64, 64)))),
        root_entries: Vec::new(),
    });

    let d = info.display();

    assert_eq!(d.title.as_deref(), Some("Xenon Title"));
    assert_eq!(size(&d.icon), Some((64, 64)));
}

#[test]
fn xbox_folder_title_and_icon_fall_back_from_xbe_to_xex() {
    let folder = |xbe: Option<XbeInfo>| {
        InfoResult::XboxFolder(crate::info::XboxFolderInfo {
            platform: "Xbox".to_string(),
            total_file_bytes: 0,
            xbe,
            xex: Some(xex(Some("XEX Title"), Some(image(64, 64)))),
        })
        .display()
    };

    let preferred = folder(Some(XbeInfo {
        title_name: "XBE Title".to_string(),
        icon: Some(image(32, 32)),
        ..Default::default()
    }));
    assert_eq!(preferred.title.as_deref(), Some("XBE Title"));
    assert_eq!(size(&preferred.icon), Some((32, 32)));

    let fallback = folder(None);
    assert_eq!(fallback.title.as_deref(), Some("XEX Title"));
    assert_eq!(size(&fallback.icon), Some((64, 64)));
}

#[test]
fn god_takes_title_and_icon_from_the_header() {
    let info = InfoResult::God(crate::info::GodInfo {
        title_id: 0x4D53_07E6,
        media_id: 0x1122_3344,
        title_name: Some(" GoD  Title ".to_string()),
        icon: Some(image(64, 64)),
        physical_bytes: 0,
    });

    let d = info.display();

    assert_eq!(d.title.as_deref(), Some("GoD Title"));
    assert_eq!(size(&d.icon), Some((64, 64)));
    assert!(d.publisher.is_none());
}

#[test]
fn x1z_takes_title_publisher_and_icon_from_the_package() {
    let info = InfoResult::X1z(crate::info::X1zInfo {
        content: crate::info::X1zContent::Base,
        platform: "Xbox One".to_string(),
        display_name: Some(" Contoso  Racer ".to_string()),
        identity_name: Some("ContosoRacer".to_string()),
        publisher: Some("CN=Publisher".to_string()),
        version: "1.0.0.20".to_string(),
        package_full_name: None,
        title_id: None,
        scid: None,
        executable: None,
        file_count: None,
        total_file_bytes: None,
        icon: Some(image(100, 100)),
        container: None,
    });

    let d = info.display();

    assert_eq!(d.title.as_deref(), Some("Contoso Racer"));
    assert_eq!(d.publisher.as_deref(), Some("CN=Publisher"));
    assert_eq!(size(&d.icon), Some((100, 100)));
}

#[test]
fn nxar_takes_first_app_title_and_top_level_icon() {
    let info = InfoResult::Nxar(NxarInfo {
        apps: vec![NxarAppInfo {
            id: "0100000000010000".to_string(),
            platform: "Switch 1".to_string(),
            title: Some("NX Title".to_string()),
            publisher: Some("NX Publisher".to_string()),
            control: None,
        }],
        icon: Some(image(256, 256)),
        ..Default::default()
    });

    let d = info.display();

    assert_eq!(d.title.as_deref(), Some("NX Title"));
    assert_eq!(d.publisher.as_deref(), Some("NX Publisher"));
    assert_eq!(size(&d.icon), Some((256, 256)));
}

#[test]
fn chd_with_psp_content_takes_the_nested_disc_art() {
    let info = InfoResult::Chd(ChdInfo {
        content: Some(DiscContent::Psp(PspInfo {
            title: Some("PSP Disc".to_string()),
            icon: Some(image(144, 80)),
            background: Some(image(480, 272)),
            ..Default::default()
        })),
        ..Default::default()
    });

    let d = info.display();

    assert_eq!(d.title.as_deref(), Some("PSP Disc"));
    assert_eq!(size(&d.icon), Some((144, 80)));
    assert_eq!(size(&d.background), Some((480, 272)));
    assert!(d.publisher.is_none());
    assert!(d.description.is_none());
}

#[test]
fn cso_with_ps3_content_takes_icon_and_background() {
    let info = InfoResult::Cso(CsoInfo {
        content: Some(DiscContent::Ps3(Ps3Info {
            title: Some("PS3 Disc".to_string()),
            icon: Some(image(320, 176)),
            background: Some(image(1920, 1080)),
            ..Default::default()
        })),
        ..Default::default()
    });

    let d = info.display();

    assert_eq!(d.title.as_deref(), Some("PS3 Disc"));
    assert_eq!(size(&d.icon), Some((320, 176)));
    assert_eq!(size(&d.background), Some((1920, 1080)));
}

#[test]
fn chd_with_dreamcast_content_takes_the_header_title_and_maker() {
    let dreamcast =
        crate::sega::katana::parse(&crate::sega::katana::tests::cooked_sector()).expect("ip");
    let info = InfoResult::Chd(ChdInfo {
        content: Some(DiscContent::Retro(RetroDetails::Dreamcast(dreamcast))),
        ..Default::default()
    });

    let d = info.display();

    assert_eq!(d.title.as_deref(), Some("TEST GAME"));
    assert_eq!(d.publisher.as_deref(), Some("TEST PUBLISHER"));
}

#[test]
fn chd_with_psx_content_or_no_content_has_no_display_fields() {
    let psx = InfoResult::Chd(ChdInfo {
        content: Some(DiscContent::Psx(PsxInfo {
            console: "PS2".to_string(),
            ..Default::default()
        })),
        ..Default::default()
    });

    assert_empty(&psx.display());
    assert_empty(&InfoResult::Chd(ChdInfo::default()).display());
}

#[test]
fn pbp_background_is_the_pic1_image() {
    let info = InfoResult::Pbp(PbpInfo {
        physical_bytes: 0,
        version: 0x0001_0000,
        title: Some("PBP Title".to_string()),
        disc_id: None,
        disc_version: None,
        category: None,
        category_label: None,
        content_kind: None,
        psp_system_ver: None,
        parental_level: None,
        region: None,
        icon: Some(image(144, 80)),
        segments: Vec::new(),
        psar_kind: None,
        background: Some(image(480, 272)),
        discs: Vec::new(),
        extracted: false,
    });

    let d = info.display();

    assert_eq!(d.title.as_deref(), Some("PBP Title"));
    assert_eq!(size(&d.icon), Some((144, 80)));
    assert_eq!(size(&d.background), Some((480, 272)));
    assert!(d.publisher.is_none());
    assert!(d.description.is_none());
}

#[test]
fn ps3_background_is_the_pic1_image() {
    let info = InfoResult::Ps3(Ps3Info {
        title: Some("PS3 Title".to_string()),
        icon: Some(image(320, 176)),
        background: Some(image(1920, 1080)),
        ..Default::default()
    });

    let d = info.display();

    assert_eq!(size(&d.background), Some((1920, 1080)));
}

#[test]
fn wup_background_and_title_come_from_meta_and_image() {
    let info = InfoResult::Wup(WupInfo {
        image: Some(image(128, 128)),
        background: Some(image(1280, 720)),
        meta: Some(WupMetaInfo {
            long_names: multi(&[(LanguageCode::English, "Long Title")]),
            publishers: multi(&[(LanguageCode::English, "Nintendo")]),
            ..Default::default()
        }),
        ..Default::default()
    });

    let d = info.display();

    assert_eq!(d.title.as_deref(), Some("Long Title"));
    assert_eq!(d.publisher.as_deref(), Some("Nintendo"));
    assert_eq!(size(&d.icon), Some((128, 128)));
    assert_eq!(size(&d.background), Some((1280, 720)));
}

#[test]
fn retro_gba_takes_header_title_and_maker_name() {
    let info = InfoResult::Retro(RetroInfo {
        file_size: 1024,
        details: RetroDetails::Gba(AgbInfo {
            title: "GBA TITLE".to_string(),
            game_code: "AAAE".to_string(),
            region: None,
            maker_code: "01".to_string(),
            version: 0,
            header_checksum: 0,
            computed_header_checksum: 0,
            header_checksum_valid: true,
            logo_valid: true,
            save_type: None,
        }),
    });

    let d = info.display();

    assert_eq!(d.title.as_deref(), Some("GBA TITLE"));
    assert_eq!(d.publisher.as_deref(), Some("Nintendo"));
}

#[test]
fn retro_nes_has_no_display_fields() {
    let info = InfoResult::Retro(RetroInfo {
        file_size: 40976,
        details: RetroDetails::Nes(HvcInfo {
            nes2: false,
            prg_rom_bytes: 16384,
            chr_rom_bytes: 8192,
            mapper: 0,
            submapper: None,
            mirroring: "horizontal".to_string(),
            battery: false,
            trainer: false,
            four_screen: false,
            console_type: "NES/Famicom".to_string(),
            timing: "NTSC".to_string(),
            prg_ram_bytes: None,
            prg_nvram_bytes: None,
            chr_ram_bytes: None,
            chr_nvram_bytes: None,
        }),
    });

    assert_empty(&info.display());
}

#[tokio::test]
async fn runner_info_op_response_carries_the_display_title() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("EBOOT.PBP");
    std::fs::write(&path, eboot()).expect("write eboot");
    let request = json!({
        "operation": "info",
        "input": path.display().to_string(),
    })
    .to_string();

    let response = crate::runner::run_json(&request, CancelToken::new()).await;

    let value = serde_json::to_value(&response).unwrap();
    assert_eq!(value["ok"], true, "{value}");
    assert_eq!(value["data"]["kind"], "pbp", "{value}");
    assert_eq!(value["data"]["display"]["title"], "Display Test", "{value}");
}

#[test]
fn playlist_shows_its_first_readable_entry() {
    use crate::playlist::info::{PlaylistEntry, PlaylistInfo};

    let entry = |info: Option<InfoResult>| PlaylistEntry {
        path: "disc.iso".to_string(),
        error: info.is_none().then(|| "missing".to_string()),
        info: info.map(Box::new),
    };
    let psp = InfoResult::Psp(PspInfo {
        title: Some("Disc Title".to_string()),
        icon: Some(image(144, 80)),
        ..Default::default()
    });
    let info = InfoResult::Playlist(PlaylistInfo {
        entries: vec![entry(None), entry(Some(psp))],
        truncated: false,
    });

    let d = info.display();
    assert_eq!(d.title.as_deref(), Some("Disc Title"));
    assert_eq!(size(&d.icon), Some((144, 80)));
    assert_empty(
        &InfoResult::Playlist(PlaylistInfo {
            entries: vec![entry(None)],
            truncated: false,
        })
        .display(),
    );
}
