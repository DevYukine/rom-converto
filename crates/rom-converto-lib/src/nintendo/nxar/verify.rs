//! Full archive verification (spec level 4): every media payload, every
//! block's slices, and every file's SHA-256, reporting all failures.

use sha2::{Digest as _, Sha256};

use super::error::NxarResult;
use super::read::NxReader;
use super::write::new_dctx;
use super::{MediaRef, NxFileRef};
use crate::util::{CancelToken, Cancelled, ProgressReporter};

/// What a verification failure is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyTarget {
    Media(MediaRef),
    Block(u32),
    /// A file record and the first path it appears at.
    File {
        file: NxFileRef,
        path: Option<String>,
    },
}

/// One verification failure.
#[derive(Debug, Clone)]
pub struct NxarVerifyFailure {
    pub target: VerifyTarget,
    pub reason: String,
}

/// Result of [`NxReader::verify`].
#[derive(Debug, Clone, Default)]
pub struct NxarVerifyReport {
    pub files: usize,
    pub blocks: usize,
    pub media: usize,
    pub failures: Vec<NxarVerifyFailure>,
}

impl NxarVerifyReport {
    /// True when nothing failed.
    pub fn ok(&self) -> bool {
        self.failures.is_empty()
    }
}

impl NxReader {
    /// Verifies the whole archive: hashes every media payload, decodes every
    /// block and checks its CRC-32C slices, and recomputes every file's
    /// SHA-256. Progress counts logical file bytes plus unreferenced blocks.
    ///
    /// # Errors
    ///
    /// Fails with [`super::NxarError::Cancelled`] once `cancel` fires, or
    /// when a zstd context cannot be created. Damage is reported in the
    /// returned [`NxarVerifyReport`], not as an error.
    pub fn verify(
        &self,
        progress: &dyn ProgressReporter,
        cancel: &CancelToken,
    ) -> NxarResult<NxarVerifyReport> {
        let blocks = &self.store.blocks;
        let mut referenced = vec![false; blocks.len()];
        for &id in &self.refs {
            referenced[id as usize] = true;
        }
        let total = self.files.iter().map(|f| f.size).sum::<u64>()
            + blocks
                .iter()
                .zip(&referenced)
                .filter(|(_, r)| !**r)
                .map(|(b, _)| u64::from(b.logical))
                .sum::<u64>();
        progress.start(total, "Verifying NX archive");
        let mut report = NxarVerifyReport {
            files: self.files.len(),
            blocks: blocks.len(),
            media: self.media.len(),
            failures: Vec::new(),
        };
        for i in 0..self.media.len() as u32 {
            if let Err(e) = self.media(MediaRef(i)) {
                report.failures.push(NxarVerifyFailure {
                    target: VerifyTarget::Media(MediaRef(i)),
                    reason: e.to_string(),
                });
            }
        }

        let mut dctx = new_dctx()?;
        let (mut scratch, mut buf) = (Vec::new(), Vec::new());
        // A damaged block is reported once, however many files share it.
        let mut reported = vec![false; blocks.len()];
        let mut bad_files = Vec::new();
        for (fi, f) in self.files.iter().enumerate() {
            let mut hasher = Sha256::new();
            let mut damaged = false;
            for &id in &self.refs[f.first_ref as usize..(f.first_ref + f.block_count) as usize] {
                if cancel.is_cancelled() {
                    return Err(Cancelled.into());
                }
                match self.store.load(id, &mut dctx, &mut scratch, &mut buf) {
                    Ok(()) => hasher.update(&buf),
                    Err(e) => {
                        damaged = true;
                        if !std::mem::replace(&mut reported[id as usize], true) {
                            report.failures.push(NxarVerifyFailure {
                                target: VerifyTarget::Block(id),
                                reason: e.to_string(),
                            });
                        }
                    }
                }
                progress.inc(u64::from(blocks[id as usize].logical));
            }
            if damaged {
                bad_files.push((fi, "file has a damaged block"));
            } else if <[u8; 32]>::from(hasher.finalize()) != f.sha256 {
                bad_files.push((fi, "file SHA-256 mismatch"));
            }
        }
        for (id, _) in referenced.iter().enumerate().filter(|(_, r)| !**r) {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            if let Err(e) = self
                .store
                .load(id as u32, &mut dctx, &mut scratch, &mut buf)
            {
                report.failures.push(NxarVerifyFailure {
                    target: VerifyTarget::Block(id as u32),
                    reason: e.to_string(),
                });
            }
            progress.inc(u64::from(blocks[id].logical));
        }
        if !bad_files.is_empty() {
            let mut paths = self.file_paths();
            for (fi, reason) in bad_files {
                report.failures.push(NxarVerifyFailure {
                    target: VerifyTarget::File {
                        file: NxFileRef(fi as u32),
                        path: paths[fi].take(),
                    },
                    reason: reason.to_owned(),
                });
            }
        }
        progress.finish();
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Seek, SeekFrom, Write};

    use super::*;
    use crate::nintendo::nxar::write::tests::sample;
    use crate::util::NoProgress;

    #[test]
    fn reports_a_flipped_data_byte_per_block_and_file() {
        let (mut f, _) = sample();
        f.seek(SeekFrom::Start(8192 + 100)).unwrap();
        let mut byte = [0u8];
        f.read_exact(&mut byte).unwrap();
        f.seek(SeekFrom::Start(8192 + 100)).unwrap();
        f.write_all(&[byte[0] ^ 0xff]).unwrap();

        let r = NxReader::open(f).unwrap();
        let report = r.verify(&NoProgress, &CancelToken::new()).unwrap();
        assert!(!report.ok());
        assert_eq!(report.failures.len(), 2, "{:?}", report.failures);
        assert_eq!(report.failures[0].target, VerifyTarget::Block(0));
        let VerifyTarget::File { file, path } = &report.failures[1].target else {
            panic!("file failure expected")
        };
        assert!(path.as_deref().is_some_and(|p| p.ends_with("exefs/main")));
        let mut sink = Vec::new();
        assert!(r.open_file(*file).unwrap().read_to_end(&mut sink).is_err());
    }

    #[test]
    fn cancel_stops_verification() {
        let (f, _) = sample();
        let r = NxReader::open(f).unwrap();
        let cancel = CancelToken::new();
        cancel.cancel();
        assert!(matches!(
            r.verify(&NoProgress, &cancel),
            Err(crate::nintendo::nxar::NxarError::Cancelled(_))
        ));
    }
}
