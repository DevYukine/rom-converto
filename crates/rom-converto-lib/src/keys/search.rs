//! Folders searched for key files and the lookup of files inside them.

use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use crate::keys::KeysError;

/// Folder under the platform config directory that holds `config.toml` and
/// key files.
pub const CONFIG_SUBDIR: &str = "rom-converto";

/// Largest file a key search reads.
pub(crate) const MAX_FILE_LEN: u64 = 16 << 20;

/// Returns the folders to search for key files, in order: the input's folder
/// (a directory input itself, `.` for a bare file name), `exe_dir`, `cwd`
/// and `config_dir`. `None` entries are skipped and a folder that resolves
/// to one already listed is dropped.
pub fn search_dirs_from(
    input: Option<&Path>,
    exe_dir: Option<&Path>,
    cwd: Option<&Path>,
    config_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let input_dir = input.map(|input| {
        if input.is_dir() {
            input.to_path_buf()
        } else {
            match input.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
                _ => PathBuf::from("."),
            }
        }
    });
    let mut seen = Vec::new();
    let mut dirs = Vec::new();
    for dir in [
        input_dir,
        exe_dir.map(Path::to_path_buf),
        cwd.map(Path::to_path_buf),
        config_dir.map(Path::to_path_buf),
    ]
    .into_iter()
    .flatten()
    {
        let id = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if !seen.contains(&id) {
            seen.push(id);
            dirs.push(dir);
        }
    }
    dirs
}

/// Returns the folders to search for key files for `input`: its folder, the
/// executable's folder, the current directory and the rom-converto config
/// folder. See [`search_dirs_from`].
pub fn search_dirs(input: Option<&Path>) -> Vec<PathBuf> {
    // Unit tests must never pick up the developer's own key files.
    if cfg!(test) {
        return search_dirs_from(input, None, None, None);
    }
    let exe = std::env::current_exe().ok();
    let cwd = std::env::current_dir().ok();
    let config = dirs::config_dir().map(|dir| dir.join(CONFIG_SUBDIR));
    search_dirs_from(
        input,
        exe.as_deref().and_then(Path::parent),
        cwd.as_deref(),
        config.as_deref(),
    )
}

/// Returns every existing regular file `dir/name`, ordered by folder first,
/// then by the order of `names`.
pub fn find_files(dirs: &[PathBuf], names: &[&str]) -> Vec<PathBuf> {
    dirs.iter()
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .filter(|path| path.is_file())
        .collect()
}

