//! Sony disc and container formats: PS1/PS2, PSP and PS3 disc metadata, PSP
//! PBP/EBOOT containers, PS3 disc decryption, PS Vita VPK/PKG packages,
//! PS4/PS5 PKG inspection, and ZArchives of PS3, PS4 and PS5 games.
//!
//! One ISO9660 probe covers PS1, PS2, PSP, and PS3 disc metadata: PS1 and
//! PS2 identify themselves through `SYSTEM.CNF`, PSP through
//! `PSP_GAME/PARAM.SFO`, PS3 through `PS3_DISC.SFB`. The probe runs over
//! [`crate::util::iso9660::SectorSource`], so the same reader serves a
//! plain `.iso`, a `.cue`/`.bin` pair, and the discs carried inside CSO
//! and CHD containers. Missing or malformed metadata leaves fields `None`
//! rather than failing the read; only real I/O errors propagate. A
//! container whose disc is not PlayStation falls back to the Sega header
//! in its data track's first sector, then to its ISO9660 volume fields.

use std::io;
use std::path::Path;

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};

use crate::info::retro::RetroDetails;
use crate::util::iso9660::{
    DiscKind, IsoVolumeInfo, SectorSource, Volume, read_volume, read_volume_info,
};

pub(crate) mod disc_source;
pub mod ps3;
pub mod ps4;
pub mod ps5;
pub mod psp;
pub mod psx;
pub mod vita;

pub use ps3::info::Ps3Info;
pub use psp::disc::PspInfo;
pub use psx::PsxInfo;

/// A PlayStation-family, Sega, or other ISO9660 disc found inside a
/// container image.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub enum DiscContent {
    Psx(PsxInfo),
    Psp(PspInfo),
    Ps3(Ps3Info),
    /// A Saturn, Sega CD, or Dreamcast header.
    Retro(RetroDetails),
    /// The primary volume fields of any other ISO9660 disc.
    Volume(IsoVolumeInfo),
}

/// Reads PS1/PS2/PSP/PS3 metadata from a logical-sector source. `Ok(None)`
/// when the image holds no PlayStation-family disc.
pub fn read_disc_content<S: SectorSource>(src: &mut S) -> io::Result<Option<DiscContent>> {
    let Some(volume) = read_volume(src)? else {
        return Ok(None);
    };
    Ok(match volume.kind {
        DiscKind::Psp => Some(DiscContent::Psp(psp::disc::read(src, &volume)?)),
        DiscKind::Ps3 => Some(DiscContent::Ps3(
            ps3::info::read_ps3_info_from(src, volume.size_bytes())
                .map_err(io::Error::other)?
                .0,
        )),
        DiscKind::UnknownIso => None,
        _ => Some(DiscContent::Psx(psx::read(src, &volume)?)),
    })
}

/// Reads PS1/PS2 metadata from a plain ISO, or from the data track of a
/// `.cue` sheet.
///
/// # Errors
/// Returns an error if the image cannot be read, is not ISO9660, or holds
/// a disc that is not PS1 or PS2.
pub fn read_psx_info(path: &Path) -> Result<PsxInfo> {
    if is_cue(path) {
        let mut src = disc_source::CueSectors::open(path)?;
        let volume = psx_volume_of(&mut src, path)?;
        Ok(psx::read(&mut src, &volume)?)
    } else {
        let file = std::fs::File::open(path)?;
        let mut src = &file;
        let volume = psx_volume_of(&mut src, path)?;
        Ok(psx::read(&mut src, &volume)?)
    }
}

/// Reads PSP metadata from a plain ISO.
///
/// # Errors
/// Returns an error if the image cannot be read or is not ISO9660.
pub fn read_psp_info(path: &Path) -> Result<PspInfo> {
    let file = std::fs::File::open(path)?;
    let mut src = &file;
    let volume = volume_of(&mut src, path)?;
    Ok(psp::disc::read(&mut src, &volume)?)
}

