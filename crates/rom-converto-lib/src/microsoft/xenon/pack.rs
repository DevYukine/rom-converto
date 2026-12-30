//! Pack an Xbox 360 XDVDFS ISO, or an already-extracted game directory,
//! into a ZArchive (`.zar`). Content always lands at the archive root
//! (`default.xex` alongside the game's folders), matching what Xenia
//! expects to mount.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::microsoft::xdvdfs::{
    DirEntry, X360_PROBE_BASES, XdvdfsVolume, data_offset, walk_dir_tables,
};
use crate::util::CancelToken;
use crate::util::worker_pool::parallelism;
use crate::zar::{COPY_BUF_SIZE, ZarSummary, ZarWriter, dir_bytes, pack_dir};

use super::error::XenonResult;
use crate::util::Cancelled;

/// Outcome of a pack run: the writer's own summary plus whether the tree
/// contains a root-level `default.xex`.
pub struct XenonPackSummary {
    pub zar: ZarSummary,
    pub has_default_xex: bool,
}

/// True if `name` at the archive root is `default.xex`, ASCII
/// case-insensitive (Xenia's own check).
fn is_default_xex(name: &str) -> bool {
    name.eq_ignore_ascii_case("default.xex")
}

fn archive_path(parent: &[String], name: &str) -> String {
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{}/{name}", parent.join("/"))
    }
}

/// Sum of every file's byte size in `input`, used as the progress total.
/// Dispatches on whether `input` is a directory or an ISO file.
pub fn total_input_bytes(input: &Path) -> XenonResult<u64> {
    if input.is_dir() {
        Ok(dir_bytes(input)?)
    } else {
        let mut file = std::fs::File::open(input)?;
        let volume = XdvdfsVolume::probe(&mut file, &X360_PROBE_BASES)?;
        let mut total = 0u64;
        walk_dir_tables(&mut file, &volume, |_, entry| {
            if !entry.is_directory() {
                total += entry.size as u64;
            }
            Ok(())
        })?;
        Ok(total)
    }
}

/// Pack `input` (an ISO file or a directory) into the open output file.
pub fn pack_blocking(
    input: &Path,
    output: std::fs::File,
    bytes_done: Arc<AtomicU64>,
    cancel: &CancelToken,
) -> XenonResult<XenonPackSummary> {
    let writer = std::io::BufWriter::with_capacity(4 * 1024 * 1024, output);
    if input.is_dir() {
        pack_game_dir(input, writer, &bytes_done, cancel)
    } else {
        pack_iso(std::fs::File::open(input)?, writer, &bytes_done, cancel)
    }
}

/// Pack the XDVDFS filesystem found in `reader` into `writer`.
fn pack_iso<R: Read + Seek, W: Write>(
    mut reader: R,
    writer: W,
    bytes_done: &AtomicU64,
    cancel: &CancelToken,
) -> XenonResult<XenonPackSummary> {
    let volume = XdvdfsVolume::probe(&mut reader, &X360_PROBE_BASES)?;

    // Dirtabs are small; buffer the whole listing before touching file
    // payloads. `walk_dir_tables` visits a directory before any of its
    // children, so this order already puts parent dirs first.
    let mut listing: Vec<(Vec<String>, DirEntry)> = Vec::new();
    walk_dir_tables(&mut reader, &volume, |path, entry| {
        listing.push((path.to_vec(), entry.clone()));
        Ok(())
    })?;

    let has_default_xex = listing.iter().any(|(parent, entry)| {
        parent.is_empty() && !entry.is_directory() && is_default_xex(&entry.name_str())
    });

    let mut zar = ZarWriter::new(writer, parallelism())?;
    let mut buf = vec![0u8; COPY_BUF_SIZE];
    for (parent, entry) in &listing {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        let path = archive_path(parent, &entry.name_str());
        if entry.is_directory() {
            zar.make_dir(&path, true)?;
            continue;
        }
        zar.start_file(&path)?;
        reader.seek(SeekFrom::Start(data_offset(&volume, entry.start_sector)))?;
        let mut remaining = entry.size as u64;
        while remaining > 0 {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            let take = (buf.len() as u64).min(remaining) as usize;
            reader.read_exact(&mut buf[..take])?;
            zar.append_data(&buf[..take])?;
            bytes_done.fetch_add(take as u64, Ordering::Relaxed);
            remaining -= take as u64;
        }
    }

    let summary = zar.finish()?;
    Ok(XenonPackSummary {
        zar: summary,
        has_default_xex,
    })
}

