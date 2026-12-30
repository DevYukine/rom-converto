//! PS4 `.pkg` packages: the `\x7FCNT` container shared with the PS5, the
//! PS4 metadata reader built on it, and [`to_zar`], which packs a package or
//! an unpacked title folder into the ZArchive an emulator mounts.
//! [`extract_zar`] writes the folder back.

pub mod cnt;
pub(crate) mod crypto;
mod error;
mod folder;
mod package;
mod pfs;
mod pfsc;
pub mod pkg;
#[cfg(test)]
pub(crate) mod test_fixtures;
#[cfg(test)]
pub(crate) mod tests;

pub use cnt::{CntEntry, CntPlatform};
pub use error::{Ps4Error, Ps4Result};
pub(crate) use folder::is_ps4_sfo;
pub use folder::{is_title_folder, is_title_zar, read_folder_info};
pub use pkg::{Ps4PkgInfo, Ps4Source};

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;

use tokio::task;

use crate::util::{CancelToken, ProgressReporter, run_scratch_write};
use crate::zar::ZarVerifyResult;

/// What [`to_zar`] reads a title from.
enum Title {
    Package(Box<package::Package>),
    Folder(folder::TitleFolder),
}

impl Title {
    fn open(input: &Path, cancel: &CancelToken) -> Ps4Result<Self> {
        Ok(if input.is_dir() {
            Self::Folder(folder::TitleFolder::open(input)?)
        } else {
            let primes = crypto::entry_key_3_primes();
            Self::Package(Box::new(package::Package::open(input, primes, cancel)?))
        })
    }

    fn total_bytes(&self) -> u64 {
        match self {
            Self::Package(package) => package.total_bytes(),
            Self::Folder(folder) => folder.total_bytes(),
        }
    }

    fn pack(self, output: File, bytes_done: &AtomicU64, cancel: &CancelToken) -> Ps4Result<()> {
        match self {
            Self::Package(package) => package.pack(output, bytes_done, cancel),
            Self::Folder(folder) => folder.pack(output, bytes_done, cancel),
        }
    }
}

/// Default output path: a package's extension becomes `.zar`. A folder gets
/// `.zar` appended, so a dot in its name (`Game v1.02`) cuts nothing off.
pub fn derive_zar_path(input: &Path) -> PathBuf {
    if !input.is_dir() {
        return input.with_extension("zar");
    }
    // `.` and `..` name no folder until they are resolved.
    let folder = match input.file_name() {
        Some(_) => input.to_path_buf(),
        None => input.canonicalize().unwrap_or_else(|_| input.to_path_buf()),
    };
    let mut name = folder.file_name().unwrap_or_default().to_os_string();
    name.push(".zar");
    folder.with_file_name(name)
}

/// Packs the PS4 package or title folder at `input` into a ZArchive at
/// `output`: the title's files at the archive root, a package's own entries
/// under `sce_sys`. On cancel the partial archive is removed.
///
/// # Errors
/// Returns an error if `input` is neither a whole, fake-signed PS4 package
/// nor a title folder, if a key is missing, or if a read or write fails.
pub async fn to_zar(
    input: &Path,
    output: &Path,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Ps4Result<()> {
    let title = {
        let input = input.to_path_buf();
        let cancel = cancel.clone();
        task::spawn_blocking(move || Title::open(&input, &cancel)).await??
    };
    if let Title::Package(package) = &title {
        for warning in package.warnings() {
            progress.warn(warning);
        }
    }
    progress.start(title.total_bytes(), "Packing PS4 ZArchive");

    run_scratch_write(
        output,
        true,
        progress,
        &cancel,
        move |file, bytes_done, cancel| title.pack(file, &bytes_done, &cancel),
    )
    .await
}

/// Extract the ZArchive at `input` into `output_dir`. See
/// [`crate::zar::extract_zar`].
///
/// # Errors
/// The errors of [`crate::zar::extract_zar`].
pub async fn extract_zar(
    input: &Path,
    output_dir: &Path,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Ps4Result<()> {
    let label = "Extracting PS4 ZArchive";
    crate::zar::extract_zar(input, output_dir, label, progress, cancel).await?;
    Ok(())
}

/// Check the ZArchive at `input` against its stored SHA-256 and decode every
/// block.
///
/// # Errors
/// The errors of [`crate::zar::verify_zar`].
pub async fn verify_zar(
    input: &Path,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Ps4Result<ZarVerifyResult> {
    let label = "Verifying PS4 ZArchive";
    Ok(crate::zar::verify_zar(input, label, progress, cancel).await?)
}
