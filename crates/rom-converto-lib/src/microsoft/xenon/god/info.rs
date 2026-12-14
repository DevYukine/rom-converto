//! Read the title fields of a Games on Demand install back from its `LIVE`,
//! `CON` or `PIRS` header file.

use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::CONTENT_DIR;
use super::error::{GodError, GodResult};
use super::header::{CONTENT_TYPE, TITLE_FIELD_SIZE, TITLE_OFFSETS};
use crate::info::Image;

/// Signing magics a header file starts with.
const MAGICS: [&[u8; 4]; 3] = [b"LIVE", b"CON ", b"PIRS"];

const CONTENT_TYPE_OFFSET: usize = 0x0344;
const MEDIA_ID_OFFSET: usize = 0x0354;
const TITLE_ID_OFFSET: usize = 0x0360;

/// `(size field, image)` offsets of the thumbnail, then the title
/// thumbnail; each image field holds at most [`THUMBNAIL_FIELD_SIZE`] bytes.
const THUMBNAILS: [(usize, usize); 2] = [(0x1712, 0x171A), (0x1716, 0x571A)];
const THUMBNAIL_FIELD_SIZE: usize = 0x4000;

/// Header bytes read: everything up to the end of the title thumbnail.
const READ_LEN: usize = 0x571A + THUMBNAIL_FIELD_SIZE;

/// Title fields of a Games on Demand install.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct GodInfo {
    pub title_id: u32,
    pub media_id: u32,
    pub title_name: Option<String>,
    /// The header's PNG thumbnail, else its title thumbnail.
    pub icon: Option<Image>,
    /// The header file plus the part files beside it.
    pub physical_bytes: u64,
}

/// True when `path` is a file that starts with a Games on Demand header.
/// Any read failure counts as no.
pub fn is_god_header(path: &Path) -> bool {
    let mut head = [0u8; CONTENT_TYPE_OFFSET + 4];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut head))
        .is_ok_and(|()| is_god(&head))
}

/// True when `content` is a folder, not a link, that holds a regular file
/// starting with a Games on Demand header. Other entries are never opened,
/// so a FIFO there cannot block the probe.
pub fn holds_god_header(content: &Path) -> bool {
    fs::symlink_metadata(content).is_ok_and(|meta| meta.is_dir())
        && fs::read_dir(content).is_ok_and(|entries| {
            entries.flatten().any(|entry| {
                entry.file_type().is_ok_and(|kind| kind.is_file()) && is_god_header(&entry.path())
            })
        })
}

/// A `LIVE`, `CON` or `PIRS` magic plus the Games on Demand content type,
/// so other packages (DLC, title updates, arcade titles) never read as one.
fn is_god(header: &[u8]) -> bool {
    MAGICS.iter().any(|magic| header.starts_with(*magic))
        && be_u32(header, CONTENT_TYPE_OFFSET) == CONTENT_TYPE
}

/// Reads a Games on Demand header file, or the first header (by name) of a
/// title folder, of its `00007000` content folder, or of the folder
/// `xenon convert` writes the title folder into.
///
/// # Errors
/// Returns [`GodError::NoHeader`] for a folder without a header and
/// [`GodError::NotAHeader`] for a file too short or not a Games on Demand
/// header.
/// Also errors when a file or folder cannot be read.
pub fn read_god_info(path: &Path) -> GodResult<GodInfo> {
    let header_path = if path.is_dir() {
        find_header(path)?
    } else {
        path.to_path_buf()
    };
    let mut file = File::open(&header_path)?;
    let mut header = vec![0u8; READ_LEN];
    match file.read_exact(&mut header) {
        Err(err) if err.kind() == ErrorKind::UnexpectedEof => {
            return Err(GodError::NotAHeader(header_path));
        }
        result => result?,
    }
    if !is_god(&header) {
        return Err(GodError::NotAHeader(header_path));
    }
    Ok(GodInfo {
        title_id: be_u32(&header, TITLE_ID_OFFSET),
        media_id: be_u32(&header, MEDIA_ID_OFFSET),
        title_name: TITLE_OFFSETS
            .iter()
            .find_map(|&at| utf16be(&header[at..at + TITLE_FIELD_SIZE])),
        icon: THUMBNAILS.iter().find_map(|&(size_at, at)| {
            let size = be_u32(&header, size_at) as usize;
            if size > THUMBNAIL_FIELD_SIZE {
                return None;
            }
            Image::from_png(header[at..at + size].to_vec())
        }),
        physical_bytes: file.metadata()?.len() + data_bytes(&data_dir(&header_path))?,
    })
}

