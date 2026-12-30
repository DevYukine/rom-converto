//! Xbox 360 ("xenon") ISO -> XDVDFS -> ZArchive pipeline. Content
//! always lands at the archive root, matching what Xenia expects to
//! mount. [`convert_to_god`] takes the same ISOs the other way, into the
//! Games on Demand layout a console installs.

mod error;
mod god;
mod info;
mod pack;

#[cfg(test)]
pub(crate) mod test_fixtures;

pub use crate::zar::ZarVerifyResult;
pub use error::{XenonError, XenonResult};
pub use god::{
    GodError, GodInfo, GodResult, GodSummary, convert_to_god, holds_god_header, is_god_header,
    read_god_info,
};
pub use info::{ZarInfo, read_info};
pub use pack::{XenonPackSummary, total_input_bytes};

use std::path::Path;

use tokio::task;

use crate::util::{CancelToken, ProgressReporter, run_scratch_write};

/// Default GoD output directory for `input`: its file stem with `_god`
/// appended, beside the input. Archive wrappers are stripped the way every
/// default output is, so `game.tar.gz` and `game.iso.zip` yield `game_god`.
pub fn derive_god_dir(input: &Path) -> std::path::PathBuf {
    let stem = crate::util::derive_output_stem(input.file_name().unwrap_or_default());
    let mut name = stem.to_os_string();
    name.push("_god");
    input.with_file_name(name)
}

/// Pack the directory at `input` into a ZArchive at `output`; on
/// cancel the partial archive is removed.
pub async fn pack_zar(
    input: &Path,
    output: &Path,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> XenonResult<()> {
    let total = {
        let input = input.to_path_buf();
        task::spawn_blocking(move || pack::total_input_bytes(&input)).await??
    };
    progress.start(total, "Packing Xbox 360 ZArchive");

    let input_owned = input.to_path_buf();
    let summary = run_scratch_write(
        output,
        true,
        progress,
        &cancel,
        move |file, bytes_done, cancel| {
            pack::pack_blocking(&input_owned, file, bytes_done, &cancel)
        },
    )
    .await?;

    if !summary.has_default_xex {
        progress.warn("archive has no root-level default.xex; Xenia will refuse to mount it");
    }
    Ok(())
}

/// Extract the ZArchive at `input` into `output_dir`. See
/// [`crate::zar::extract_zar`].
pub async fn extract_zar(
    input: &Path,
    output_dir: &Path,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> XenonResult<()> {
    let label = "Extracting Xbox 360 ZArchive";
    crate::zar::extract_zar(input, output_dir, label, progress, cancel).await?;
    Ok(())
}

/// Check the ZArchive at `input` against its stored SHA-256 and decode every
/// block.
pub async fn verify_zar(
    input: &Path,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> XenonResult<ZarVerifyResult> {
    let label = "Verifying Xbox 360 ZArchive";
    Ok(crate::zar::verify_zar(input, label, progress, cancel).await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Captures every `warn()` call; every other method is a no-op.
    struct WarnRecorder {
        warnings: Mutex<Vec<String>>,
    }

    impl WarnRecorder {
        fn new() -> Self {
            Self {
                warnings: Mutex::new(Vec::new()),
            }
        }
    }

    impl ProgressReporter for WarnRecorder {
        fn start(&self, _total: u64, _msg: &str) {}
        fn inc(&self, _delta: u64) {}
        fn finish(&self) {}
        fn warn(&self, message: &str) {
            self.warnings.lock().unwrap().push(message.to_string());
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn packing_without_default_xex_warns_but_succeeds() {
        let src = tempfile::tempdir().unwrap();
        std::fs::write(src.path().join("readme.txt"), b"no game here").unwrap();

        let work = tempfile::tempdir().unwrap();
        let output = work.path().join("archive.zar");
        let recorder = WarnRecorder::new();

        pack_zar(src.path(), &output, &recorder, CancelToken::new())
            .await
            .unwrap();
        assert!(output.exists());

        let warnings = recorder.warnings.lock().unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("default.xex"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pack_extract_verify_and_info_round_trip() {
        let src = tempfile::tempdir().unwrap();
        std::fs::write(src.path().join("default.xex"), b"xex-bytes").unwrap();
        std::fs::create_dir(src.path().join("data")).unwrap();
        std::fs::write(src.path().join("data/save.bin"), b"save-bytes").unwrap();

        let work = tempfile::tempdir().unwrap();
        let zar_path = work.path().join("game.zar");
        let recorder = WarnRecorder::new();
        pack_zar(src.path(), &zar_path, &recorder, CancelToken::new())
            .await
            .unwrap();
        assert!(recorder.warnings.lock().unwrap().is_empty());

        let info = read_info(&zar_path).unwrap();
        assert_eq!(info.file_count, 2);
        assert!(info.has_default_xex);

        let verify = verify_zar(&zar_path, &recorder, CancelToken::new())
            .await
            .unwrap();
        assert!(verify.ok());
        assert_eq!(verify.logical_bytes, info.logical_size);

        let out_dir = work.path().join("out");
        extract_zar(&zar_path, &out_dir, &recorder, CancelToken::new())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(out_dir.join("default.xex")).unwrap(),
            b"xex-bytes"
        );
        assert_eq!(
            std::fs::read(out_dir.join("data/save.bin")).unwrap(),
            b"save-bytes"
        );
    }

    #[test]
    fn god_dir_strips_a_tar_stem() {
        assert_eq!(
            derive_god_dir(Path::new("/roms/game.tar.gz")),
            std::path::PathBuf::from("/roms/game_god")
        );
        assert_eq!(
            derive_god_dir(Path::new("/roms/GAME.TAR.GZ")),
            std::path::PathBuf::from("/roms/GAME_god")
        );
        assert_eq!(
            derive_god_dir(Path::new("/roms/game.iso.zip")),
            std::path::PathBuf::from("/roms/game_god")
        );
        assert_eq!(
            derive_god_dir(Path::new("/roms/x.tar.nsp")),
            std::path::PathBuf::from("/roms/x.tar_god")
        );
    }
}
