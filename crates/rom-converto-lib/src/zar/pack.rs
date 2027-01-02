//! Pack a directory tree into a ZArchive (`.zar`). The tree lands at the
//! archive root exactly as it sits on disk, empty directories included.

use std::fs::FileType;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::util::worker_pool::parallelism;
use crate::util::{CancelToken, Cancelled};
use crate::zar::{ZarResult, ZarSummary, ZarWriter};

/// Read buffer used while streaming file payloads into the writer.
pub(crate) const COPY_BUF_SIZE: usize = 1 << 20;

/// Sum of every file's byte size under `root`, used as the progress total.
/// Links and special files count for nothing.
///
/// # Errors
/// Fails when the tree cannot be listed.
pub fn dir_bytes(root: &Path) -> std::io::Result<u64> {
    let mut total = 0u64;
    for (_, path, file_type) in walk_fs_dir(root)? {
        if file_type.is_file() {
            total += std::fs::metadata(&path)?.len();
        }
    }
    Ok(total)
}

/// Default output path for the archive of `folder`: `.zar` appended, so a
/// dot in its name (`Game v1.02`) cuts nothing off.
pub(crate) fn folder_zar_path(folder: &Path) -> PathBuf {
    // `.` and `..` name no folder until they are resolved.
    let folder = match folder.file_name() {
        Some(_) => folder.to_path_buf(),
        None => folder
            .canonicalize()
            .unwrap_or_else(|_| folder.to_path_buf()),
    };
    let mut name = folder.file_name().unwrap_or_default().to_os_string();
    name.push(".zar");
    folder.with_file_name(name)
}

/// Pack the directory tree rooted at `root` into `writer`. Archive paths
/// are forward-slash, relative to `root`.
///
/// # Errors
/// Fails when the tree cannot be read or holds a link or a special file, a
/// name does not fit the format, or the run is cancelled.
pub fn pack_dir<W: Write>(
    root: &Path,
    writer: W,
    bytes_done: &AtomicU64,
    cancel: &CancelToken,
) -> ZarResult<ZarSummary> {
    let entries = walk_fs_dir(root)?;
    // A link could pull in a file from outside the folder, and a pipe or
    // device never ends.
    if let Some((_, path, _)) = entries
        .iter()
        .find(|(_, _, file_type)| !file_type.is_dir() && !file_type.is_file())
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "{} is a link or a special file; only files and folders can be packed",
                path.display()
            ),
        )
        .into());
    }

    let mut zar = ZarWriter::new(writer, parallelism())?;
    let mut buf = vec![0u8; COPY_BUF_SIZE];
    for (rel, path, file_type) in &entries {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        if file_type.is_dir() {
            zar.make_dir(rel, true)?;
            continue;
        }
        zar.start_file(rel)?;
        let mut file = std::fs::File::open(path)?;
        loop {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            zar.append_data(&buf[..n])?;
            bytes_done.fetch_add(n as u64, Ordering::Relaxed);
        }
    }
    zar.finish()
}

/// Recursively lists `root`, returning `(archive-relative forward-slash
/// path, absolute path, type)` for every entry. Each directory is
/// listed before its children, so callers get parents-before-children
/// order for free.
pub(crate) fn walk_fs_dir(root: &Path) -> std::io::Result<Vec<(String, PathBuf, FileType)>> {
    let mut out = Vec::new();
    walk_fs_dir_into(root, root, &mut out)?;
    Ok(out)
}

fn walk_fs_dir_into(
    root: &Path,
    dir: &Path,
    out: &mut Vec<(String, PathBuf, FileType)>,
) -> std::io::Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let rel = path
            .strip_prefix(root)
            .expect("entry is always under root")
            .to_string_lossy()
            .replace('\\', "/");
        let file_type = entry.file_type()?;
        out.push((rel, path.clone(), file_type));
        if file_type.is_dir() {
            walk_fs_dir_into(root, &path, out)?;
        }
    }
    Ok(())
}