fn be_u32(header: &[u8], at: usize) -> u32 {
    let mut bytes = [0u8; 4];
    bytes.copy_from_slice(&header[at..at + 4]);
    u32::from_be_bytes(bytes)
}

/// A NUL-terminated UTF-16BE string, `None` when empty.
fn utf16be(field: &[u8]) -> Option<String> {
    let units: Vec<u16> = field
        .as_chunks::<2>()
        .0
        .iter()
        .map(|unit| u16::from_be_bytes(*unit))
        .take_while(|&unit| unit != 0)
        .collect();
    let text = String::from_utf16_lossy(&units).trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// The part-file folder of a header: its name plus `.data`.
fn data_dir(header: &Path) -> PathBuf {
    let mut name = header.file_name().unwrap_or_default().to_os_string();
    name.push(".data");
    header.with_file_name(name)
}

/// The first file of the content folder that has a part-file folder beside
/// it. The content folder is `dir`, the one in `dir`, or the one in the
/// first title folder by name in `dir` that holds a header, as
/// `xenon convert` writes it.
fn find_header(dir: &Path) -> GodResult<PathBuf> {
    let content = if dir.file_name().is_some_and(|name| name == CONTENT_DIR) {
        dir.to_path_buf()
    } else if dir.join(CONTENT_DIR).is_dir() {
        dir.join(CONTENT_DIR)
    } else {
        let mut titles = Vec::new();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                titles.push(entry.path().join(CONTENT_DIR));
            }
        }
        titles.sort();
        titles
            .into_iter()
            .find(|content| holds_god_header(content))
            .unwrap_or_else(|| dir.join(CONTENT_DIR))
    };
    let mut files = Vec::new();
    for entry in fs::read_dir(&content)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            files.push(entry.path());
        }
    }
    files.sort();
    files
        .into_iter()
        .find(|file| data_dir(file).is_dir())
        .ok_or(GodError::NoHeader(content))
}

