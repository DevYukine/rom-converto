//! Self-update: checks the latest GitHub release against the running
//! version, and downloads and swaps in the matching prebuilt binary. A
//! package manager install updates through that package manager instead.

use crate::github::api::GithubApi;
use crate::updater::constants::{GH_REPO, GH_USER};
use crate::updater::error::UpdaterError;
use crate::updater::release::ReleaseVersionCompareResult;
use anyhow::Context;
use bytes::Bytes;
use futures::{Stream, StreamExt};
use log::{debug, error, info, warn};
use release::compare_latest_release_to_current_version;
use rom_converto_lib::util::install_source::InstallSource;
use sha2::{Digest, Sha256};
use std::path::Path;
use tokio::fs::File;
use tokio::io::AsyncWriteExt;
use tokio::io::BufWriter;
use tokio::process::Command;

mod constants;
mod error;
pub mod release;

pub async fn cleanup_old_executable() -> anyhow::Result<()> {
    let current_exe = std::env::current_exe()?;
    let current_exe_parent = current_exe
        .parent()
        .ok_or_else(|| anyhow::anyhow!("current executable path has no parent directory"))?;

    // `_old` is the binary a self-update replaced; `_new` is a download a
    // failed self-update left behind.
    for name in ["rom-converto_old", "rom-converto_new"] {
        let leftover = current_exe_parent.join(name);

        if tokio::fs::try_exists(&leftover).await? {
            tokio::fs::remove_file(&leftover).await?;

            debug!("Removed leftover executable: {leftover:?}");
        }
    }

    Ok(())
}

pub async fn check_for_new_version_and_notify(github_api: &mut GithubApi) -> anyhow::Result<()> {
    let latest_release = github_api
        .get_latest_release_version(GH_USER, GH_REPO)
        .await?;

    let current_version = release::get_current_release_version();

    let compared_version_result =
        compare_latest_release_to_current_version(&latest_release, &current_version);

    let notice = match compared_version_result {
        ReleaseVersionCompareResult::OutdatedMajor => {
            "New major version. Major updates may change things significantly. See the Github page for details."
        }
        ReleaseVersionCompareResult::OutdatedMinor => {
            "New minor version. Minor updates add new features and improvements."
        }
        ReleaseVersionCompareResult::OutdatedPatch => {
            "New patch version. Patch updates fix bugs and make small improvements."
        }
        ReleaseVersionCompareResult::EqualOrNewer => {
            debug!(
                "Already on the latest version or a newer one: local {current_version} vs. latest {latest_release}"
            );
            return Ok(());
        }
    };

    let source = tokio::task::spawn_blocking(InstallSource::detect).await?;
    warn!(
        "Update available: {notice} Update with: {}",
        update_hint(source.as_ref())
    );

    Ok(())
}

/// The command the update notice tells the user to run.
fn update_hint(source: Option<&InstallSource>) -> String {
    source.map_or_else(
        || "rom-converto self-update".to_owned(),
        InstallSource::update_command,
    )
}

pub async fn self_update(github_api: &mut GithubApi) -> anyhow::Result<()> {
    if let Some(source) = tokio::task::spawn_blocking(InstallSource::detect).await? {
        return managed_update(&source).await;
    }

    let latest_version = github_api
        .get_latest_release_version(GH_USER, GH_REPO)
        .await?;

    let current_version = release::get_current_release_version();

    let compared_version_result =
        compare_latest_release_to_current_version(&latest_version, &current_version);

    if compared_version_result == ReleaseVersionCompareResult::EqualOrNewer {
        info!("You are already on the latest version: {latest_version}");
        return Ok(());
    }

    info!("New version {latest_version} available, updating");

    let asset_query = match release::get_release_asset_query_for_current_target() {
        Ok(asset_query) => asset_query,
        Err(_) => {
            error!("No prebuild found for your platform, you'll have to build it yourself.");
            return Ok(());
        }
    };

    debug!(
        "Looking for GitHub release asset matching: {}",
        asset_query.expected_name
    );

    let (file_byte_stream, expected_sha256) = github_api
        .get_latest_release_file_by_asset_query(GH_USER, GH_REPO, &asset_query)
        .await?;

    let current_exe = std::env::current_exe()?;
    let exe_dir = current_exe
        .parent()
        .ok_or_else(|| anyhow::anyhow!("current executable path has no parent directory"))?;

    // Staged next to the binary so the final swap is a same-mount rename:
    // a rename from the temp dir fails with EXDEV or ERROR_NOT_SAME_DEVICE
    // when temp lives on tmpfs or another drive.
    let temp_file_path = exe_dir.join("rom-converto_new");

    stage_verified(file_byte_stream, &temp_file_path, expected_sha256).await?;

    debug!("Downloaded and verified the new release at: {temp_file_path:?}");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mut permissions = tokio::fs::metadata(&temp_file_path).await?.permissions();
        permissions.set_mode(0o755);
        tokio::fs::set_permissions(&temp_file_path, permissions).await?;

        debug!("Marked downloaded release as executable: {temp_file_path:?}");
    }

    let current_exe_renamed = exe_dir.join("rom-converto_old");

    tokio::fs::rename(&current_exe, &current_exe_renamed).await?;

    debug!("Renamed current executable to: {current_exe_renamed:?}");

    if let Err(e) = tokio::fs::rename(&temp_file_path, &current_exe).await {
        // Put the running binary back so the user is never left without one.
        if let Err(rollback) = tokio::fs::rename(&current_exe_renamed, &current_exe).await {
            anyhow::bail!(
                "failed to install the new binary ({e}) and could not restore the old one ({rollback}); rename {} back to {} by hand",
                current_exe_renamed.display(),
                current_exe.display()
            );
        }
        return Err(e.into());
    }

    debug!("Renamed the temporary downloaded file to {current_exe:?}");

    info!(
        "Updated to version {latest_version} (be aware that the old executable will be deleted on next use)"
    );

    Ok(())
}

