//! PS4 `.pkg` packages: the `\x7FCNT` container shared with the PS5, the
//! PS4 metadata reader built on it, and [`to_zar`], which packs a package
//! into the ZArchive an emulator mounts.

pub mod cnt;
pub(crate) mod crypto;
mod error;
mod package;
mod pfs;
mod pfsc;
pub mod pkg;
#[cfg(test)]
mod test_fixtures;
#[cfg(test)]
mod tests;

pub use cnt::{CntEntry, CntPlatform};
pub use error::{Ps4Error, Ps4Result};
pub use pkg::Ps4PkgInfo;

use std::path::Path;

use tokio::task;

use crate::util::{CancelToken, ProgressReporter, run_scratch_write};

/// Packs the PS4 package at `input` into a ZArchive at `output`: the game's
/// files at the archive root, the package's own entries under `sce_sys`. On
/// cancel the partial archive is removed.
///
/// # Errors
/// Returns an error if `input` is not a whole, fake-signed PS4 package, if a
/// key is missing, or if a read or write fails.
pub async fn to_zar(
    input: &Path,
    output: &Path,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Ps4Result<()> {
    let package = {
        let input = input.to_path_buf();
        let cancel = cancel.clone();
        task::spawn_blocking(move || package::Package::open(&input, &cancel)).await??
    };
    for warning in package.warnings() {
        progress.warn(warning);
    }
    progress.start(package.total_bytes(), "Packing PS4 ZArchive");

    run_scratch_write(
        output,
        true,
        progress,
        &cancel,
        move |file, bytes_done, cancel| package.pack(file, &bytes_done, &cancel),
    )
    .await
}
