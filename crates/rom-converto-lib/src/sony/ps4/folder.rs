//! PS4 title folders, the unpacked files of a game, an update or an add-on,
//! and the ZArchive of one. Every file and folder is packed as it is.

use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;

use super::cnt::{MAX_IMAGE_BYTES, MAX_SFO_BYTES};
use super::error::{Ps4Error, Ps4Result};
use super::pkg::{Ps4PkgInfo, Ps4Source, category_label, fill_metadata};

use crate::info::Image;
use crate::util::CancelToken;
use crate::util::fs::{file_len, read_capped};
use crate::util::sfo::Sfo;
use crate::zar::{ZarReader, ZarResult, dir_bytes, pack_dir};

const PARAM_SFO: &str = "sce_sys/param.sfo";

/// `CATEGORY` of a save, which is no title of its own.
const SAVE_DATA: &str = "sd";

/// Whether `sfo`, the `param.sfo` of a title folder, is a PS4 one. A PS Vita
/// title folder has the same layout and shares category codes, but states
/// Vita firmware versions or a Vita title ID.
pub(crate) fn is_ps4_sfo(sfo: &Sfo) -> bool {
    let title_id = sfo.get_str("TITLE_ID").unwrap_or_default();
    if title_id.starts_with("CUSA") || title_id.starts_with("PLAS") {
        return true;
    }
    let vita = sfo.get_str("PSP2_DISP_VER").is_some()
        || sfo.get_u32("PSP2_SYSTEM_VER").is_some()
        || title_id.starts_with("PCS");
    !vita && has_known_category(sfo)
}

fn has_known_category(sfo: &Sfo) -> bool {
    sfo.get_str("CATEGORY").and_then(category_label).is_some()
}

/// Whether `path` is a PS4 title folder: it holds the `sce_sys/param.sfo`
/// of a PS4 game, update or add-on.
pub fn is_title_folder(path: &Path) -> bool {
    title_sfo(|name, max| folder_file(path, name, max)).is_some()
}

/// Whether `path` is a ZArchive of a PS4 title folder.
pub fn is_title_zar(path: &Path) -> bool {
    open_zar(path)
        .is_ok_and(|mut zar| title_sfo(|name, max| zar_file(&mut zar, name, max)).is_some())
}

/// Reads the metadata of a PS4 title folder, or of a ZArchive of one.
///
/// # Errors
/// Returns [`Ps4Error::NotTitleFolder`] if `path` holds no PS4 title, and
/// an error if it cannot be read.
pub fn read_folder_info(path: &Path) -> Ps4Result<Ps4PkgInfo> {
    if path.is_dir() {
        let size = dir_bytes(path)?;
        read_metadata(path, Ps4Source::Folder, size, |name, max| {
            folder_file(path, name, max)
        })
    } else {
        let mut zar = open_zar(path)?;
        read_metadata(path, Ps4Source::Zar, file_len(path), |name, max| {
            zar_file(&mut zar, name, max)
        })
    }
}

fn read_metadata(
    path: &Path,
    source: Ps4Source,
    size: u64,
    mut read: impl FnMut(&str, u64) -> Option<Vec<u8>>,
) -> Ps4Result<Ps4PkgInfo> {
    let sfo = title_sfo(&mut read).ok_or_else(|| Ps4Error::NotTitleFolder(path.to_path_buf()))?;
    let mut info = Ps4PkgInfo {
        source,
        package_size: size,
        file_size: size,
        ..Default::default()
    };
    fill_metadata(&mut info, Some(&sfo));
    let mut image = |name| Image::from_png(read(name, MAX_IMAGE_BYTES)?);
    info.icon = image("sce_sys/icon0.png");
    info.background = image("sce_sys/pic1.png").or_else(|| image("sce_sys/pic0.png"));
    Ok(info)
}

/// The `param.sfo` of a PS4 title, read with `read`.
fn title_sfo(read: impl FnOnce(&str, u64) -> Option<Vec<u8>>) -> Option<Sfo> {
    let sfo = Sfo::parse(&read(PARAM_SFO, MAX_SFO_BYTES)?).ok()?;
    let is_title =
        is_ps4_sfo(&sfo) && has_known_category(&sfo) && sfo.get_str("CATEGORY") != Some(SAVE_DATA);
    is_title.then_some(sfo)
}

/// Reads the file `name` of a title folder when it is at most `max` bytes.
fn folder_file(root: &Path, name: &str, max: u64) -> Option<Vec<u8>> {
    read_capped(&root.join(name), max).ok().flatten()
}

fn open_zar(path: &Path) -> ZarResult<ZarReader<BufReader<File>>> {
    ZarReader::open(BufReader::new(File::open(path)?))
}

/// Reads the file `name` of an archive when it is at most `max` bytes.
fn zar_file(zar: &mut ZarReader<BufReader<File>>, name: &str, max: u64) -> Option<Vec<u8>> {
    let index = zar.lookup(name).ok()?;
    let entry = zar.entry(index).ok()?;
    if !entry.is_file() || entry.file_size() > max {
        return None;
    }
    let mut data = Vec::new();
    zar.read_file(index, &mut data).ok()?;
    Some(data)
}

/// An unpacked title.
pub(super) struct TitleFolder {
    root: PathBuf,
    total_bytes: u64,
}

impl TitleFolder {
    /// Checks that `root` is a title folder and sums up its files.
    ///
    /// # Errors
    /// Returns [`Ps4Error::NotTitleFolder`] if `sce_sys/param.sfo` is
    /// missing or not a PS4 one.
    pub fn open(root: &Path) -> Ps4Result<Self> {
        if !is_title_folder(root) {
            return Err(Ps4Error::NotTitleFolder(root.to_path_buf()));
        }
        Ok(Self {
            root: root.to_path_buf(),
            total_bytes: dir_bytes(root)?,
        })
    }

    /// Bytes [`TitleFolder::pack`] reads, the progress total.
    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    /// Packs everything into the open output file.
    ///
    /// # Errors
    /// Returns an error when a read or write fails.
    pub fn pack(self, output: File, bytes_done: &AtomicU64, cancel: &CancelToken) -> Ps4Result<()> {
        let writer = BufWriter::with_capacity(4 * 1024 * 1024, output);
        pack_dir(&self.root, writer, bytes_done, cancel)?;
        Ok(())
    }
}