/// Reads a key file whole, refusing files over the 16 MiB cap.
///
/// # Errors
///
/// [`KeysError::Missing`] when the file does not exist,
/// [`KeysError::TooLarge`] when it is over the cap and [`KeysError::Io`] on
/// any other read failure, including a path that is not a regular file.
pub(crate) fn read_capped(path: &Path) -> Result<Vec<u8>, KeysError> {
    let io = |source: std::io::Error| match source.kind() {
        ErrorKind::NotFound => KeysError::Missing(path.to_path_buf()),
        _ => KeysError::Io {
            path: path.to_path_buf(),
            source,
        },
    };
    let not_a_file = || {
        io(std::io::Error::new(
            ErrorKind::InvalidInput,
            "not a regular file",
        ))
    };
    // Checked before opening too: opening a FIFO or a device can block forever.
    if !fs::metadata(path).map_err(io)?.is_file() {
        return Err(not_a_file());
    }
    let file = File::open(path).map_err(io)?;
    if !file.metadata().map_err(io)?.is_file() {
        return Err(not_a_file());
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_LEN + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() as u64 > MAX_FILE_LEN {
        return Err(KeysError::TooLarge(path.to_path_buf()));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};
    use tempfile::tempdir;

    fn sub(root: &Path, name: &str) -> PathBuf {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn search_dirs_from_orders_input_exe_cwd_config() {
        let root = tempdir().unwrap();
        let input_dir = sub(root.path(), "input");
        let exe = sub(root.path(), "exe");
        let cwd = sub(root.path(), "cwd");
        let config = sub(root.path(), "config");
        let input = input_dir.join("game.iso");

        let dirs = search_dirs_from(Some(&input), Some(&exe), Some(&cwd), Some(&config));

        assert_eq!(dirs, vec![input_dir, exe, cwd, config]);
    }

    #[test]
    fn search_dirs_from_skips_none_entries() {
        let root = tempdir().unwrap();
        let exe = sub(root.path(), "exe");
        let config = sub(root.path(), "config");

        let dirs = search_dirs_from(None, Some(&exe), None, Some(&config));

        assert_eq!(dirs, vec![exe, config]);
        assert!(search_dirs_from(None, None, None, None).is_empty());
    }

    #[test]
    fn search_dirs_from_maps_empty_input_parent_to_current_dir() {
        let root = tempdir().unwrap();
        let exe = sub(root.path(), "exe");
        let cwd = sub(root.path(), "cwd");

        let dirs = search_dirs_from(Some(Path::new("game.iso")), Some(&exe), Some(&cwd), None);

        assert_eq!(dirs, vec![PathBuf::from("."), exe, cwd]);
    }

    #[test]
    fn search_dirs_from_uses_a_directory_input_itself() {
        let root = tempdir().unwrap();
        let input_dir = sub(root.path(), "games");
        let cwd = sub(root.path(), "cwd");

        let dirs = search_dirs_from(Some(&input_dir), None, Some(&cwd), None);

        assert_eq!(dirs, vec![input_dir, cwd]);
    }

    #[test]
    fn search_dirs_from_dedupes_keeping_first_position() {
        let root = tempdir().unwrap();
        let input_dir = sub(root.path(), "input");
        let shared = sub(root.path(), "shared");
        let config = sub(root.path(), "config");
        let input = input_dir.join("game.iso");

        let dirs = search_dirs_from(Some(&input), Some(&shared), Some(&shared), Some(&config));

        assert_eq!(dirs, vec![input_dir, shared, config]);
    }

    #[test]
    fn find_files_orders_by_folder_then_name() {
        let root = tempdir().unwrap();
        let first = sub(root.path(), "first");
        let second = sub(root.path(), "second");
        for path in [
            first.join("a.keys"),
            first.join("b.keys"),
            second.join("a.keys"),
        ] {
            fs::write(path, b"x").unwrap();
        }

        let found = find_files(&[first.clone(), second.clone()], &["b.keys", "a.keys"]);

        assert_eq!(
            found,
            vec![
                first.join("b.keys"),
                first.join("a.keys"),
                second.join("a.keys")
            ]
        );
    }

    #[test]
    fn find_files_skips_missing_files_and_directories() {
        let root = tempdir().unwrap();
        let first = sub(root.path(), "first");
        let second = sub(root.path(), "second");
        fs::write(first.join("a.keys"), b"x").unwrap();
        fs::create_dir(second.join("a.keys")).unwrap();

        let found = find_files(
            &[first.clone(), second, root.path().join("missing")],
            &["a.keys", "gone.keys"],
        );

        assert_eq!(found, vec![first.join("a.keys")]);
    }

    #[test]
    fn read_capped_rejects_files_over_16_mib_and_names_missing_ones() {
        let root = tempdir().unwrap();
        let at_cap = root.path().join("at_cap.keys");
        let over = root.path().join("over.keys");
        fs::File::create(&at_cap)
            .unwrap()
            .set_len(MAX_FILE_LEN)
            .unwrap();
        fs::File::create(&over)
            .unwrap()
            .set_len(MAX_FILE_LEN + 1)
            .unwrap();

        assert_eq!(read_capped(&at_cap).unwrap().len() as u64, MAX_FILE_LEN);
        assert!(matches!(read_capped(&over), Err(KeysError::TooLarge(_))));
        assert!(matches!(
            read_capped(&root.path().join("gone.keys")),
            Err(KeysError::Missing(_))
        ));
    }

    #[test]
    fn read_capped_refuses_a_directory() {
        let root = tempdir().unwrap();

        assert!(matches!(
            read_capped(root.path()),
            Err(KeysError::Io { .. })
        ));
    }
}
