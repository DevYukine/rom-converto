//! Trait abstracting "fetch a virtual-path file from this title".
//!
//! Loadiine on-disk, NUS on-disk, and Cemu `.wua` ZArchive inputs all
//! expose the same `meta/...` and `code/...` namespace; the info path
//! reads the same handful of files from each. This abstraction lets
//! the `read_loadiine` path stay source-agnostic so the WUA reader can
//! stream files straight from the ZArchive without first extracting
//! them to a tempdir.

use anyhow::{Result, anyhow};
use std::path::PathBuf;

use crate::nintendo::wup::wua::ZArchiveReader;

/// Largest file a [`MetaSource`] reads. The biggest real one,
/// `meta/bootTvTex.tga` (1280x720 BGRA), is about 3.7 MB.
pub(crate) const MAX_META_FILE_BYTES: u64 = 8 * 1024 * 1024;

/// Rejects a file whose declared `size` is over [`MAX_META_FILE_BYTES`],
/// so a crafted size fails before anything is allocated or read.
pub(crate) fn check_meta_file_size(virtual_path: &str, size: u64) -> Result<()> {
    if size > MAX_META_FILE_BYTES {
        return Err(anyhow!(
            "{virtual_path} is {size} bytes, over the {MAX_META_FILE_BYTES} byte metadata cap"
        ));
    }
    Ok(())
}

/// Fetches files by virtual `meta/...` / `code/...` path from a title,
/// independent of whether it is backed by a directory or a `.wua` archive.
pub trait MetaSource {
    /// Reads the file at `virtual_path`, or `Ok(None)` if it does not exist.
    fn read(&mut self, virtual_path: &str) -> Result<Option<Vec<u8>>>;
    /// Reports whether `virtual_path` exists, without returning its bytes.
    fn exists(&mut self, virtual_path: &str) -> Result<bool> {
        Ok(self.read(virtual_path)?.is_some())
    }
}

/// [`MetaSource`] backed by a plain directory on disk (loadiine layout).
pub struct DirSource {
    pub root: PathBuf,
}

impl DirSource {
    /// Builds a source rooted at `root`.
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }
}

impl MetaSource for DirSource {
    fn read(&mut self, virtual_path: &str) -> Result<Option<Vec<u8>>> {
        let path = self.root.join(virtual_path);
        if !path.is_file() {
            return Ok(None);
        }
        check_meta_file_size(virtual_path, std::fs::metadata(&path)?.len())?;
        Ok(Some(std::fs::read(&path)?))
    }

    fn exists(&mut self, virtual_path: &str) -> Result<bool> {
        Ok(self.root.join(virtual_path).is_file())
    }
}

/// [`MetaSource`] backed by one title directory inside a `.wua` archive.
pub struct WuaSource<'a> {
    pub reader: &'a mut ZArchiveReader,
    pub title_prefix: String,
}

impl<'a> WuaSource<'a> {
    /// Builds a source for `title_dir` inside `reader`, normalizing the
    /// prefix to always end with a trailing slash.
    pub fn new(reader: &'a mut ZArchiveReader, title_dir: &str) -> Self {
        let prefix = if title_dir.ends_with('/') {
            title_dir.to_string()
        } else {
            format!("{title_dir}/")
        };
        Self {
            reader,
            title_prefix: prefix,
        }
    }
}

impl<'a> MetaSource for WuaSource<'a> {
    fn read(&mut self, virtual_path: &str) -> Result<Option<Vec<u8>>> {
        let full = format!("{}{}", self.title_prefix, virtual_path);
        if !self.reader.has_file(&full) {
            return Ok(None);
        }
        let size = self
            .reader
            .file_size(&full)
            .map_err(|e| anyhow!("wua: read {}: {}", full, e))?;
        check_meta_file_size(virtual_path, size)?;
        self.reader
            .read_file(&full)
            .map(Some)
            .map_err(|e| anyhow!("wua: read {}: {}", full, e))
    }

    fn exists(&mut self, virtual_path: &str) -> Result<bool> {
        Ok(self
            .reader
            .has_file(&format!("{}{}", self.title_prefix, virtual_path)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zar::ZarWriter;
    use std::fs;

    #[test]
    fn dir_source_returns_none_for_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let mut src = DirSource::new(tmp.path().to_path_buf());
        assert!(src.read("meta/iconTex.tga").unwrap().is_none());
        assert!(!src.exists("meta/iconTex.tga").unwrap());
    }

    #[test]
    fn dir_source_reads_existing_file() {
        let tmp = tempfile::tempdir().unwrap();
        let meta_dir = tmp.path().join("meta");
        fs::create_dir_all(&meta_dir).unwrap();
        fs::write(meta_dir.join("meta.xml"), b"<app/>").unwrap();
        let mut src = DirSource::new(tmp.path().to_path_buf());
        assert!(src.exists("meta/meta.xml").unwrap());
        assert_eq!(src.read("meta/meta.xml").unwrap().unwrap(), b"<app/>");
    }

    #[test]
    fn dir_source_rejects_a_file_over_the_cap() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("meta")).unwrap();
        // Only the length is set, so the file stays sparse and cheap.
        fs::File::create(tmp.path().join("meta/bootTvTex.tga"))
            .unwrap()
            .set_len(MAX_META_FILE_BYTES + 1)
            .unwrap();
        let mut src = DirSource::new(tmp.path().to_path_buf());
        let err = src.read("meta/bootTvTex.tga").unwrap_err();
        assert!(err.to_string().contains("metadata cap"), "{err}");
    }

    #[test]
    fn wua_source_rejects_a_file_over_the_cap() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("title.wua");
        let mut writer = ZarWriter::new(fs::File::create(&path).unwrap(), 2).unwrap();
        writer.make_dir("t/meta", true).unwrap();
        writer.start_file("t/meta/bootTvTex.tga").unwrap();
        writer
            .append_data(&vec![0u8; MAX_META_FILE_BYTES as usize + 1])
            .unwrap();
        writer.finish().unwrap();

        let mut reader = ZArchiveReader::open(&path).unwrap();
        let mut src = WuaSource::new(&mut reader, "t");
        let err = src.read("meta/bootTvTex.tga").unwrap_err();
        assert!(err.to_string().contains("metadata cap"), "{err}");
    }
}
