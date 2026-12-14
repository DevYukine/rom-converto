//! `info` extractor for NUP containers (`.nup`).

use std::fs::File;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::{
    CODEC_ZSTD, NupKind, NupReader, TLV_DISPLAY_VERSION, TLV_ICON, TLV_LOCALIZED_TITLES, TLV_NACP,
    TLV_NPDM, TLV_PUBLISHER, TLV_TITLE_NAME, decode_localized,
};
use crate::info::Image;
use crate::nintendo::nx::info::NxControl;
use crate::nintendo::nx::models::npdm::Npdm;
use crate::nintendo::nx::pack::npdm_platform;
use crate::nintendo::nxar::info::{archive_control, icon_image};

/// Payload for [`crate::info::InfoResult::Nup`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct NupInfo {
    /// "Switch 1", "Switch 2" or "Unknown": Switch 2 when any base or update
    /// `main.npdm` shows it (a Switch 2 upgrade of a Switch 1 base
    /// included), else Switch 1 when any shows that.
    pub platform: String,
    pub file_size: u64,
    pub packages: Vec<NupPackageInfo>,
    /// Icon of the first package that has one.
    pub icon: Option<Image>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct NupPackageInfo {
    /// `base`, `update` or `addon`.
    pub kind: String,
    /// Program id as 16 hex digits; `None` for an add-on.
    pub program_id: Option<String>,
    /// Add-on id as 16 hex digits; `None` for a program.
    pub addon_id: Option<String>,
    pub version: u32,
    pub display_version: Option<String>,
    pub name: Option<String>,
    pub publisher: Option<String>,
    pub file_count: u64,
    pub logical_size: u64,
    pub raw_files: u64,
    pub zstd_files: u64,
    /// NACP fields, plus the localized titles of languages the NACP lacks.
    pub control: Option<NxControl>,
}

fn utf8(bytes: &[u8]) -> Option<String> {
    String::from_utf8(bytes.to_vec()).ok()
}