/// Total size of the regular files directly in `dir`, 0 when it is missing.
fn data_bytes(dir: &Path) -> std::io::Result<u64> {
    if !dir.is_dir() {
        return Ok(0);
    }
    let mut total = 0;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            total += entry.metadata()?.len();
        }
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::super::header::build_header;
    use super::super::layout::GodScan;
    use super::super::parts::PartsSummary;
    use super::super::xex::ExecutionId;
    use super::*;

    const TITLE_ID: u32 = 0x4541_08A7;
    const MEDIA_ID: u32 = 0x1122_3344;

    fn header(title: Option<&str>) -> Vec<u8> {
        let scan = GodScan {
            base: 0,
            data_size: 0x1000,
            block_count: 1,
            part_count: 1,
            title_name: None,
            execution: ExecutionId {
                media_id: MEDIA_ID,
                title_id: TITLE_ID,
                platform: 2,
                executable_type: 1,
                disc_number: 1,
                disc_count: 1,
            },
        };
        let parts = PartsSummary {
            mht_root: [0; 20],
            total_size: 0x2000,
        };
        build_header(&scan, &parts, title)
    }

    /// A PNG signature and IHDR chunk, all `Image::from_png` looks at.
    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&width.to_be_bytes());
        png.extend_from_slice(&height.to_be_bytes());
        png
    }

    fn put_thumbnail(header: &mut [u8], (size_at, at): (usize, usize), image: &[u8]) {
        header[size_at..size_at + 4].copy_from_slice(&(image.len() as u32).to_be_bytes());
        header[at..at + image.len()].copy_from_slice(image);
    }

    fn read(bytes: &[u8]) -> GodResult<GodInfo> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(format!("{MEDIA_ID:08X}"));
        std::fs::write(&path, bytes).unwrap();
        read_god_info(&path)
    }

    #[test]
    fn reads_the_fields_the_writer_stamps() {
        let bytes = header(Some("Test Title"));
        let info = read(&bytes).unwrap();
        assert_eq!(info.title_id, TITLE_ID);
        assert_eq!(info.media_id, MEDIA_ID);
        assert_eq!(info.title_name.as_deref(), Some("Test Title"));
        assert!(info.icon.is_none());
        assert_eq!(info.physical_bytes, bytes.len() as u64);
        assert!(read(&header(None)).unwrap().title_name.is_none());
    }

    #[test]
    fn the_thumbnail_wins_and_the_title_thumbnail_fills_in() {
        let mut bytes = header(None);
        put_thumbnail(&mut bytes, THUMBNAILS[1], &png(64, 64));
        let icon = read(&bytes).unwrap().icon.expect("title thumbnail");
        assert_eq!((icon.width, icon.height), (64, 64));

        put_thumbnail(&mut bytes, THUMBNAILS[0], &png(32, 32));
        let icon = read(&bytes).unwrap().icon.expect("thumbnail");
        assert_eq!((icon.width, icon.height), (32, 32));
    }

    #[test]
    fn an_oversized_thumbnail_size_is_ignored() {
        let mut bytes = header(None);
        put_thumbnail(&mut bytes, THUMBNAILS[0], &png(32, 32));
        let (size_at, _) = THUMBNAILS[0];
        bytes[size_at..size_at + 4].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(read(&bytes).unwrap().icon.is_none());
    }

    #[test]
    fn short_or_unmagicked_files_are_not_headers() {
        let bytes = header(None);
        assert!(matches!(
            read(&bytes[..READ_LEN - 1]),
            Err(GodError::NotAHeader(_))
        ));
        let mut bad = bytes.clone();
        bad[0..4].copy_from_slice(b"XEX2");
        assert!(matches!(read(&bad), Err(GodError::NotAHeader(_))));
        for magic in MAGICS {
            let mut other = bytes.clone();
            other[0..4].copy_from_slice(magic);
            assert_eq!(read(&other).unwrap().title_id, TITLE_ID);
        }
    }

    #[test]
    fn only_the_games_on_demand_content_type_is_a_header() {
        let dir = tempfile::tempdir().unwrap();
        let god = dir.path().join("god");
        std::fs::write(&god, header(None)).unwrap();
        assert!(is_god_header(&god));

        // An arcade title in a LIVE package: same magic, other content type.
        let mut bytes = header(None);
        bytes[CONTENT_TYPE_OFFSET..CONTENT_TYPE_OFFSET + 4]
            .copy_from_slice(&0x000D_0000u32.to_be_bytes());
        let arcade = dir.path().join("arcade");
        std::fs::write(&arcade, &bytes).unwrap();
        assert!(!is_god_header(&arcade));
        assert!(matches!(
            read_god_info(&arcade),
            Err(GodError::NotAHeader(_))
        ));
    }

    #[test]
    fn the_first_title_folder_holding_a_header_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let stale = dir.path().join("0000STALE").join(CONTENT_DIR);
        std::fs::create_dir_all(stale.join("11223344.data")).unwrap();
        std::fs::write(stale.join("11223344"), b"stale").unwrap();
        let title = dir.path().join("4541089A").join(CONTENT_DIR);
        std::fs::create_dir_all(title.join("11223344.data")).unwrap();
        std::fs::write(title.join("11223344"), header(Some("Real"))).unwrap();
        assert!(!holds_god_header(&stale));
        assert!(holds_god_header(&title));
        let info = read_god_info(dir.path()).unwrap();
        assert_eq!(info.title_name.as_deref(), Some("Real"));
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_content_folder_holds_no_header() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        std::fs::write(real.join("11223344"), header(None)).unwrap();
        let link = dir.path().join(CONTENT_DIR);
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(holds_god_header(&real));
        assert!(!holds_god_header(&link));
    }

    #[test]
    fn a_folder_without_a_header_fails() {
        let dir = tempfile::tempdir().unwrap();
        let content = dir.path().join(CONTENT_DIR);
        std::fs::create_dir(&content).unwrap();
        std::fs::write(content.join("stray"), b"x").unwrap();
        assert!(matches!(
            read_god_info(dir.path()),
            Err(GodError::NoHeader(_))
        ));
    }
}