/// Runs the package manager's in-place upgrade, or prints its update
/// command when it has none.
async fn managed_update(source: &InstallSource) -> anyhow::Result<()> {
    let Some(steps) = source.upgrade_steps() else {
        // Printed rather than logged so it stays visible under -q.
        println!(
            "rom-converto was installed with {}. Update it with: {}",
            source.manager(),
            source.update_command()
        );
        return Ok(());
    };
    for (program, args) in steps {
        run_package_manager(&program, &args).await?;
    }
    Ok(())
}

/// Runs `program` with `args` in this terminal and fails when it exits
/// non-zero.
async fn run_package_manager(program: &Path, args: &[String]) -> anyhow::Result<()> {
    let command = format!("{} {}", program.display(), args.join(" "));
    let status = Command::new(program)
        .args(args)
        .status()
        .await
        .with_context(|| format!("could not run `{command}`"))?;
    if !status.success() {
        return Err(UpdaterError::PackageManagerFailed { command, status }.into());
    }
    Ok(())
}

/// Streams the download to `path` and keeps it only when it is fully
/// written, synced and hashes to `expected`; any failure removes the file.
async fn stage_verified<S, E>(mut stream: S, path: &Path, expected: [u8; 32]) -> anyhow::Result<()>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
    E: Into<anyhow::Error>,
{
    // The block's file handle is closed when it ends, before the removal.
    let result: anyhow::Result<()> = async {
        let mut buffered_file = BufWriter::new(File::create(path).await?);
        let mut hasher = Sha256::new();

        while let Some(item) = stream.next().await {
            let chunk = item.map_err(Into::<anyhow::Error>::into)?;
            hasher.update(&chunk);
            buffered_file.write_all(&chunk).await?;
        }

        buffered_file.flush().await?;
        // The caller renames this onto a path that no longer exists, so
        // nothing orders the data before the rename; a crash could leave an
        // empty binary.
        buffered_file.get_ref().sync_all().await?;

        let actual: [u8; 32] = hasher.finalize().into();
        if actual != expected {
            return Err(UpdaterError::ChecksumMismatch {
                expected: hex::encode(expected),
                actual: hex::encode(actual),
            }
            .into());
        }
        Ok(())
    }
    .await;

    if result.is_err() {
        let _ = tokio::fs::remove_file(path).await;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::stream::iter;
    use std::io::Error;
    use tempfile::tempdir;

    #[test]
    fn update_hint_names_self_update_for_a_direct_install() {
        assert!(update_hint(None).contains("self-update"));
    }

    #[test]
    fn update_hint_names_the_package_manager_command() {
        let source = InstallSource::Scoop {
            app: "rom-converto".into(),
        };

        assert_eq!(update_hint(Some(&source)), source.update_command());
    }

    #[tokio::test]
    async fn stage_verified_removes_a_checksum_mismatch() {
        let dir = tempdir().expect("create temp dir");
        let path = dir.path().join("rom-converto_new");
        let stream = iter([
            Ok::<_, Error>(Bytes::from_static(b"first ")),
            Ok(Bytes::from_static(b"second")),
        ]);

        let error = stage_verified(stream, &path, [0; 32])
            .await
            .expect_err("digest should mismatch");

        assert!(matches!(
            error.downcast_ref::<UpdaterError>(),
            Some(UpdaterError::ChecksumMismatch { .. })
        ));
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn stage_verified_keeps_a_matching_download() {
        let dir = tempdir().expect("create temp dir");
        let path = dir.path().join("rom-converto_new");
        let stream = iter([
            Ok::<_, Error>(Bytes::from_static(b"first ")),
            Ok(Bytes::from_static(b"second")),
        ]);
        let expected = Sha256::digest(b"first second").into();

        stage_verified(stream, &path, expected)
            .await
            .expect("stage verified download");

        assert_eq!(
            tokio::fs::read(&path).await.expect("read staged file"),
            b"first second"
        );
    }

    #[tokio::test]
    async fn stage_verified_removes_a_failed_stream() {
        let dir = tempdir().expect("create temp dir");
        let path = dir.path().join("rom-converto_new");
        let stream = iter([
            Ok(Bytes::from_static(b"first ")),
            Err(Error::other("stream failed")),
        ]);

        let error = stage_verified(stream, &path, [0; 32])
            .await
            .expect_err("stream should fail");

        assert_eq!(error.to_string(), "stream failed");
        assert!(!path.exists());
    }
}
