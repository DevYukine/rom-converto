//! Full NUP verification: every stored file is decoded and checked against
//! its size and SHA-256, and every failure is reported.

use std::collections::HashMap;
use std::io::Read;

use super::FileId;
use super::error::{NupError, NupResult};
use super::read::NupReader;
use crate::util::{CancelToken, Cancelled, ProgressReporter};

/// Outcome of [`NupReader::verify`].
#[derive(Debug, Clone, Default)]
pub struct NupVerifyReport {
    /// File records checked.
    pub files: u64,
    /// Decoded bytes checked.
    pub bytes: u64,
    /// Every file that failed, in file record order.
    pub failures: Vec<NupVerifyFailure>,
}

/// One file that failed verification.
#[derive(Debug, Clone)]
pub struct NupVerifyFailure {
    /// Index of the first package that lists the file, or `None` when no
    /// package tree reaches it.
    pub package: Option<usize>,
    /// Path relative to that package's root, or the bare file name.
    pub path: String,
    /// Why the file failed.
    pub error: String,
}

const CHUNK: usize = 1 << 20;

impl NupReader {
    /// Decodes and hashes every file, reading bytes shared by several
    /// files once, and reports the files that fail instead of stopping at
    /// the first.
    ///
    /// # Errors
    ///
    /// [`NupError::Cancelled`] when `cancel` fires.
    pub fn verify(
        &self,
        progress: &dyn ProgressReporter,
        cancel: &CancelToken,
    ) -> NupResult<NupVerifyReport> {
        let mut groups: Vec<Vec<u32>> = Vec::new();
        let mut index = HashMap::new();
        for (i, f) in self.files.iter().enumerate() {
            let key = (f.extent_offset, f.extent_size, f.codec, f.size, f.sha256);
            let group = *index.entry(key).or_insert_with(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
            groups[group].push(i as u32);
        }
        groups.sort_by_key(|g| self.files[g[0] as usize].extent_offset);
        let total = groups
            .iter()
            .map(|g| self.files[g[0] as usize].size)
            .fold(0u64, u64::saturating_add);
        progress.start(total, "Verifying NUP");

        let mut report = NupVerifyReport {
            files: self.files.len() as u64,
            ..NupVerifyReport::default()
        };
        let mut failed = Vec::new();
        let mut buf = vec![0u8; CHUNK];
        for group in &groups {
            match self.check_file(FileId(group[0]), &mut buf, progress, cancel) {
                Ok(bytes) => report.bytes += bytes,
                Err(err @ NupError::Cancelled(_)) => return Err(err),
                Err(err) => failed.extend(group.iter().map(|&id| (id, err.to_string()))),
            }
        }
        progress.finish();

        failed.sort_unstable_by_key(|(id, _)| *id);
        if !failed.is_empty() {
            let mut paths: Vec<Option<(usize, String)>> = vec![None; self.files.len()];
            for pkg in 0..self.packages().len() {
                for (node, id) in self.tree(pkg) {
                    if let Some(id) = id {
                        paths[id.0 as usize].get_or_insert((pkg, node.path));
                    }
                }
            }
            report.failures = failed
                .into_iter()
                .map(|(id, error)| {
                    let (package, path) = match paths[id as usize].take() {
                        Some((pkg, path)) => (Some(pkg), path),
                        None => (None, self.files[id as usize].name.to_string()),
                    };
                    NupVerifyFailure {
                        package,
                        path,
                        error,
                    }
                })
                .collect();
        }
        Ok(report)
    }

    fn check_file(
        &self,
        id: FileId,
        buf: &mut [u8],
        progress: &dyn ProgressReporter,
        cancel: &CancelToken,
    ) -> NupResult<u64> {
        let mut reader = self.open_file(id)?;
        let mut bytes = 0;
        loop {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            let n = reader.read(buf)?;
            if n == 0 {
                return Ok(bytes);
            }
            bytes += n as u64;
            progress.inc(n as u64);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nintendo::nup::NupKind;
    use crate::nintendo::nup::test_fixtures::{noise, patch, pkg, read_all, write};
    use crate::util::NoProgress;

    fn sample() -> std::fs::File {
        let shared = noise(70_000, 5);
        write(vec![
            pkg(
                NupKind::Base,
                1,
                &[("romfs/a", &shared), ("romfs/b", b"bee"), ("romfs/e", b"")],
            ),
            pkg(NupKind::Addon, 0x1001, &[("romfs/c", &shared)]),
        ])
    }

    #[test]
    fn clean_container_passes_and_reads_shared_bytes_once() {
        let reader = NupReader::open(sample()).unwrap();
        let report = reader.verify(&NoProgress, &CancelToken::new()).unwrap();
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        assert_eq!(report.files, 4);
        assert_eq!(report.bytes, 70_000 + 3);
    }

    #[test]
    fn reports_every_file_on_a_corrupt_extent() {
        let mut file = sample();
        let bytes = read_all(&mut file);
        let reader = NupReader::open(file.try_clone().unwrap()).unwrap();
        let at = reader.files[0].extent_offset + 100;
        patch(&mut file, at, &[!bytes[at as usize]]);
        let report = reader.verify(&NoProgress, &CancelToken::new()).unwrap();
        let failed: Vec<_> = report
            .failures
            .iter()
            .map(|f| (f.package, f.path.as_str()))
            .collect();
        assert_eq!(failed, [(Some(0), "romfs/a"), (Some(1), "romfs/c")]);
    }

    #[test]
    fn cancel_stops_with_the_marker() {
        let reader = NupReader::open(sample()).unwrap();
        let cancel = CancelToken::new();
        cancel.cancel();
        let err = reader.verify(&NoProgress, &cancel).unwrap_err();
        assert!(Cancelled::in_chain(&anyhow::Error::from(err)));
    }
}