/// Best-effort probe of the disc a CHD holds; `None` when it carries no
/// PlayStation-family, Sega, or ISO9660 disc or cannot be decoded. A PS3
/// disc is probed with the disc key `key` finds.
pub(crate) fn chd_disc_content(path: &Path, key: &ps3::Ps3KeySource) -> Option<DiscContent> {
    let mut src = disc_source::ChdSectors::open(path).ok()?;
    let mut content = probe_disc_content(&mut src);
    // Other tools write an encrypted ISO to CHD as it is, so the disc is
    // probed as an ISO is.
    if let Some(DiscContent::Ps3(ps3)) = &mut content {
        let mut sector0 = [0u8; ps3::SECTOR_SIZE];
        if src.read_sector(0, &mut sector0).is_ok()
            && let Ok((regions, _)) = ps3::parse_region_table(&sector0)
        {
            ps3.encrypted =
                ps3::info::probe_with_key(&mut src, &regions, key, ps3.title_id.as_deref());
        }
    }
    content
}

/// CSO/ZSO/DAX twin of [`chd_disc_content`].
pub(crate) fn cso_disc_content(path: &Path) -> Option<DiscContent> {
    let mut src = disc_source::CsoSectors::open(path).ok()?;
    probe_disc_content(&mut src)
}

/// PlayStation metadata first, else the Sega header in the first sector,
/// else the ISO9660 volume fields.
fn probe_disc_content<S: SectorSource>(src: &mut S) -> Option<DiscContent> {
    if let Some(content) = read_disc_content(src).ok().flatten() {
        return Some(content);
    }
    let mut head = [0u8; 2048];
    if src.read_sector(0, &mut head).is_ok()
        && let Ok(Some(details)) = crate::info::retro::sega_disc_details(&head)
    {
        return Some(DiscContent::Retro(details));
    }
    read_volume_info(src)
        .ok()
        .flatten()
        .map(DiscContent::Volume)
}

fn is_cue(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("cue"))
}

fn volume_of<S: SectorSource>(src: &mut S, path: &Path) -> Result<Volume> {
    read_volume(src)?.ok_or_else(|| anyhow!("{} is not an ISO9660 disc image", path.display()))
}

/// [`volume_of`] restricted to the two families [`PsxInfo`] describes, so
/// a PSP or unrecognized ISO9660 disc never comes back labelled as one.
fn psx_volume_of<S: SectorSource>(src: &mut S, path: &Path) -> Result<Volume> {
    let volume = volume_of(src, path)?;
    match volume.kind {
        DiscKind::Ps1 | DiscKind::Ps2Cd | DiscKind::Ps2Dvd => Ok(volume),
        other => Err(anyhow!(
            "{} is not a PS1 or PS2 disc image ({})",
            path.display(),
            other.label()
        )),
    }
}

#[cfg(test)]
mod tests {
    use crate::util::CancelToken;
    use std::path::PathBuf;

    use super::*;
    use crate::disc::cue::models::TrackType;
    use crate::util::iso9660::test_fixtures::{
        IsoSpec, SubDir, make_iso, make_iso_with_subdir, set_volume_id,
    };
    use crate::util::sfo::test_fixtures::{Val, build_sfo};

    const PS1_CNF: &[u8] = b"BOOT = cdrom:\\SLUS_000.01;1\r\nTCB = 4\r\n";
    const PS2_CNF: &[u8] = b"BOOT2 = cdrom0:\\SLUS_203.12;1\r\nVER = 1.01\r\nVMODE = NTSC\r\n";

    fn ps1_iso() -> Vec<u8> {
        make_iso(&IsoSpec {
            system_id: b"PLAYSTATION",
            volume_sectors: 250_000,
            root_entries: &[(b"SYSTEM.CNF;1", false)],
            file_content: PS1_CNF,
        })
    }

    fn ps2_iso() -> Vec<u8> {
        let mut iso = make_iso(&IsoSpec {
            system_id: b"PLAYSTATION",
            volume_sectors: 2_000_000,
            root_entries: &[(b"SYSTEM.CNF;1", false)],
            file_content: PS2_CNF,
        });
        set_volume_id(&mut iso, b"SLUS_203.12");
        iso
    }

    fn psp_iso() -> Vec<u8> {
        let sfo = build_sfo(&[
            ("CATEGORY", Val::Str("UG")),
            ("DISC_ID", Val::Str("ULUS10041")),
            ("DISC_VERSION", Val::Str("1.00")),
            ("PARENTAL_LEVEL", Val::U32(1)),
            ("PSP_SYSTEM_VER", Val::Str("3.71")),
            ("TITLE", Val::Str("Test UMD")),
        ]);
        make_iso_with_subdir(
            &IsoSpec {
                system_id: b"PSP GAME",
                volume_sectors: 800_000,
                root_entries: &[],
                file_content: &[],
            },
            &SubDir {
                name: b"PSP_GAME",
                files: &[
                    (b"PARAM.SFO;1", &sfo),
                    (b"ICON0.PNG;1", &png(144, 80)),
                    (b"PIC1.PNG;1", &png(480, 272)),
                ],
            },
        )
    }