/// Reads the packages of the NUP container at `path`.
///
/// # Errors
///
/// Fails when the file cannot be opened or is not a valid NUP container.
pub fn read_info(path: &Path) -> Result<NupInfo> {
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let file_size = file.metadata()?.len();
    let reader = NupReader::open(file).context("not a valid NUP container")?;

    let mut packages = Vec::new();
    let mut metas = Vec::new();
    for (i, pkg) in reader.packages().iter().enumerate() {
        let meta = reader.meta(i)?;
        let tlv = |ty: u16| {
            meta.iter()
                .find(|(t, _)| *t == ty)
                .map(|(_, v)| v.as_slice())
        };
        let (mut file_count, mut logical_size, mut zstd_files) = (0u64, 0u64, 0u64);
        for (_, id) in reader.tree(i) {
            let Some(id) = id else { continue };
            let (size, codec, _) = reader.file_info(id);
            file_count += 1;
            // Saturating, as sizes are untrusted.
            logical_size = logical_size.saturating_add(size);
            zstd_files += u64::from(codec == CODEC_ZSTD);
        }
        let localized = tlv(TLV_LOCALIZED_TITLES)
            .and_then(|payload| decode_localized(payload).ok())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(tag, name)| Some((tag, utf8(&name)?)))
            .collect::<Vec<_>>();
        let control = tlv(TLV_NACP).and_then(|nacp| {
            archive_control(
                nacp,
                localized
                    .iter()
                    .map(|(tag, name)| (tag.as_str(), name.as_str())),
            )
        });
        let (program_id, addon_id) = match pkg.kind {
            NupKind::Addon => (None, Some(format!("{:016X}", pkg.title_id))),
            NupKind::Base | NupKind::Update => (Some(format!("{:016X}", pkg.title_id)), None),
        };
        packages.push(NupPackageInfo {
            kind: match pkg.kind {
                NupKind::Base => "base",
                NupKind::Update => "update",
                NupKind::Addon => "addon",
            }
            .to_string(),
            program_id,
            addon_id,
            version: pkg.version,
            display_version: tlv(TLV_DISPLAY_VERSION).and_then(utf8),
            name: tlv(TLV_TITLE_NAME).and_then(utf8),
            publisher: tlv(TLV_PUBLISHER).and_then(utf8),
            file_count,
            logical_size,
            raw_files: file_count - zstd_files,
            zstd_files,
            control,
        });
        metas.push(meta);
    }

    let find = |meta: &[(u16, Vec<u8>)], ty: u16| {
        meta.iter().find(|(t, _)| *t == ty).map(|(_, v)| v.clone())
    };
    let npdms: Vec<Npdm> = reader
        .packages()
        .iter()
        .zip(&metas)
        .filter(|(p, _)| p.kind != NupKind::Addon)
        .filter_map(|(_, meta)| Npdm::parse(&find(meta, TLV_NPDM)?).ok())
        .collect();
    let platform =
        npdm_platform(npdms.iter()).map_or_else(|| "Unknown".to_string(), |p| p.to_string());
    let icon = metas
        .iter()
        .find_map(|meta| find(meta, TLV_ICON))
        .and_then(icon_image);

    Ok(NupInfo {
        platform,
        file_size,
        packages,
        icon,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nintendo::nup::test_fixtures::{pkg, write};
    use crate::nintendo::nx::models::npdm::tests::npdm;
    use std::io::{Seek, Write};

    #[test]
    fn reads_packages_of_a_synthetic_nup() {
        let mut base = pkg(
            NupKind::Base,
            0x0100_0000_0000_1000,
            &[("exefs/main", b"main"), ("romfs/a.bin", &[7u8; 4096])],
        );
        base.spec.version = 0;
        base.spec.meta = vec![
            (TLV_NPDM, npdm(0x200, 0x0100_0000_0000_1000)),
            (TLV_TITLE_NAME, b"Game".to_vec()),
            (TLV_PUBLISHER, b"Pub".to_vec()),
            (TLV_DISPLAY_VERSION, b"1.0.0".to_vec()),
        ];
        let mut dlc = pkg(NupKind::Addon, 0x0100_0000_0000_1001, &[("romfs/d", b"d")]);
        dlc.spec.version = 3;
        let mut file = write(vec![base, dlc]);
        file.rewind().unwrap();
        let mut tmp = tempfile::NamedTempFile::new().unwrap();
        std::io::copy(&mut file, &mut tmp).unwrap();
        tmp.flush().unwrap();

        let info = read_info(tmp.path()).unwrap();
        assert_eq!(info.platform, "Switch 1");
        assert_eq!(info.file_size, std::fs::metadata(tmp.path()).unwrap().len());
        assert_eq!(info.packages.len(), 2);
        let base = &info.packages[0];
        assert_eq!(base.kind, "base");
        assert_eq!(base.program_id.as_deref(), Some("0100000000001000"));
        assert_eq!(base.name.as_deref(), Some("Game"));
        assert_eq!(base.publisher.as_deref(), Some("Pub"));
        assert_eq!(base.display_version.as_deref(), Some("1.0.0"));
        assert_eq!(base.file_count, 2);
        assert_eq!(base.logical_size, 4 + 4096);
        assert_eq!(base.raw_files + base.zstd_files, 2);
        let dlc = &info.packages[1];
        assert_eq!(dlc.kind, "addon");
        assert_eq!(dlc.addon_id.as_deref(), Some("0100000000001001"));
        assert_eq!(dlc.version, 3);
    }

    #[test]
    fn nacp_and_localized_titles_fill_the_control() {
        use crate::nintendo::nup::encode_localized;
        use crate::nintendo::nx::test_fixtures::titles;

        let mut base = pkg(NupKind::Base, 0x0100_0000_0000_1000, &[("romfs/a", b"a")]);
        base.spec.meta = vec![
            (TLV_NACP, titles::nacp("Game", "1.0.0")),
            (
                TLV_LOCALIZED_TITLES,
                encode_localized(&[
                    ("en-us".into(), b"Other".to_vec()),
                    ("fr".into(), b"Jeu".to_vec()),
                ])
                .unwrap(),
            ),
        ];
        let plain = pkg(NupKind::Update, 0x0100_0000_0000_1800, &[("romfs/b", b"b")]);
        let mut file = write(vec![base, plain]);
        file.rewind().unwrap();
        let mut tmp = tempfile::NamedTempFile::new().unwrap();
        std::io::copy(&mut file, &mut tmp).unwrap();
        tmp.flush().unwrap();

        let info = read_info(tmp.path()).unwrap();
        let control = info.packages[0].control.as_ref().expect("control");
        assert_eq!(control.display_version, "1.0.0");
        let titles: Vec<(&str, &str, &str)> = control
            .titles
            .iter()
            .map(|t| (t.language.as_str(), t.name.as_str(), t.publisher.as_str()))
            .collect();
        assert_eq!(
            titles,
            [
                ("AmericanEnglish", "Game", "Pub"),
                ("Japanese", "ゲーム", ""),
                ("French", "Jeu", ""),
            ]
        );
        assert!(info.packages[1].control.is_none());
    }

    #[tokio::test]
    async fn a_packed_nsp_keeps_the_control_its_source_shows() {
        use crate::nintendo::nx::pack::{PackFormat, pack_async, plan_pack};
        use crate::nintendo::nx::test_fixtures::{
            TEST_HEADER_KEY, TEST_KAK_APPLICATION_00, build_test_nsp, synthetic_keyset, titles,
        };
        use crate::util::{CancelToken, NoProgress};

        let dir = tempfile::tempdir().unwrap();
        let nsp = dir.path().join("game.nsp");
        std::fs::write(&nsp, build_test_nsp(&titles::base_title())).unwrap();
        let keys = dir.path().join("prod.keys");
        std::fs::write(
            &keys,
            format!(
                "header_key = {}\nkey_area_key_application_00 = {}\n",
                hex::encode(TEST_HEADER_KEY),
                hex::encode(TEST_KAK_APPLICATION_00)
            ),
        )
        .unwrap();
        let nup = dir.path().join("game.nup");
        let plan = plan_pack(
            std::slice::from_ref(&nsp),
            nup.clone(),
            PackFormat::Nup,
            crate::nintendo::nx::Platform::Switch1,
            Some(synthetic_keyset()),
        )
        .unwrap();
        pack_async(plan, 3, false, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        let source = crate::nintendo::nx::info::read_info(&nsp, Some(&keys), &[]).unwrap();
        let source = source.full.unwrap().control.unwrap();
        assert!(source.titles.len() > 1, "{:?}", source.titles);
        let packed = read_info(&nup).unwrap().packages[0]
            .control
            .clone()
            .unwrap();

        // The NUP keeps its icon beside the NACP, so only the NACP fields compare.
        let without_icon = NxControl {
            icon: None,
            icon_language: None,
            ..source
        };
        assert_eq!(
            serde_json::to_value(&packed).unwrap(),
            serde_json::to_value(&without_icon).unwrap()
        );
    }

    #[test]
    fn a_switch_2_upgrade_of_a_switch_1_base_reports_switch_2() {
        let mut base = pkg(NupKind::Base, 0x0100_AAAA_0001_0000, &[("romfs/a", b"a")]);
        base.spec.meta = vec![(TLV_NPDM, npdm(0x200, 0x0100_AAAA_0001_0000))];
        let mut upgrade = pkg(NupKind::Update, 0x0400_AAAA_0001_0000, &[("romfs/b", b"b")]);
        upgrade.spec.version = 1 << 16;
        upgrade.spec.meta = vec![(TLV_NPDM, npdm(0x300, 0x0400_AAAA_0001_0000))];
        let mut file = write(vec![base, upgrade]);
        file.rewind().unwrap();
        let mut tmp = tempfile::NamedTempFile::new().unwrap();
        std::io::copy(&mut file, &mut tmp).unwrap();
        tmp.flush().unwrap();

        assert_eq!(read_info(tmp.path()).unwrap().platform, "Switch 2");
    }

    #[test]
    fn rejects_a_file_that_is_not_a_nup() {
        let mut tmp = tempfile::NamedTempFile::new().unwrap();
        tmp.write_all(&[0; 256]).unwrap();
        assert!(read_info(tmp.path()).is_err());
    }
}
