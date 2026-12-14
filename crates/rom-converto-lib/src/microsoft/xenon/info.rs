//! Read a ZArchive's tree summary without decoding any block payload.

use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::error::XenonResult;
use crate::microsoft::xbox::xbe::parse_xbe_at;
use crate::microsoft::xex::read_xex_info_at;
use crate::util::positional_reader::seek_target;
use crate::zar::{ZarReader, format::ZarError};

/// Summary of a ZArchive's tree contents and root `default.xex` or
/// `default.xbe` metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct ZarInfo {
    pub file_count: u64,
    pub dir_count: u64,
    pub logical_size: u64,
    pub compressed_size: u64,
    pub block_count: u64,
    pub has_default_xex: bool,
    /// Original Xbox title metadata from a root `default.xbe`, when present.
    pub xbe: Option<crate::microsoft::xbox::XbeInfo>,
    /// Xbox 360 title metadata from a root `default.xex`, when present.
    pub xex: Option<crate::microsoft::xex::XexInfo>,
    /// Entries at the archive's root, up to [`MAX_ROOT_ENTRIES`].
    #[serde(default)]
    pub root_entries: Vec<ZarRootEntry>,
}

/// Cap on the number of root entries collected into [`ZarInfo::root_entries`].
const MAX_ROOT_ENTRIES: usize = 64;

/// One entry at a ZArchive's root.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct ZarRootEntry {
    pub name: String,
    pub size: u64,
    pub is_file: bool,
}

struct ZarFileRange<'a, R: Read + Seek> {
    reader: &'a mut ZarReader<R>,
    index: u32,
    size: u64,
    position: u64,
}

impl<R: Read + Seek> Read for ZarFileRange<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let len = (self.size.saturating_sub(self.position)).min(buf.len() as u64) as usize;
        if len == 0 {
            return Ok(0);
        }
        self.reader
            .read_file_range(self.index, self.position, len as u64, &mut &mut buf[..len])
            .map_err(|err: ZarError| io::Error::other(err.to_string()))?;
        self.position += len as u64;
        Ok(len)
    }
}

impl<R: Read + Seek> Seek for ZarFileRange<'_, R> {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.position = seek_target(self.position, self.size, from)?;
        Ok(self.position)
    }
}

/// Reads a ZArchive's file/directory counts and sizes, and decodes only
/// the root `default.xex` and `default.xbe` ranges needed for metadata.
///
/// # Errors
/// Returns an error if the archive's footer or structure is invalid.
pub fn read_info(path: &Path) -> XenonResult<ZarInfo> {
    let compressed_size = std::fs::metadata(path)?.len();
    let mut reader = ZarReader::open(BufReader::with_capacity(
        1 << 20,
        std::fs::File::open(path)?,
    ))?;

    let mut file_count = 0u64;
    let mut dir_count = 0u64;
    let mut logical_size = 0u64;
    let mut has_default_xex = false;
    let mut has_default_xbe = false;
    let mut root_entries = Vec::new();
    for entry in reader.entries()? {
        if entry.is_file {
            file_count += 1;
            logical_size += entry.size;
            if entry.path.eq_ignore_ascii_case("default.xex") {
                has_default_xex = true;
            }
            if entry.path.eq_ignore_ascii_case("default.xbe") {
                has_default_xbe = true;
            }
        } else {
            dir_count += 1;
        }
        if !entry.path.contains('/') && root_entries.len() < MAX_ROOT_ENTRIES {
            root_entries.push(ZarRootEntry {
                name: entry.path.clone(),
                size: entry.size,
                is_file: entry.is_file,
            });
        }
    }

    let xex = has_default_xex
        .then(|| {
            read_root_file(&mut reader, "default.xex", |r, size| {
                read_xex_info_at(r, 0, size)
            })
        })
        .flatten();
    let xbe = has_default_xbe
        .then(|| {
            read_root_file(&mut reader, "default.xbe", |r, size| {
                parse_xbe_at(r, 0, size)
            })
        })
        .flatten();

    Ok(ZarInfo {
        file_count,
        dir_count,
        logical_size,
        compressed_size,
        block_count: reader.block_count(),
        has_default_xex,
        xbe,
        xex,
        root_entries,
    })
}

