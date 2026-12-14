//! Extracted Xbox and Xbox 360 game folders, as `xbox extract` and
//! `xenon extract` write them: the title metadata of the root executable.

use std::fs::File;
use std::path::Path;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use super::xbox::XbeInfo;
use super::xbox::xbe::parse_xbe_at;
use super::xex::{XexInfo, read_xex_info_at};

/// Title metadata of an extracted Xbox or Xbox 360 game folder.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct XboxFolderInfo {
    /// `Xbox` for a folder with a root `default.xbe`, else `Xbox 360`.
    pub platform: String,
    /// Bytes of every file under the folder.
    pub total_file_bytes: u64,
    /// Original Xbox title metadata from a root `default.xbe`, when it parses.
    pub xbe: Option<XbeInfo>,
    /// Xbox 360 title metadata from a root `default.xex`, when it parses.
    pub xex: Option<XexInfo>,
}

/// Reads the root `default.xbe` and `default.xex` of the game folder `dir`,
/// matching their names in any case. A file that does not parse leaves its
/// field `None`.
///
/// # Errors
/// Fails when the folder holds neither file, or when a file or the folder
/// cannot be read.
pub fn read_info(dir: &Path) -> Result<XboxFolderInfo> {
    let (mut xbe_path, mut xex_path) = (None, None);
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        if name.eq_ignore_ascii_case("default.xbe") {
            xbe_path = Some(entry.path());
        } else if name.eq_ignore_ascii_case("default.xex") {
            xex_path = Some(entry.path());
        }
    }
    if xbe_path.is_none() && xex_path.is_none() {
        bail!("{} holds no root default.xbe or default.xex", dir.display());
    }
    let has_xbe = xbe_path.is_some();
    let xbe = match &xbe_path {
        Some(path) => parse_file(path, parse_xbe_at)?,
        None => None,
    };
    let xex = match &xex_path {
        Some(path) => parse_file(path, read_xex_info_at)?,
        None => None,
    };
    Ok(XboxFolderInfo {
        platform: if has_xbe { "Xbox" } else { "Xbox 360" }.to_string(),
        total_file_bytes: super::xbox::input_total_bytes(dir)?,
        xbe,
        xex,
    })
}

fn parse_file<T>(
    path: &Path,
    parse: impl FnOnce(&mut File, u64, u64) -> Option<T>,
) -> std::io::Result<Option<T>> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    Ok(parse(&mut file, 0, len))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::microsoft::xbox::xbe::tests::build_xbe;
    use crate::microsoft::xbox::{XisoCreateOptions, convert_to_xiso, extract_xiso};
    use crate::microsoft::xenon::{extract_zar, pack_zar};
    use crate::microsoft::xex::tests::build_plain_xex;
    use crate::util::{CancelToken, NoProgress};

    #[tokio::test(flavor = "multi_thread")]
    async fn xbox_extract_output_shows_the_isos_xbe_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("src");
        std::fs::create_dir(&source).unwrap();
        let title: Vec<u16> = "Folder Game".encode_utf16().collect();
        std::fs::write(source.join("default.xbe"), build_xbe(&title)).unwrap();
        std::fs::write(source.join("data.bin"), b"data").unwrap();
        let iso = dir.path().join("game.iso");
        convert_to_xiso(
            &source,
            &iso,
            XisoCreateOptions::default(),
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();
        let out = dir.path().join("out");
        extract_xiso(&iso, &out, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        let want = crate::microsoft::xbox::read_info(&iso).unwrap();
        let got = read_info(&out).unwrap();
        assert_eq!(got.platform, "Xbox");
        assert_eq!(got.total_file_bytes, want.total_file_bytes);
        let (want, got) = (want.xbe.unwrap(), got.xbe.expect("default.xbe parsed"));
        assert_eq!(got.title_name, "Folder Game");
        assert_eq!(got.title_name, want.title_name);
        assert_eq!(got.title_id_code, want.title_id_code);
        assert_eq!(got.region_names, want.region_names);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn xenon_extract_output_shows_the_isos_xex_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("src");
        std::fs::create_dir(&source).unwrap();
        let xex = build_plain_xex(0x4D53_07E6, 0x1122_3344);
        std::fs::write(source.join("default.xex"), xex).unwrap();
        let iso = dir.path().join("game.iso");
        convert_to_xiso(
            &source,
            &iso,
            XisoCreateOptions::default(),
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();
        let zar = dir.path().join("game.zar");
        pack_zar(&iso, &zar, &NoProgress, CancelToken::new())
            .await
            .unwrap();
        let out = dir.path().join("out");
        extract_zar(&zar, &out, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        let want = crate::microsoft::xbox::read_info(&iso)
            .unwrap()
            .xex
            .unwrap();
        let got = read_info(&out).unwrap();
        assert_eq!(got.platform, "Xbox 360");
        assert!(got.xbe.is_none());
        let got = got.xex.expect("default.xex parsed");
        assert_eq!(got.title_id_hex, "4D5307E6");
        assert_eq!(got.title_id_hex, want.title_id_hex);
        assert_eq!(got.media_id, want.media_id);
        assert_eq!(got.version, want.version);
        assert_eq!(got.region_names, want.region_names);
    }

    #[test]
    fn an_upper_case_default_xex_reads() {
        let dir = tempfile::tempdir().unwrap();
        let xex = build_plain_xex(0x4D53_07E6, 0x1122_3344);
        std::fs::write(dir.path().join("DEFAULT.XEX"), xex).unwrap();
        let info = read_info(dir.path()).unwrap();
        assert_eq!(info.platform, "Xbox 360");
        let xex = info.xex.expect("DEFAULT.XEX parsed");
        assert_eq!(xex.title_id_hex, "4D5307E6");
    }

    #[test]
    fn a_folder_without_either_executable_fails() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_info(dir.path()).is_err());
    }
}