/// Pack the extracted game directory at `root` into `writer`.
fn pack_game_dir<W: Write>(
    root: &Path,
    writer: W,
    bytes_done: &AtomicU64,
    cancel: &CancelToken,
) -> XenonResult<XenonPackSummary> {
    let mut has_default_xex = false;
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        has_default_xex |=
            !entry.file_type()?.is_dir() && is_default_xex(&entry.file_name().to_string_lossy());
    }
    Ok(XenonPackSummary {
        zar: pack_dir(root, writer, bytes_done, cancel)?,
        has_default_xex,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::microsoft::xenon::test_fixtures::build_x360_iso;
    use crate::zar::ZarReader;
    use std::io::Cursor;

    #[test]
    fn iso_pack_round_trips_through_the_zar_reader() {
        let (disk, files) = build_x360_iso();
        let mut buf = Vec::new();
        let bytes_done = AtomicU64::new(0);
        let cancel = CancelToken::new();
        let summary = pack_iso(disk, std::io::Cursor::new(&mut buf), &bytes_done, &cancel).unwrap();
        assert!(summary.has_default_xex);

        let mut reader = ZarReader::open(Cursor::new(buf)).unwrap();
        reader.verify_integrity(&CancelToken::new()).unwrap();
        for (path, data) in &files {
            let index = reader.lookup(path).unwrap();
            let mut out = Vec::new();
            reader.read_file(index, &mut out).unwrap();
            assert_eq!(&out, data, "contents differ for {path}");
        }
        assert!(bytes_done.load(Ordering::Relaxed) > 0);
    }

    #[test]
    fn dir_pack_puts_content_at_the_archive_root() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("default.xex"), b"xex-bytes").unwrap();
        std::fs::create_dir(dir.path().join("data")).unwrap();
        std::fs::write(dir.path().join("data/save.bin"), b"save-bytes").unwrap();

        let mut buf = Vec::new();
        let bytes_done = AtomicU64::new(0);
        let cancel = CancelToken::new();
        let summary =
            pack_game_dir(dir.path(), Cursor::new(&mut buf), &bytes_done, &cancel).unwrap();
        assert!(summary.has_default_xex);

        let reader = ZarReader::open(Cursor::new(buf)).unwrap();
        let root_entries: Vec<String> = reader
            .entries()
            .unwrap()
            .into_iter()
            .filter(|e| !e.path.contains('/'))
            .map(|e| e.path)
            .collect();
        assert!(root_entries.contains(&"default.xex".to_string()));
        assert!(root_entries.contains(&"data".to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn dir_pack_refuses_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("game");
        std::fs::create_dir(&game).unwrap();
        std::fs::write(game.join("default.xex"), b"xex-bytes").unwrap();
        std::fs::write(dir.path().join("private.txt"), b"secret").unwrap();
        std::os::unix::fs::symlink(dir.path().join("private.txt"), game.join("linked")).unwrap();

        let mut buf = Vec::new();
        let err = pack_game_dir(
            &game,
            Cursor::new(&mut buf),
            &AtomicU64::new(0),
            &CancelToken::new(),
        )
        .err()
        .unwrap();
        assert!(err.to_string().contains("linked"), "{err}");
        assert!(buf.is_empty());
    }

    #[test]
    fn missing_default_xex_is_reported_but_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("readme.txt"), b"no game here").unwrap();

        let mut buf = Vec::new();
        let bytes_done = AtomicU64::new(0);
        let cancel = CancelToken::new();
        let summary =
            pack_game_dir(dir.path(), Cursor::new(&mut buf), &bytes_done, &cancel).unwrap();
        assert!(!summary.has_default_xex);
    }
}
