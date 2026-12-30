//! PS4 title folders, the unpacked files of a game, an update or an add-on.
//! Every file and folder is packed as it is.

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;

use super::cnt::MAX_SFO_BYTES;
use super::error::{Ps4Error, Ps4Result};

use crate::util::CancelToken;
use crate::util::fs::file_len;
use crate::util::sfo::Sfo;
use crate::zar::{dir_bytes, pack_dir};

/// What a PS Vita title folder, which has the same layout, states in its
/// `param.sfo`.
const VITA_KEY: &str = "PSP2_DISP_VER";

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
        let sfo = root.join("sce_sys").join("param.sfo");
        let is_title = sfo.is_file()
            && file_len(&sfo) <= MAX_SFO_BYTES
            && Sfo::parse(&std::fs::read(&sfo)?).is_ok_and(|sfo| {
                sfo.get_str("CATEGORY").is_some() && sfo.get_str(VITA_KEY).is_none()
            });
        if !is_title {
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