/// Best effort: `parse` the root file `name` through a seekable range over
/// its contents. Any lookup, read, or parse failure yields `None`.
fn read_root_file<R: Read + Seek, T>(
    reader: &mut ZarReader<R>,
    name: &str,
    parse: impl FnOnce(&mut ZarFileRange<'_, R>, u64) -> Option<T>,
) -> Option<T> {
    let index = reader.lookup(name).ok()?;
    let size = reader.entry(index).ok()?.file_size();
    let mut range = ZarFileRange {
        reader,
        index,
        size,
        position: 0,
    };
    parse(&mut range, size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::microsoft::xbox::xbe::tests::build_xbe;
    use crate::microsoft::xbox::{XisoCreateOptions, convert_to_xiso};
    use crate::util::{CancelToken, NoProgress};
    use crate::zar::ZarWriter;

    #[test]
    fn reads_tree_summary_and_detects_root_default_xex() {
        let mut buf = Vec::new();
        let mut writer = ZarWriter::new(&mut buf, 1).unwrap();
        writer.start_file("default.xex").unwrap();
        writer.append_data(b"xex-bytes").unwrap();
        writer.make_dir("data", true).unwrap();
        writer.start_file("data/save.bin").unwrap();
        writer.append_data(b"save").unwrap();
        writer.finish().unwrap();

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.zar");
        std::fs::write(&path, &buf).unwrap();

        let info = read_info(&path).unwrap();
        assert_eq!(info.file_count, 2);
        assert_eq!(info.dir_count, 1);
        assert_eq!(
            info.logical_size,
            "xex-bytes".len() as u64 + "save".len() as u64
        );
        assert_eq!(info.compressed_size, buf.len() as u64);
        assert!(info.has_default_xex);
        // "xex-bytes" is not a valid XEX2, so the found-and-read plumbing
        // runs but the parse degrades to None.
        assert!(info.xex.is_none());
        assert!(
            info.root_entries
                .iter()
                .any(|e| e.name == "default.xex" && e.is_file)
        );
        assert!(
            info.root_entries
                .iter()
                .any(|e| e.name == "data" && !e.is_file)
        );
        assert_eq!(info.root_entries.len(), 2);
    }

    #[test]
    fn no_default_xex_yields_none_xex_and_valid_stats() {
        let mut buf = Vec::new();
        let mut writer = ZarWriter::new(&mut buf, 1).unwrap();
        writer.start_file("readme.txt").unwrap();
        writer.append_data(b"hi").unwrap();
        writer.finish().unwrap();

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.zar");
        std::fs::write(&path, &buf).unwrap();

        let info = read_info(&path).unwrap();
        assert_eq!(info.file_count, 1);
        assert!(!info.has_default_xex);
        assert!(info.xex.is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn zar_of_an_xbox_iso_shows_the_isos_xbe_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("src");
        std::fs::create_dir(&source).unwrap();
        let title: Vec<u16> = "Test Game".encode_utf16().collect();
        std::fs::write(source.join("default.xbe"), build_xbe(&title)).unwrap();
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
        super::super::pack_zar(&iso, &zar, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        let want = crate::microsoft::xbox::read_info(&iso)
            .unwrap()
            .xbe
            .unwrap();
        let got = read_info(&zar).unwrap().xbe.expect("default.xbe parsed");
        assert_eq!(want.title_name, "Test Game");
        assert_eq!(got.title_name, want.title_name);
        assert_eq!(got.title_id_code, want.title_id_code);
        assert!(!want.region_names.is_empty());
        assert_eq!(got.region_names, want.region_names);
    }
}
