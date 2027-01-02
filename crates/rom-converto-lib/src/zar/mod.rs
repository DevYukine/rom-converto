//! ZArchive container support.
//!
//! ZArchive stores an already-extracted directory tree as one logical
//! byte stream cut into 64 KiB zstd blocks, with the offset records,
//! name table, and file tree appended after the data and a 144-byte
//! footer at the very end. It is Cemu's container, so every console
//! that uses it lives on top of this module: Xenia mounts a `.zar` as an
//! Xbox 360 game's virtual filesystem (ISO -> XDVDFS extract ->
//! ZArchive pack), RPCS3 mounts one as a PS3 disc ([`crate::sony::ps3`]),
//! shadPS4 mounts one as a PS4 title ([`crate::sony::ps4`]), SharpEmu mounts
//! one as a PS5 game ([`crate::sony::ps5`]), and Cemu mounts a `.wua` as one
//! or more Wii U titles ([`crate::nintendo::wup`]).
//!
//! [`format`] holds the on-disk structures, [`reader`] parses and
//! streams an archive, and [`writer`] packs one with parallel block
//! compression. [`pack_dir`], [`extract_zar`] and [`verify_zar`] work on
//! whole directory trees and archives.

pub mod format;
pub mod reader;
pub mod writer;

mod extract;
mod pack;
mod verify;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use tokio::task;

use crate::util::{CancelToken, ProgressReporter, await_with_progress_cancel};

pub use extract::ZarExtractSummary;
pub(crate) use extract::logical_size;
pub use format::{
    COMPRESSED_BLOCK_SIZE, CompressionOffsetRecord, FileDirectoryEntry, Footer, Section, ZarError,
    ZarResult,
};
pub(crate) use pack::{COPY_BUF_SIZE, folder_zar_path, walk_fs_dir};
pub use pack::{dir_bytes, pack_dir};
pub use reader::{ZarEntry, ZarReader, decompress_block};
pub use verify::ZarVerifyResult;
pub use writer::{
    DEFAULT_COMPRESSION_LEVEL, MAX_COMPRESSION_LEVEL, MIN_COMPRESSION_LEVEL, ZarSummary, ZarWriter,
};

/// Extract the ZArchive at `input` into `output_dir`, with `label` as the
/// progress message. Output is a directory rather than a single file, so
/// there is no scratch/publish rename: files already extracted stay on
/// disk if cancelled.
///
/// # Errors
/// Fails when the archive is corrupt, an entry would land outside
/// `output_dir`, the output cannot be written, or the run is cancelled.
pub async fn extract_zar(
    input: &Path,
    output_dir: &Path,
    label: &str,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> ZarResult<ZarExtractSummary> {
    let total = {
        let input = input.to_path_buf();
        task::spawn_blocking(move || extract::logical_size(&input)).await??
    };
    progress.start(total, label);

    let input_owned = input.to_path_buf();
    let output_owned = output_dir.to_path_buf();
    let cancel_bg = cancel.clone();
    let bytes_done = Arc::new(AtomicU64::new(0));
    let bytes_done_bg = bytes_done.clone();

    let handle = task::spawn_blocking(move || {
        extract::extract_blocking(&input_owned, &output_owned, &bytes_done_bg, &cancel_bg)
    });

    await_with_progress_cancel(progress, &bytes_done, handle, &cancel).await
}

/// Check the ZArchive at `input` against its stored SHA-256 and decode every
/// block, with `label` as the progress message.
///
/// # Errors
/// Fails when the archive cannot be read or a block does not decode. A
/// hash mismatch is reported in the result instead.
pub async fn verify_zar(
    input: &Path,
    label: &str,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> ZarResult<ZarVerifyResult> {
    let input_owned = input.to_path_buf();
    let total = {
        let input = input_owned.clone();
        task::spawn_blocking(move || extract::logical_size(&input)).await??
    };
    progress.start(total, label);

    let cancel_bg = cancel.clone();
    let bytes_done = Arc::new(AtomicU64::new(0));
    let bytes_done_bg = bytes_done.clone();

    let handle = task::spawn_blocking(move || {
        verify::verify_blocking(&input_owned, &bytes_done_bg, &cancel_bg)
    });

    await_with_progress_cancel(progress, &bytes_done, handle, &cancel).await
}