    /// A PNG whose signature and IHDR are real; the rest is not read.
    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&[8, 6, 0, 0, 0]);
        out
    }

    fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, bytes).expect("write image");
        path
    }

    /// Wrap each 2048-byte sector of `iso` in a raw CD sector of
    /// `track_type`, the way a bin file carries a data track.
    fn wrap_sectors(iso: &[u8], track_type: TrackType) -> Vec<u8> {
        let block = track_type.block_size() as usize;
        let payload_start = match track_type {
            TrackType::Mode1_2352 => 16,
            TrackType::Mode2_2352 => 24,
            other => panic!("unsupported wrap mode {}", other.cue_string()),
        };
        let mut out = Vec::with_capacity(iso.len() / 2048 * block);
        for chunk in iso.chunks(2048) {
            let mut sector = vec![0u8; block];
            sector[1..12].fill(0xFF);
            sector[payload_start..payload_start + chunk.len()].copy_from_slice(chunk);
            out.extend_from_slice(&sector);
        }
        out
    }

    #[test]
    fn reads_ps1_iso_title_id() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = write(dir.path(), "game.iso", &ps1_iso());

        let info = read_psx_info(&path).expect("read ps1 info");
        assert_eq!(info.console, "PS1");
        assert_eq!(info.media, "CD");
        assert_eq!(info.title_id.as_deref(), Some("SLUS-00001"));
        assert_eq!(
            info.boot_executable.as_deref(),
            Some("cdrom:\\SLUS_000.01;1")
        );
        assert_eq!(info.version, None);
        assert_eq!(info.total_sectors, 250_000);
        assert_eq!(info.size_bytes, 250_000 * 2048);
    }

    #[test]
    fn reads_ps2_iso_version_and_volume_id() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = write(dir.path(), "game.iso", &ps2_iso());

        let info = read_psx_info(&path).expect("read ps2 info");
        assert_eq!(info.console, "PS2");
        assert_eq!(info.media, "DVD");
        assert_eq!(info.title_id.as_deref(), Some("SLUS-20312"));
        assert_eq!(info.version.as_deref(), Some("1.01"));
        assert_eq!(info.volume_id.as_deref(), Some("SLUS_203.12"));
        assert_eq!(info.total_sectors, 2_000_000);
    }

    #[test]
    fn reads_psp_iso_param_sfo_and_icon() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = write(dir.path(), "game.iso", &psp_iso());

        let info = read_psp_info(&path).expect("read psp info");
        assert_eq!(info.title.as_deref(), Some("Test UMD"));
        assert_eq!(info.title_id.as_deref(), Some("ULUS10041"));
        assert_eq!(info.version.as_deref(), Some("1.00"));
        assert_eq!(info.firmware.as_deref(), Some("3.71"));
        assert_eq!(info.category.as_deref(), Some("UG"));
        assert_eq!(info.content_kind, Some(crate::info::ContentKind::Game));
        assert_eq!(info.total_sectors, 800_000);
        let icon = info.icon.expect("icon0.png");
        assert_eq!((icon.width, icon.height), (144, 80));
        let background = info.background.expect("pic1.png");
        assert_eq!((background.width, background.height), (480, 272));
    }

    #[test]
    fn reads_ps2_disc_from_cue_and_bin() {
        let dir = tempfile::tempdir().expect("temp dir");
        write(
            dir.path(),
            "game.bin",
            &wrap_sectors(&ps2_iso(), TrackType::Mode2_2352),
        );
        let cue = write(
            dir.path(),
            "game.cue",
            b"FILE \"game.bin\" BINARY\r\n  TRACK 01 MODE2/2352\r\n    INDEX 01 00:00:00\r\n",
        );

        let info = read_psx_info(&cue).expect("read ps2 info from cue");
        assert_eq!(info.title_id.as_deref(), Some("SLUS-20312"));
        assert_eq!(info.version.as_deref(), Some("1.01"));
        // Logical disc bytes, not the 2352-byte-sector bin the cue points at.
        assert_eq!(info.size_bytes, 2_000_000 * 2048);
    }

    #[tokio::test]
    async fn reads_psp_disc_inside_a_cso() {
        use crate::cso::CsoCompressOptions;
        use crate::util::NoProgress;

        let dir = tempfile::tempdir().expect("temp dir");
        let iso = write(dir.path(), "game.iso", &psp_iso());
        let cso = dir.path().join("game.cso");
        crate::cso::compress_to_cso(
            &NoProgress,
            iso,
            cso.clone(),
            CsoCompressOptions::default(),
            CancelToken::new(),
        )
        .await
        .expect("compress to cso");

        let info = crate::cso::info::read_info(&cso).expect("read cso info");
        match info.content.expect("cso content") {
            DiscContent::Psp(psp) => {
                assert_eq!(psp.title_id.as_deref(), Some("ULUS10041"));
                assert_eq!(psp.title.as_deref(), Some("Test UMD"));
            }
            other => panic!("expected PSP content, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn reads_ps2_dvd_and_ps1_cd_inside_a_chd() {
        use crate::disc::chd::{ChdOptions, convert_disc_to_chd};
        use crate::util::NoProgress;

        let dir = tempfile::tempdir().expect("temp dir");
        for (name, iso, want) in [
            ("ps2", ps2_iso(), "SLUS-20312"),
            ("ps1", ps1_iso(), "SLUS-00001"),
        ] {
            let sub = dir.path().join(name);
            std::fs::create_dir(&sub).expect("create dir");
            let iso_path = write(&sub, "game.iso", &iso);
            let chd = sub.join("game.chd");
            convert_disc_to_chd(
                &NoProgress,
                iso_path,
                chd.clone(),
                None,
                ChdOptions::default(),
                CancelToken::new(),
            )
            .await
            .expect("convert to chd");

            let info = crate::disc::chd::info::read_info(&chd).expect("read chd info");
            match info.content.expect("chd content") {
                DiscContent::Psx(psx) => assert_eq!(psx.title_id.as_deref(), Some(want)),
                other => panic!("expected PSX content, got {other:?}"),
            }
        }
    }

    /// Title, product number and regions of a Sega disc header: what a
    /// container must show as its source does.
    fn sega_fields(details: &RetroDetails) -> (String, String, Vec<String>) {
        match details {
            RetroDetails::SegaSaturn(s) => {
                (s.title.clone(), s.product_number.clone(), s.regions.clone())
            }
            RetroDetails::SegaCd(s) => {
                (s.overseas_title.clone(), s.serial.clone(), s.region.clone())
            }
            RetroDetails::Dreamcast(d) => {
                (d.title.clone(), d.product_number.clone(), d.regions.clone())
            }
            other => panic!("expected a Sega disc, got {other:?}"),
        }
    }

    fn retro_content(content: Option<DiscContent>) -> RetroDetails {
        match content {
            Some(DiscContent::Retro(details)) => details,
            other => panic!("expected Sega content, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn reads_sega_discs_inside_a_chd_like_their_source() {
        use crate::disc::chd::{ChdOptions, convert_gdi_to_chd, convert_to_chd};
        use crate::util::NoProgress;

        let dir = tempfile::tempdir().expect("temp dir");
        for (name, sector) in [
            ("saturn", crate::sega::saturn::tests::cooked_sector()),
            ("segacd", crate::sega::mcd::tests::cooked_sector()),
        ] {
            let sub = dir.path().join(name);
            std::fs::create_dir(&sub).expect("create dir");
            let mut iso = sector;
            iso.resize(32 * 2048, 0);
            write(&sub, "game.bin", &wrap_sectors(&iso, TrackType::Mode1_2352));
            let cue = write(
                &sub,
                "game.cue",
                b"FILE \"game.bin\" BINARY\r\n  TRACK 01 MODE1/2352\r\n    INDEX 01 00:00:00\r\n",
            );
            let chd = sub.join("game.chd");
            convert_to_chd(
                &NoProgress,
                cue.clone(),
                chd.clone(),
                ChdOptions::default(),
                CancelToken::new(),
            )
            .await
            .expect("compress cue");

            let source = crate::info::retro::read_info(&cue).expect("read cue");
            let info = crate::disc::chd::info::read_info(&chd).expect("read chd info");
            assert_eq!(
                sega_fields(&retro_content(info.content)),
                sega_fields(&source.details),
                "{name}"
            );
        }

        let sub = dir.path().join("dreamcast");
        std::fs::create_dir(&sub).expect("create dir");
        let gdi = crate::sega::katana::tests::gd_rom_fixture(&sub);
        let chd = sub.join("game.chd");
        convert_gdi_to_chd(
            &NoProgress,
            gdi.clone(),
            chd.clone(),
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .expect("compress gdi");

        let source = crate::info::retro::read_info(&gdi).expect("read gdi");
        let content = retro_content(chd_disc_content(&chd, &Default::default()));
        assert_eq!(sega_fields(&content), sega_fields(&source.details));
    }

    #[tokio::test]
    async fn reads_a_saturn_disc_inside_a_cso_like_its_iso() {
        use crate::cso::CsoCompressOptions;
        use crate::util::NoProgress;

        let dir = tempfile::tempdir().expect("temp dir");
        let mut sector = crate::sega::saturn::tests::cooked_sector();
        sector.resize(32 * 2048, 0);
        for (name, iso) in [("saturn", sector), ("blank", vec![0u8; 32 * 2048])] {
            let iso_path = write(dir.path(), &format!("{name}.iso"), &iso);
            let cso = dir.path().join(format!("{name}.cso"));
            crate::cso::compress_to_cso(
                &NoProgress,
                iso_path.clone(),
                cso.clone(),
                CsoCompressOptions::default(),
                CancelToken::new(),
            )
            .await
            .expect("compress to cso");

            let content = crate::cso::info::read_info(&cso)
                .expect("read cso info")
                .content;
            if name == "blank" {
                assert!(content.is_none(), "{content:?}");
                continue;
            }
            let source = crate::info::retro::read_info(&iso_path).expect("read iso");
            let details = retro_content(content);
            assert_eq!(sega_fields(&details), sega_fields(&source.details));

            // The Sega header rides next to the `kind` tag in the JSON.
            let json = serde_json::to_value(DiscContent::Retro(details)).expect("serialize");
            assert_eq!(json["kind"], "retro");
            assert_eq!(json["system"], "sega_saturn");
            assert!(matches!(
                serde_json::from_value::<DiscContent>(json),
                Ok(DiscContent::Retro(RetroDetails::SegaSaturn(_)))
            ));
        }
    }

    #[tokio::test]
    async fn reads_ps3_disc_inside_a_chd() {
        use crate::disc::chd::{ChdOptions, convert_disc_to_chd};
        use crate::sony::ps3::fs::tests::{TINY_PNG, build_ps3_iso_with_icon};
        use crate::sony::ps3::region::SECTOR_SIZE;
        use crate::util::NoProgress;
        use crate::util::sfo::test_fixtures::{Val, build_sfo};

        let sfo = build_sfo(&[
            ("TITLE", Val::Str("Test Game")),
            ("TITLE_ID", Val::Str("BLUS30001")),
            ("VERSION", Val::Str("01.00")),
        ]);
        let mut iso = build_ps3_iso_with_icon(b"sfb-bytes", &sfo, TINY_PNG);
        let last = (iso.len() / SECTOR_SIZE) as u32 - 1;
        iso[0..4].copy_from_slice(&1u32.to_be_bytes());
        iso[0x0C..0x10].copy_from_slice(&last.to_be_bytes());

        let dir = tempfile::tempdir().expect("temp dir");
        let iso_path = write(dir.path(), "game.iso", &iso);
        let chd = dir.path().join("game.chd");
        convert_disc_to_chd(
            &NoProgress,
            iso_path,
            chd.clone(),
            None,
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .expect("convert to chd");

        match chd_disc_content(&chd, &Default::default()).expect("chd content") {
            DiscContent::Ps3(ps3) => {
                assert_eq!(ps3.title.as_deref(), Some("Test Game"));
                assert_eq!(ps3.title_id.as_deref(), Some("BLUS30001"));
                assert_eq!(ps3.region.as_deref(), Some("USA"));
                assert_eq!(ps3.version.as_deref(), Some("01.00"));
                assert!(ps3.icon.is_some());
                assert_eq!(ps3.encrypted, Some(false));
            }
            other => panic!("expected PS3 content, got {other:?}"),
        }
    }

    /// Writes `game.iso`, a decrypted image whose region table still marks a
    /// region encrypted, and its `game.chd` into `dir`. Returns the CHD.
    async fn write_plaintext_ps3_chd(dir: &Path) -> PathBuf {
        use crate::disc::chd::{ChdOptions, convert_disc_to_chd};
        use crate::sony::ps3::SECTOR_SIZE;
        use crate::sony::ps3::fs::tests::{EBOOT_LBA, LIC_LBA, build_ps3_game_iso};
        use crate::util::NoProgress;

        // Plaintext that reads as plaintext behind the file magics: decrypted
        // data the probe cannot tell from ciphertext keeps the verdict open
        // with a key too.
        let mut image = build_ps3_game_iso(None);
        for (lba, magic_len) in [(LIC_LBA, 8), (EBOOT_LBA, 4)] {
            let at = lba as usize * SECTOR_SIZE;
            image[at + magic_len..at + SECTOR_SIZE].fill(0);
        }
        let iso = write(dir, "game.iso", &image);
        let chd = dir.join("game.chd");
        convert_disc_to_chd(
            &NoProgress,
            iso,
            chd.clone(),
            None,
            ChdOptions::default(),
            CancelToken::new(),
        )
        .await
        .expect("convert to chd");
        chd
    }

    fn ps3_chd_encrypted(info: crate::info::InfoResult) -> Option<bool> {
        match info {
            crate::info::InfoResult::Chd(chd) => match chd.content {
                Some(DiscContent::Ps3(ps3)) => ps3.encrypted,
                other => panic!("expected PS3 content, got {other:?}"),
            },
            other => panic!("expected a CHD, got {other:?}"),
        }
    }

    /// Without a key both the ISO and its CHD keep the verdict open, since
    /// another tool may have written an encrypted ISO to CHD. The disc key
    /// beside the CHD proves the marked regions hold plaintext.
    #[tokio::test]
    async fn a_ps3_chd_reads_as_decrypted_only_with_its_disc_key() {
        use crate::sony::ps3::{Ps3KeySource, read_ps3_info};

        let dir = tempfile::tempdir().expect("temp dir");
        let chd = write_plaintext_ps3_chd(dir.path()).await;
        let iso = chd.with_extension("iso");
        let key = Ps3KeySource {
            basis: iso.clone(),
            ..Default::default()
        };
        let iso_info = read_ps3_info(&iso, &key).expect("read iso");
        assert!(iso_info.encrypted_sectors > 0);
        assert_eq!(iso_info.encrypted, None);

        let key = Ps3KeySource::new(&chd, &chd, None);
        let encrypted = || match chd_disc_content(&chd, &key).expect("chd content") {
            DiscContent::Ps3(ps3) => ps3.encrypted,
            other => panic!("expected PS3 content, got {other:?}"),
        };
        assert_eq!(encrypted(), None);

        std::fs::write(chd.with_extension("dkey"), "24".repeat(16)).expect("write dkey");
        assert_eq!(encrypted(), Some(false));
    }

    #[tokio::test]
    async fn info_reads_a_ps3_chd_with_the_key_option() {
        let dir = tempfile::tempdir().expect("temp dir");
        let chd = write_plaintext_ps3_chd(dir.path()).await;
        let key = write(dir.path(), "other.dkey", "24".repeat(16).as_bytes());
        let read = |key: Option<PathBuf>| {
            let opts = crate::info::InfoOptions {
                key,
                ..Default::default()
            };
            ps3_chd_encrypted(crate::info::read_info(&chd, &opts).expect("read chd"))
        };

        assert_eq!(read(None), None);
        assert_eq!(read(Some(key)), Some(false));
    }

    #[tokio::test]
    async fn a_ps3_chd_in_an_archive_finds_the_disc_key_beside_the_archive() {
        use crate::util::NoProgress;

        let dir = tempfile::tempdir().expect("temp dir");
        let source = dir.path().join("source");
        std::fs::create_dir(&source).expect("source dir");
        let chd = write_plaintext_ps3_chd(&source).await;
        let zip = dir.path().join("game.zip");
        crate::util::zip_write::write_zip(&chd, "game.chd", &zip, &NoProgress, &CancelToken::new())
            .expect("zip chd");
        std::fs::write(dir.path().join("game.dkey"), "24".repeat(16)).expect("write dkey");

        let info = crate::info::read_input_info(&zip, &Default::default(), &CancelToken::new())
            .expect("read zip");
        assert_eq!(ps3_chd_encrypted(info), Some(false));
    }
}
