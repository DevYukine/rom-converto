//! Restores the folder a `.x1z` container was packed from.
//!
//! A file is written to a scratch file beside its place and only gets its
//! name once its contents match the stored hash, so a failed run leaves no
//! wrong file behind.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;

use tempfile::TempPath;

use super::error::{X1zError, X1zResult, at};
use super::format::from_filetime;
use super::reader::Package;
use crate::runner::FileIdentity;
use crate::util::{CancelToken, is_safe_dirent_name, publish_temp, scratch_output_file};

/// A file that is being written. The handle comes first, so that it is closed
/// before the path is deleted: exFAT and FAT32 cannot delete an open file.
struct Scratch {
    file: File,
    path: TempPath,
}

impl Write for Scratch {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.file.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// Extracts every file and folder of `package` into `output_dir`.
pub(super) fn extract_blocking(
    package: &Package,
    output_dir: &Path,
    bytes_done: &AtomicU64,
    cancel: &CancelToken,
) -> X1zResult<()> {
    let tree = &package.tree;
    for &index in tree.folders.iter().chain(&tree.files) {
        let path = tree.path(index);
        if !path.split('/').all(is_safe_dirent_name) {
            return Err(X1zError::UnsafePath { path });
        }
    }
    let target = |index: u32| {
        let path: PathBuf = tree.path(index).split('/').collect();
        output_dir.join(path)
    };
    std::fs::create_dir_all(output_dir).map_err(|err| at(output_dir, err))?;
    for &folder in &tree.folders {
        let path = target(folder);
        std::fs::create_dir_all(&path).map_err(|err| at(&path, err))?;
    }

    let mut created = HashSet::new();
    package.read_files(
        bytes_done,
        cancel,
        |file| {
            // A fixed scratch name, because the longest allowed file name
            // leaves no room for a prefix and suffix.
            let path = target(file);
            let (file, path) = scratch_output_file(&path.with_file_name("x1z"))
                .map_err(|err| at(&path, err))?
                .into_parts();
            Ok(Scratch { file, path })
        },
        |file, scratch| {
            let path = target(file);
            // Two stored names can still be one file on this volume, which
            // may ignore case or Unicode normalization.
            let replaces = match identity(&path) {
                Ok(identity) if created.contains(&identity) => {
                    return Err(X1zError::OutputCollision {
                        path: tree.path(file),
                    });
                }
                Ok(_) => true,
                Err(err) if err.kind() == io::ErrorKind::NotFound => false,
                Err(err) => return Err(at(&path, err)),
            };
            if let Some(mtime) = from_filetime(tree.nodes[file as usize].mtime) {
                // Not every volume can store every time.
                let _ = scratch.file.set_modified(mtime);
            }
            drop(scratch.file);
            publish_temp(scratch.path, &path, replaces).map_err(|err| at(&path, err))?;
            created.insert(identity(&path).map_err(|err| at(&path, err))?);
            Ok(())
        },
    )
}

/// The identity of a file on disk. macOS can give every empty file of a FAT
/// volume the same inode number, so there those are told apart by their path,
/// which it resolves to the spelling on disk.
fn identity(path: &Path) -> io::Result<FileIdentity> {
    if cfg!(target_os = "macos") && std::fs::metadata(path)?.len() == 0 {
        return std::fs::canonicalize(path).map(FileIdentity::Path);
    }
    FileIdentity::probe(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::microsoft::x1z::test_fixtures::{
        Parts, base_dump, dlc_dump, extract_bytes, packed, tree_of,
    };
    use crate::util::Cancelled;

    #[test]
    fn a_packed_dump_extracts_to_the_same_tree() {
        let dir = tempfile::tempdir().unwrap();
        for dump in [base_dump(dir.path()), dlc_dump(dir.path())] {
            let out = tempfile::tempdir().unwrap();
            extract_bytes(&packed(&dump).unwrap(), out.path()).unwrap();
            assert!(tree_of(out.path()) == tree_of(&dump));

            let modified = |root: &Path| {
                let file = root.join("Mount/AppxManifest.xml");
                std::fs::metadata(file).unwrap().modified().unwrap()
            };
            let difference = modified(&dump)
                .duration_since(modified(out.path()))
                .unwrap_or_else(|err| err.duration());
            assert!(difference < std::time::Duration::from_secs(3));
        }
    }

    #[test]
    fn raw_and_lz4_data_extracts() {
        let out = tempfile::tempdir().unwrap();
        extract_bytes(&Parts::sample().build(), out.path()).unwrap();
        let mut found = tree_of(out.path());
        assert_eq!(found.remove("d"), Some(None));
        let expected = Parts::sample_files()
            .into_iter()
            .map(|(name, data)| (name.to_string(), Some(data)))
            .collect();
        assert!(found == expected);
    }

    #[test]
    fn damaged_data_leaves_no_wrong_file() {
        let good = Parts::sample();
        for (damaged, name) in [
            (good.blocks[0].offset, "a.bin"),
            (good.blocks[1].offset, "a.bin"),
            (good.extents[1].b + 4500, "b.bin"),
            (good.blocks[2].offset + 3, "c.bin"),
        ] {
            let mut container = good.build();
            container[damaged as usize] ^= 0x10;
            let out = tempfile::tempdir().unwrap();
            let err = extract_bytes(&container, out.path()).unwrap_err();
            assert!(
                matches!(&err, X1zError::DamagedFile { path, .. } if path == name),
                "{err}"
            );
            for (path, data) in tree_of(out.path()) {
                let Some(data) = data else { continue };
                assert_ne!(path, name);
                assert!(Parts::sample_files().contains(&(path.as_str(), data)));
            }
        }
    }

    #[test]
    fn contents_that_do_not_match_their_hash_are_not_published() {
        let mut parts = Parts::sample();
        parts.hashes[3][0] ^= 1;
        parts.hashes[5][0] ^= 1;
        let out = tempfile::tempdir().unwrap();
        let err = extract_bytes(&parts.build(), out.path()).unwrap_err();
        assert!(matches!(&err, X1zError::DamagedFile { path, .. } if path == "c.bin"));
        let names: Vec<_> = tree_of(out.path()).into_keys().collect();
        assert_eq!(names, ["a.bin", "b.bin", "d"]);
    }

    #[test]
    fn a_hostile_filetime_does_not_fail_the_extraction() {
        for mtime in [0, 1, u64::MAX] {
            let mut parts = Parts::sample();
            parts.nodes[1].mtime = mtime;
            let out = tempfile::tempdir().unwrap();
            extract_bytes(&parts.build(), out.path()).unwrap();
            assert!(out.path().join("a.bin").exists());
        }
    }

    #[test]
    fn files_from_before_the_run_are_replaced() {
        let out = tempfile::tempdir().unwrap();
        std::fs::write(out.path().join("a.bin"), b"old").unwrap();
        extract_bytes(&Parts::sample().build(), out.path()).unwrap();
        assert!(std::fs::read(out.path().join("a.bin")).unwrap() == Parts::sample_files()[0].1);
    }

    #[test]
    fn empty_files_extract_over_an_earlier_run() {
        let dir = tempfile::tempdir().unwrap();
        let dump = base_dump(dir.path());
        std::fs::write(dump.join("also empty.txt"), b"").unwrap();
        let container = packed(&dump).unwrap();
        let out = tempfile::tempdir().unwrap();
        for _ in 0..2 {
            extract_bytes(&container, out.path()).unwrap();
        }
        assert!(tree_of(out.path()) == tree_of(&dump));
    }

    #[test]
    fn two_names_for_one_file_on_the_volume_are_refused() {
        let (composed, decomposed) = ("\u{e9}.bin", "e\u{301}.bin");
        let mut parts = Parts::sample();
        parts.rename(1, "0.bin");
        parts.rename(2, decomposed);
        parts.rename(3, "g.bin");
        parts.rename(4, composed);
        // The last root entry becomes the second file.
        parts.nodes.truncate(5);
        parts.hashes.truncate(5);
        parts.nodes[4] = crate::microsoft::x1z::format::Node {
            name_off: parts.nodes[4].name_off,
            name_len: parts.nodes[4].name_len,
            ..parts.nodes[1].clone()
        };
        parts.hashes[4] = parts.hashes[1];

        let out = tempfile::tempdir().unwrap();
        std::fs::write(out.path().join(composed), b"probe").unwrap();
        let one_file = out.path().join(decomposed).exists();
        std::fs::remove_file(out.path().join(composed)).unwrap();
        let result = extract_bytes(&parts.build(), out.path());
        if one_file {
            assert!(matches!(result, Err(X1zError::OutputCollision { .. })));
            let kept = std::fs::read(out.path().join(decomposed)).unwrap();
            assert!(kept == Parts::sample_files()[1].1);
        } else {
            result.unwrap();
        }
    }

    #[test]
    fn a_cancelled_extraction_stops() {
        let package = Package::open(crate::microsoft::x1z::test_fixtures::file_of(
            &Parts::sample().build(),
        ))
        .unwrap();
        let cancel = CancelToken::new();
        cancel.cancel();
        let out = tempfile::tempdir().unwrap();
        let result = extract_blocking(&package, out.path(), &AtomicU64::new(0), &cancel);
        assert!(matches!(result, Err(X1zError::Cancelled(Cancelled))));
        assert!(tree_of(out.path()).values().all(Option::is_none));
    }
}
