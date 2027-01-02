//! PS1, PS3, PS4, PS5, PSP and Vita handlers.

use super::invalid_arg;
use super::models::{RunRequest, RunResponse};
use super::ops::{
    ConvertTarget, conflict_policy, convert_op, dir_op, dir_op_record, key_basis, output_exists,
    planned, preflight_space, required_input, required_output_dir, skipped, skipped_already_done,
    stage_input, staged_path, staged_template_dir, zar_verified,
};
use crate::util::ConflictPolicy;
use std::path::{Path, PathBuf};
use std::sync::PoisonError;

use crate::sony::ps3::{Ps3Error, Ps3KeySource};
use crate::util::fs::{file_len, has_ext};
use crate::util::{CancelToken, OutputVerify, ProgressReporter, spawn_blocking_with_progress};
use anyhow::Result;

pub(crate) async fn ps3_decrypt(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let req = &req;
    let input = required_input(req)?;
    let basis = key_basis(req, &input).to_path_buf();
    let result = convert_op(
        progress,
        req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| crate::sony::ps3::derive_decrypted_path(basis),
            operation: "ps3.decrypt",
            verify: OutputVerify::None,
        },
        cancel,
        |source, output, cancel| async move {
            let key = Ps3KeySource::new(&basis, &source, req.options.key.clone());
            let key_file = crate::sony::ps3::decrypt_ps3_iso(
                progress,
                source,
                output,
                key,
                true,
                req.options.skip_probe.unwrap_or(false),
                cancel,
            )
            .await?;
            *req.ctx
                .ps3_key_file
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = key_file;
            Ok(())
        },
    )
    .await;
    match result {
        Err(err)
            if matches!(
                err.downcast_ref::<Ps3Error>(),
                Some(Ps3Error::AlreadyDecrypted)
            ) =>
        {
            Ok(skipped_already_done(
                &input,
                "ps3.decrypt",
                "already decrypted",
                &err,
            ))
        }
        other => other,
    }
}

pub(crate) async fn ps3_compress(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    // Packing refuses any other input too, but a dry run never packs.
    let folder = input.clone();
    if !tokio::task::spawn_blocking(move || crate::sony::ps3::is_disc_folder(&folder)).await? {
        return Err(crate::sony::ps3::Ps3Error::NotDiscFolder(input).into());
    }
    convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| crate::zar::folder_zar_path(basis),
            operation: "ps3.compress",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            crate::sony::ps3::to_zar(&input, &output, progress, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn ps3_extract(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    dir_op(
        &req,
        &input,
        || required_output_dir(&req),
        "ps3.extract",
        |source| crate::zar::logical_size(source).unwrap_or_else(|_| file_len(source)),
        cancel,
        |source, output, cancel| async move {
            crate::sony::ps3::extract_zar(&source, &output, progress, cancel)
                .await
                .map(|_| (0, None))
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn ps3_verify(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let resolved = stage_input(&input, "ps3.verify", &cancel).await?;
    let source = staged_path(&resolved, &input);
    let result = crate::sony::ps3::verify_zar(source, progress, cancel).await?;
    Ok(zar_verified(result))
}

pub(crate) async fn ps4_to_zar(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| crate::sony::ps4::derive_zar_path(basis),
            operation: "ps4.to_zar",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            crate::sony::ps4::to_zar(&input, &output, progress, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn ps4_extract(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    dir_op(
        &req,
        &input,
        || required_output_dir(&req),
        "ps4.extract",
        |source| crate::zar::logical_size(source).unwrap_or_else(|_| file_len(source)),
        cancel,
        |source, output, cancel| async move {
            crate::sony::ps4::extract_zar(&source, &output, progress, cancel)
                .await
                .map(|_| (0, None))
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn ps4_verify(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let resolved = stage_input(&input, "ps4.verify", &cancel).await?;
    let source = staged_path(&resolved, &input);
    let result = crate::sony::ps4::verify_zar(source, progress, cancel).await?;
    Ok(zar_verified(result))
}

pub(crate) async fn ps5_compress(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    // Packing refuses any other input too, but a dry run never packs.
    let folder = input.clone();
    if !tokio::task::spawn_blocking(move || crate::sony::ps5::is_game_folder(&folder)).await? {
        return Err(crate::sony::ps5::Ps5Error::NotGameFolder(input).into());
    }
    convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| crate::zar::folder_zar_path(basis),
            operation: "ps5.compress",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            crate::sony::ps5::to_zar(&input, &output, progress, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn ps5_extract(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    dir_op(
        &req,
        &input,
        || required_output_dir(&req),
        "ps5.extract",
        |source| crate::zar::logical_size(source).unwrap_or_else(|_| file_len(source)),
        cancel,
        |source, output, cancel| async move {
            crate::sony::ps5::extract_zar(&source, &output, progress, cancel)
                .await
                .map(|_| (0, None))
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn ps5_verify(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let resolved = stage_input(&input, "ps5.verify", &cancel).await?;
    let source = staged_path(&resolved, &input);
    let result = crate::sony::ps5::verify_zar(source, progress, cancel).await?;
    Ok(zar_verified(result))
}

pub(crate) async fn psp_to_iso(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| basis.with_extension("iso"),
            operation: "psp.to_iso",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            spawn_blocking_with_progress(progress, move |progress| {
                crate::sony::psp::to_iso(progress, &input, &output, &cancel)
            })
            .await
        },
    )
    .await
}

pub(crate) async fn psp_extract(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    dir_op(
        &req,
        &input,
        || required_output_dir(&req),
        "psp.extract",
        file_len,
        cancel,
        |source, output, _cancel| async move {
            spawn_blocking_with_progress(progress, move |progress| {
                crate::sony::psp::extract_segments(progress, &source, &output)
            })
            .await
            .map(|_| (0, None))
        },
    )
    .await
}

pub(crate) async fn psx_to_pbp(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    use crate::sony::psx::pbp::{
        BlockEncoding, ExistingEboot, PbpOptions, PsxPbpError, derive_output_dir,
        find_existing_eboot, is_file_output, required_bytes,
    };
    use crate::util::{PlanDecision, PlanLine};

    const OPERATION: &str = "psx.to_pbp";
    let input = required_input(&req)?;
    refuse_archived_playlist(&input, &cancel).await?;
    // A template names the output from the staged member, so it stages the
    // input even for a dry run. A name ending in `.pbp` is a file output.
    let (desired, staged) = match staged_template_dir(&req, &input, OPERATION, &cancel).await? {
        Some((desired, resolved)) => (desired, Some(resolved)),
        None => (
            req.output
                .clone()
                .or_else(|| req.options.output_dir.clone())
                .unwrap_or_else(|| derive_output_dir(&input)),
            None,
        ),
    };
    // An output folder holds one folder per game and may hold other games
    // (PSP/GAME), so the conflict policy applies to this game's EBOOTs, not
    // to the folder being non-empty.
    let existing = match conflict_policy(&req)? {
        ConflictPolicy::Overwrite => ExistingEboot::Replace,
        ConflictPolicy::Skip | ConflictPolicy::OverwriteInvalid => ExistingEboot::Keep,
        ConflictPolicy::Error => ExistingEboot::Refuse,
        ConflictPolicy::Rename => {
            return Err(invalid_arg(format!(
                "rename is not supported for an EBOOT, use overwrite/skip/error: {}",
                desired.display()
            )));
        }
    };
    if desired.is_file() && !is_file_output(&desired) {
        return Err(invalid_arg(format!(
            "output path is a file, expected a folder or a .pbp file: {}",
            desired.display()
        )));
    }
    let options = PbpOptions {
        existing,
        encoding: match req.options.compression.as_deref() {
            Some(name) => name
                .parse()
                .map_err(|err: PsxPbpError| invalid_arg(err.to_string()))?,
            None => BlockEncoding::default(),
        },
        title: req.options.title.clone(),
        disc_id: req.options.disc_id.clone(),
        splash: req.options.splash.clone(),
        icon0: req.options.icon0.clone(),
        pic1: req.options.pic1.clone(),
    };
    let find = |source: PathBuf| {
        let (output_dir, disc_id) = (desired.clone(), options.disc_id.clone());
        tokio::task::spawn_blocking(move || {
            find_existing_eboot(&source, &output_dir, disc_id.as_deref())
        })
    };
    let refuse = |path: PathBuf| {
        let message = PsxPbpError::EbootExists(path.clone()).to_string();
        output_exists(&path, message)
    };

    if req.dry_run {
        // A preview does not extract an archive, and an input it cannot read
        // plans as new; the real run reports why it fails.
        let present = if crate::util::is_archive_path(&input) {
            None
        } else {
            find(input.clone()).await?.ok().flatten()
        };
        let decision = match (present, existing) {
            (None, _) => PlanDecision::New,
            (Some(_), ExistingEboot::Replace) => PlanDecision::Overwrite,
            (Some(_), ExistingEboot::Keep) => PlanDecision::Skip,
            (Some(path), ExistingEboot::Refuse) => return Err(refuse(path)),
        };
        return Ok(planned(PlanLine {
            operation: OPERATION.to_string(),
            input: input.clone(),
            output: desired,
            decision,
            media: None,
            missing_keys: None,
        }));
    }

    let resolved = match staged {
        Some(resolved) => resolved,
        None => stage_input(&input, OPERATION, &cancel).await?,
    };
    let source = staged_path(&resolved, &input).to_path_buf();
    if let Some(path) = find(source.clone()).await?? {
        match existing {
            ExistingEboot::Replace => {}
            ExistingEboot::Keep => {
                log::info!("Skipped, EBOOT exists: {}", path.display());
                return Ok(skipped(&input, &path, OPERATION, None));
            }
            ExistingEboot::Refuse => return Err(refuse(path)),
        }
    }
    if !req.options.skip_space_check.unwrap_or(false) {
        preflight_space(&desired, required_bytes(&source))?;
    }
    let started = std::time::Instant::now();
    let written = crate::sony::psx::pbp::to_pbp(progress, &source, &desired, &options, cancel)
        .await
        .map_err(|err| match err {
            PsxPbpError::EbootExists(path) => refuse(path),
            err @ (PsxPbpError::NeedsOutputFolder { .. }
            | PsxPbpError::NoMultidiscTable { .. }
            | PsxPbpError::DiscsExceedFat32 { .. }) => invalid_arg(err.to_string()),
            other => other.into(),
        })?;
    if written.is_empty() {
        let kept = find(source).await?.ok().flatten();
        return Ok(skipped(
            &input,
            kept.as_deref().unwrap_or(desired.as_path()),
            OPERATION,
            None,
        ));
    }
    let bytes = written.iter().map(|path| file_len(path)).sum();
    Ok(
        RunResponse::ok(format!("Wrote {}", desired.display()), None)
            .with_record(dir_op_record(&input, &desired, OPERATION, bytes, started)),
    )
}

/// Refuses an archive holding an `.m3u`: staging extracts one member and
/// the sidecars of a cue sheet, never the discs a playlist names.
async fn refuse_archived_playlist(input: &Path, cancel: &CancelToken) -> Result<()> {
    if !crate::util::is_archive_path(input) {
        return Ok(());
    }
    let archive = input.to_path_buf();
    let cancel = cancel.clone();
    let members = tokio::task::spawn_blocking(move || {
        crate::util::archive::list_members_with(&archive, &cancel)
    })
    .await??;
    if let Some(playlist) = members
        .iter()
        .find(|member| has_ext(Path::new(&member.name), "m3u"))
    {
        return Err(invalid_arg(format!(
            "{}: {} is a playlist inside an archive; extract the archive and pass the .m3u",
            input.display(),
            playlist.name
        )));
    }
    Ok(())
}

pub(crate) async fn vita_extract(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    dir_op(
        &req,
        &input,
        || required_output_dir(&req),
        "vita.extract",
        file_len,
        cancel,
        |source, output, _cancel| async move {
            spawn_blocking_with_progress(progress, move |progress| {
                crate::sony::vita::pkg::extract(&source, &output, progress)
            })
            .await
            .map(|_| (0, None))
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::super::models::ProgressEvent;
    use super::super::release::{list_folder, release_folder};
    use super::super::{run_json, run_json_with_progress};
    use crate::sony::ps3::folder::tests::write_disc_folder;
    use crate::sony::ps5::folder::tests::write_game_folder;
    use crate::util::{CancelToken, ProgressReporter};
    use serde_json::{Value, json};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn sony_ops_dry_run_plans() {
        let dir = tempfile::tempdir().unwrap();
        let iso = dir.path().join("game.iso");
        let pbp = dir.path().join("EBOOT.PBP");
        let pkg = dir.path().join("game.pkg");
        let cue = dir.path().join("game.cue");
        let zar = dir.path().join("packed.zar");
        for path in [&iso, &pbp, &pkg, &cue, &zar] {
            std::fs::write(path, b"x").unwrap();
        }
        let folder = dir.path().join("Game v1.02");
        crate::sony::ps4::tests::write_title_folder(&folder, "gd");
        let disc = dir.path().join("Disc v1.02");
        write_disc_folder(&disc);
        let game = dir.path().join("Title v1.02");
        write_game_folder(&game);
        let out_dir = dir.path().join("out");
        let cases = [
            (
                "ps3.decrypt",
                &iso,
                None,
                dir.path().join("game.decrypted.iso"),
            ),
            (
                "ps3.compress",
                &disc,
                None,
                dir.path().join("Disc v1.02.zar"),
            ),
            ("ps3.extract", &zar, Some(&out_dir), out_dir.clone()),
            ("ps4.to_zar", &pkg, None, dir.path().join("game.zar")),
            (
                "ps4.to_zar",
                &folder,
                None,
                dir.path().join("Game v1.02.zar"),
            ),
            ("ps4.extract", &zar, Some(&out_dir), out_dir.clone()),
            (
                "ps5.compress",
                &game,
                None,
                dir.path().join("Title v1.02.zar"),
            ),
            ("ps5.extract", &zar, Some(&out_dir), out_dir.clone()),
            ("psp.to_iso", &pbp, None, dir.path().join("EBOOT.iso")),
            ("psp.extract", &pbp, Some(&out_dir), out_dir.clone()),
            ("psx.to_pbp", &cue, None, dir.path().join("game_psp")),
            ("psx.to_pbp", &cue, Some(&out_dir), out_dir.clone()),
            ("vita.extract", &pkg, Some(&out_dir), out_dir.clone()),
        ];
        for (operation, input, output, expected) in cases {
            let req = json!({
                "operation": operation,
                "input": input,
                "output": output,
                "dry_run": true
            });
            let res = run_json(&req.to_string(), CancelToken::new()).await;
            assert!(res.ok, "{operation}: {res:?}");
            let data = serde_json::to_value(res.data.unwrap()).unwrap();
            assert_eq!(data["operation"], operation);
            assert_eq!(data["decision"], "New", "{operation}");
            assert_eq!(data["output"].as_str(), expected.to_str(), "{operation}");
        }
    }

    #[tokio::test]
    async fn ps3_decrypt_delete_source_takes_only_the_key_file_it_read() {
        use crate::sony::ps3::SECTOR_SIZE;
        use crate::sony::ps3::crypto::encrypt_sector;
        use crate::sony::ps3::fs::tests::{EBOOT_LBA, LIC_LBA, build_ps3_game_iso};

        const KEY: [u8; 16] = [0x24; 16];
        const STALE: [u8; 16] = [0x99; 16];
        // The encrypted region holds plaintext the probe recognizes.
        let mut image = build_ps3_game_iso(None);
        for lba in LIC_LBA..=EBOOT_LBA {
            let sector = &mut image[lba as usize * SECTOR_SIZE..(lba as usize + 1) * SECTOR_SIZE];
            for (i, b) in sector.iter_mut().enumerate() {
                *b = (i % 16) as u8;
            }
            encrypt_sector(&KEY, lba, sector);
        }
        let dir = tempfile::tempdir().unwrap();
        // The .dkey is tried first: once it fits, once the probe rejects it.
        for (folder, dkey_holds, key_holds) in [("dkey", KEY, STALE), ("key", STALE, KEY)] {
            let iso = dir.path().join(folder).join("Game.iso");
            std::fs::create_dir_all(iso.parent().unwrap()).unwrap();
            std::fs::write(&iso, &image).unwrap();
            let dkey = iso.with_extension("dkey");
            let key = iso.with_extension("key");
            std::fs::write(&dkey, hex::encode(dkey_holds)).unwrap();
            std::fs::write(&key, key_holds).unwrap();

            let req = json!({
                "operation": "ps3.decrypt",
                "input": iso,
                "options": { "delete_source": true, "skip_space_check": true }
            });
            let res = run_json(&req.to_string(), CancelToken::new()).await;
            assert!(res.ok, "{folder}: {res:?}");
            assert!(iso.with_file_name("Game.decrypted.iso").exists());
            assert!(!iso.exists(), "{folder}");
            let (used, rejected) = if folder == "dkey" {
                (dkey, key)
            } else {
                (key, dkey)
            };
            assert!(!used.exists() && rejected.exists(), "{folder}");
        }
    }

    /// A console whose games are packed as folders, and what its tests expect.
    struct FolderConsole {
        name: &'static str,
        write_game: fn(&Path),
        title_id: &'static str,
        not_a_game: &'static str,
        none_found: &'static str,
        file: &'static str,
        empty_folder: &'static str,
    }

    const FOLDER_CONSOLES: [FolderConsole; 2] = [
        FolderConsole {
            name: "ps3",
            write_game: write_disc_folder,
            title_id: "BLES00000",
            not_a_game: "is not a PS3 disc folder",
            none_found: "no PS3 disc folders found",
            file: "PS3_GAME/PARAM.SFO",
            empty_folder: "PS3_UPDATE",
        },
        FolderConsole {
            name: "ps5",
            write_game: write_game_folder,
            title_id: "PPSA00001",
            not_a_game: "is not a PS5 game folder",
            none_found: "no PS5 game folders found",
            file: "sce_sys/param.json",
            empty_folder: "sce_module",
        },
    ];

    async fn compress(
        console: &FolderConsole,
        input: &Path,
        output: Option<&Path>,
        dry_run: bool,
        mut options: Value,
    ) -> super::RunResponse {
        options["skip_space_check"] = json!(true);
        let req = json!({
            "operation": format!("{}.compress", console.name),
            "input": input,
            "output": output,
            "dry_run": dry_run,
            "options": options
        });
        run_json(&req.to_string(), CancelToken::new()).await
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn folder_compress_keeps_the_whole_folder_name_in_every_output_mode() {
        for console in &FOLDER_CONSOLES {
            let dir = tempfile::tempdir().unwrap();
            let game = dir.path().join("Game v1.02");
            (console.write_game)(&game);
            let out = dir.path().join("out");
            let templated = format!("Game v1.02 [{}].zar", console.title_id);
            for (options, name) in [
                (json!({}), "Game v1.02.zar"),
                (json!({ "output_dir": out }), "out/Game v1.02.zar"),
                (
                    json!({ "output_template": "{basename} [{titleId}].{ext}" }),
                    templated.as_str(),
                ),
            ] {
                let res = compress(console, &game, None, false, options).await;
                assert!(res.ok, "{res:?}");
                assert_eq!(
                    Path::new(&res.records[0].output_path),
                    dir.path().join(name)
                );
                assert!(dir.path().join(name).is_file(), "{name}");
                let data = serde_json::to_value(res.data.unwrap()).unwrap();
                assert_eq!(data["comparison"]["input_format"], "");
            }
            assert!(game.join(console.file).is_file());
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn folder_compress_refuses_to_write_inside_the_folder() {
        for console in &FOLDER_CONSOLES {
            let dir = tempfile::tempdir().unwrap();
            let game = dir.path().join("game");
            (console.write_game)(&game);
            let inside = game.join("zar/game.zar");
            for dry_run in [true, false] {
                let res = compress(console, &game, Some(&inside), dry_run, json!({})).await;
                assert!(!res.ok && res.message.contains("inside the game folder"));
                assert!(!inside.parent().unwrap().exists());
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn folder_compress_refuses_a_folder_that_is_no_game_in_a_dry_run_too() {
        for console in &FOLDER_CONSOLES {
            let dir = tempfile::tempdir().unwrap();
            let other = dir.path().join("other");
            std::fs::create_dir(&other).unwrap();
            for dry_run in [true, false] {
                let res = compress(console, &other, None, dry_run, json!({})).await;
                assert!(
                    !res.ok && res.message.contains(console.not_a_game),
                    "{res:?}"
                );
                assert!(!dir.path().join("other.zar").exists());
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn folder_compress_packs_every_game_of_a_tree() {
        for console in &FOLDER_CONSOLES {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("games");
            for game in ["Game v1.02", "shelf/other"] {
                (console.write_game)(&root.join(game));
            }
            std::fs::create_dir(root.join("notes")).unwrap();
            let out = dir.path().join("out");

            let options = json!({ "recursive": true, "output_dir": out });
            let res = compress(console, &root, None, false, options).await;
            assert!(res.ok, "{res:?}");
            assert_eq!(res.records.len(), 2);
            for name in ["Game v1.02.zar", "shelf/other.zar"] {
                assert!(out.join(name).is_file(), "{name}");
            }

            let options = json!({ "recursive": true, "max_depth": 1, "delete_source": true });
            let res = compress(console, &root, None, false, options).await;
            assert!(res.ok, "{res:?}");
            assert!(root.join("Game v1.02.zar").is_file() && !root.join("Game v1.02").exists());
            assert!(root.join("shelf/other").is_dir() && !root.join("shelf/other.zar").exists());

            // The folder of one game is that game.
            let game = root.join("shelf/other");
            let res = compress(console, &game, None, false, json!({ "recursive": true })).await;
            assert!(res.ok, "{res:?}");
            assert!(root.join("shelf/other.zar").is_file());

            let options = json!({ "recursive": true });
            let res = compress(console, &root.join("notes"), None, false, options).await;
            assert!(
                !res.ok && res.message.contains(console.none_found),
                "{res:?}"
            );
        }
    }

    /// Writes the file `changed` once the pack is done, and keeps the
    /// warnings.
    struct ChangeAfterPack {
        changed: Option<PathBuf>,
        warnings: Mutex<Vec<String>>,
    }

    impl ProgressReporter for ChangeAfterPack {
        fn start(&self, _: u64, _: &str) {}
        fn inc(&self, _: u64) {}
        fn finish(&self) {
            let Some(path) = &self.changed else {
                return;
            };
            // A file that was there keeps its size, so only its time tells.
            let size = std::fs::metadata(path).map_or(4, |meta| meta.len());
            let file = std::fs::File::create(path).unwrap();
            file.set_len(size).unwrap();
            file.set_modified(std::time::UNIX_EPOCH).unwrap();
        }
        fn warn(&self, message: &str) {
            self.warnings.lock().unwrap().push(message.to_string());
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn ps5_compress_keeps_a_folder_that_changed_after_it_was_packed() {
        let added = Path::new("sce_module").join("save.dat");
        for (changed, kept) in [
            (Some(added.as_path()), true),
            (Some(Path::new("eboot.bin")), true),
            (Some(Path::new(".DS_Store")), false),
            (None, false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let game = dir.path().join("game");
            write_game_folder(&game);
            let progress = ChangeAfterPack {
                changed: changed.map(|name| game.join(name)),
                warnings: Mutex::default(),
            };
            let request = json!({
                "operation": "ps5.compress",
                "input": game,
                "options": { "delete_source": true, "skip_space_check": true }
            });
            let res =
                run_json_with_progress(&request.to_string(), &progress, CancelToken::new()).await;
            assert!(res.ok, "{res:?}");
            assert!(dir.path().join("game.zar").is_file());
            assert_eq!(game.exists(), kept, "{changed:?}");
            let notes: Vec<String> = changed
                .filter(|_| kept)
                .map(|name| {
                    format!(
                        "kept {}: {} was added or changed after it was packed",
                        game.display(),
                        name.display()
                    )
                })
                .into_iter()
                .collect();
            assert_eq!(*progress.warnings.lock().unwrap(), notes);
        }
    }

    #[tokio::test]
    async fn a_ps5_folder_stays_without_a_listing_or_after_a_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("game");
        write_game_folder(&game);
        let zar = dir.path().join("game.zar");
        std::fs::write(&zar, b"x").unwrap();
        let outputs = std::slice::from_ref(&zar);
        let listed = Some(Arc::new(list_folder(&game).unwrap()));
        let cancel = CancelToken::new();

        let (removed, failures, _) =
            release_folder(&game, "ps5.compress", outputs, None, false, &cancel).await;
        assert_eq!((removed.len(), failures.len()), (0, 1));

        cancel.cancel();
        let (removed, _, kept) =
            release_folder(&game, "ps5.compress", outputs, listed, false, &cancel).await;
        assert_eq!((removed.len(), kept.len()), (0, 1));
        assert!(game.exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn folder_verify_and_extract_read_the_archive_of_a_folder() {
        for console in &FOLDER_CONSOLES {
            let dir = tempfile::tempdir().unwrap();
            let game = dir.path().join("game");
            (console.write_game)(&game);
            let zar = dir.path().join("game.zar");
            let out = dir.path().join("out");
            let res = compress(console, &game, Some(&zar), false, json!({})).await;
            assert!(res.ok, "{res:?}");

            for operation in ["verify", "extract"] {
                assert!(!out.exists());
                let req = json!({
                    "operation": format!("{}.{operation}", console.name),
                    "input": zar,
                    "output": out,
                    "options": { "skip_space_check": true }
                });
                let res = run_json(&req.to_string(), CancelToken::new()).await;
                assert!(res.ok, "{res:?}");
                if operation == "verify" {
                    let data = serde_json::to_value(res.data.unwrap()).unwrap();
                    assert_eq!(data["hash_ok"], true);
                }
            }
            assert!(out.join(console.empty_folder).is_dir() && out.join(console.file).is_file());
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn ps4_to_zar_names_a_folder_whole_and_refuses_to_write_inside_it() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Game v1.02");
        crate::sony::ps4::tests::write_title_folder(&game, "gd");
        let inside = game.join("zar/game.zar");
        let run = async |output: Option<&std::path::Path>, dry_run: bool| {
            let req = json!({
                "operation": "ps4.to_zar",
                "input": game,
                "output": output,
                "dry_run": dry_run,
                "options": { "skip_space_check": true }
            });
            run_json(&req.to_string(), CancelToken::new()).await
        };

        for dry_run in [true, false] {
            let res = run(Some(&inside), dry_run).await;
            assert!(!res.ok && res.message.contains("inside the game folder"));
            assert!(!inside.parent().unwrap().exists());
        }
        // The archive would be built beside the link, not where it leads.
        #[cfg(unix)]
        {
            let link = game.join("link.zar");
            std::os::unix::fs::symlink(dir.path().join("elsewhere.zar"), &link).unwrap();
            let res = run(Some(&link), true).await;
            assert!(!res.ok && res.message.contains("inside the game folder"));
            std::fs::remove_file(link).unwrap();
        }

        let res = run(None, false).await;
        assert!(res.ok, "{res:?}");
        assert!(dir.path().join("Game v1.02.zar").is_file());
        assert!(game.join("eboot.bin").is_file());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn ps4_to_zar_converts_a_tree_of_packages_with_the_keys_at_its_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("packages");
        for package in ["game/game.pkg", "game/dlc/add-on.pkg"] {
            let path = root.join(package);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, crate::sony::ps4::tests::plaintext_package()).unwrap();
        }
        // Wrong values prove the files were read: warnings name them. The
        // second file is found by one package only.
        let keys = format!("ps4_pkg_entry_key_3 = {}", "00".repeat(256));
        std::fs::write(root.join("ps4.keys"), &keys).unwrap();
        std::fs::write(root.join("game/ps4.keys"), &keys).unwrap();
        // A key file without a PS4 key does not stop the search.
        let other = dir.path().join("notes.keys");
        std::fs::write(&other, "something_else = 00").unwrap();

        for keys in [None, Some(&other)] {
            let out = tempfile::tempdir().unwrap();
            let req = json!({
                "operation": "ps4.to_zar",
                "input": root,
                "options": {
                    "recursive": true,
                    "output_dir": out.path(),
                    "keys": keys,
                    "skip_space_check": true
                }
            });
            let res = run_json(&req.to_string(), CancelToken::new()).await;

            assert!(res.ok, "{res:?}");
            assert_eq!(res.records.len(), 2);
            assert!(out.path().join("game/game.zar").is_file());
            assert!(out.path().join("game/dlc/add-on.zar").is_file());
            let mut warned: Vec<_> = res
                .events
                .iter()
                .filter_map(|event| match event {
                    ProgressEvent::Warn { message } => Some(message),
                    _ => None,
                })
                .collect();
            assert_eq!(
                warned.len(),
                if keys.is_some() { 3 } else { 2 },
                "{warned:?}"
            );
            warned.dedup();
            // The line on the given file stands alone, apart from the
            // problems of the files beside the packages.
            let given: Vec<_> = warned
                .iter()
                .filter(|line| line.contains("notes.keys"))
                .collect();
            assert_eq!(given.len(), usize::from(keys.is_some()), "{warned:?}");
            assert!(
                given
                    .iter()
                    .all(|line| !line.contains(&root.display().to_string()))
            );
            let read = |name: &str| {
                let path = root.join(name).display().to_string();
                warned.iter().filter(|line| line.contains(&path)).count()
            };
            assert_eq!((read("ps4.keys"), read("game/ps4.keys")), (1, 1));
        }
    }

    #[tokio::test]
    async fn ps4_to_zar_keeps_the_whole_folder_name_in_a_template() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Game v1.02");
        crate::sony::ps4::tests::write_title_folder(&folder, "gd");
        for operation in ["ps4.to_zar", "ps4.to-zar"] {
            let req = json!({
                "operation": operation,
                "input": folder,
                "dry_run": true,
                "options": { "output_template": "{basename} T.{ext}" }
            });
            let res = run_json(&req.to_string(), CancelToken::new()).await;
            assert!(res.ok, "{res:?}");
            let data = serde_json::to_value(res.data.unwrap()).unwrap();
            let want = dir.path().join("Game v1.02 T.zar");
            assert_eq!(data["output"], want.display().to_string(), "{operation}");
        }
    }

    /// The only test that stores the PS4 entry key, which every test shares.
    #[cfg(feature = "embedded-keys")]
    #[tokio::test(flavor = "multi_thread")]
    async fn ps4_to_zar_opens_an_encrypted_package_with_the_ps4_keys_beside_it() {
        use crate::sony::ps4::test_fixtures::{ImageKey, TEST_ENTRY_KEY_3};

        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.pkg");
        let (package, eboot) = crate::sony::ps4::tests::fake_signed::package(ImageKey::Plain);
        std::fs::write(&input, package).unwrap();
        let keys = format!("ps4_pkg_entry_key_3 = {}", hex::encode(TEST_ENTRY_KEY_3));
        std::fs::write(dir.path().join("ps4.keys"), keys).unwrap();

        let req = json!({ "operation": "ps4.to_zar", "input": input });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let zar = std::fs::File::open(dir.path().join("game.zar")).unwrap();
        let mut zar = crate::zar::ZarReader::open(zar).unwrap();
        let index = zar.lookup("eboot.bin").unwrap();
        let mut packed = Vec::new();
        zar.read_file(index, &mut packed).unwrap();
        assert!(packed == eboot);
    }

    #[tokio::test]
    async fn psp_to_iso_plans_every_eboot_and_package_of_a_tree() {
        let dir = tempfile::tempdir().unwrap();
        for input in ["one/EBOOT.PBP", "two/EBOOT.PBP", "game.pkg"] {
            let path = dir.path().join(input);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"x").unwrap();
        }
        let req = json!({
            "operation": "psp.to_iso",
            "input": dir.path(),
            "dry_run": true,
            "options": { "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        let outputs: Vec<_> = data["plans"]
            .as_array()
            .unwrap()
            .iter()
            .map(|plan| plan["output"].as_str().unwrap())
            .collect();
        let want = ["game.iso", "one/EBOOT.iso", "two/EBOOT.iso"].map(|iso| dir.path().join(iso));
        assert_eq!(outputs, want.map(|path| path.display().to_string()));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn ps4_verify_and_extract_read_the_archive_of_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("game");
        crate::sony::ps4::tests::write_title_folder(&game, "gd");
        let zar = dir.path().join("game.zar");
        let out = dir.path().join("out");
        let run = async |operation: &str, input: &std::path::Path, output: &std::path::Path| {
            let req = json!({
                "operation": operation,
                "input": input,
                "output": output,
                "options": { "skip_space_check": true }
            });
            run_json(&req.to_string(), CancelToken::new()).await
        };

        let res = run("ps4.to_zar", &game, &zar).await;
        assert!(res.ok, "{res:?}");
        let res = run("ps4.verify", &zar, &out).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        assert_eq!(data["hash_ok"], true);
        assert!(!out.exists());
        let res = run("ps4.extract", &zar, &out).await;
        assert!(res.ok, "{res:?}");
        assert!(out.join("save").is_dir() && out.join("data/deep/level.bin").is_file());
    }

    #[tokio::test]
    async fn psx_to_pbp_rejects_an_unknown_block_encoding() {
        let res = run_json(
            r#"{"operation":"psx.to_pbp","input":"game.cue","options":{"compression":"zstd"}}"#,
            CancelToken::new(),
        )
        .await;
        assert_eq!(res.status, 2);
        assert!(res.message.contains("unknown block encoding"), "{res:?}");
    }

    #[tokio::test]
    async fn psx_to_pbp_refuses_a_playlist_inside_an_archive() {
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("game.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        let opts: zip::write::SimpleFileOptions =
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, body) in [
            ("game (Disc 1).cue", "FILE \"game (Disc 1).bin\" BINARY\n"),
            ("game.m3u", "game (Disc 1).cue\n"),
        ] {
            zip.start_file(name, opts).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();

        let req = json!({ "operation": "psx.to_pbp", "input": archive });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert_eq!(res.status, 2, "{res:?}");
        assert!(
            res.message
                .contains("game.m3u is a playlist inside an archive"),
            "{res:?}"
        );
    }

    /// PSP/GAME holds other games, so the policy applies to each game's
    /// EBOOT, not to the folder being non-empty.
    #[tokio::test]
    async fn psx_to_pbp_conflicts_are_per_game_in_a_shared_folder() {
        use crate::sony::psx::pbp::test_fixtures::{ps1_data_track, write_disc};

        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("GAME");
        let run = |cue: std::path::PathBuf, policy: &str| {
            let req = json!({
                "operation": "psx.to_pbp",
                "input": cue,
                "output": game,
                "options": { "on_conflict": policy },
            });
            async move { run_json(&req.to_string(), CancelToken::new()).await }
        };
        let first = write_disc(dir.path(), "first", &ps1_data_track("SLUS_999.99", 40));
        let second = write_disc(dir.path(), "second", &ps1_data_track("SLES_999.95", 40));

        for cue in [&first, &second] {
            let res = run(cue.clone(), "error").await;
            assert!(res.ok, "{res:?}");
        }
        assert!(game.join("SLUS99999/EBOOT.PBP").is_file());
        assert!(game.join("SLES99995/EBOOT.PBP").is_file());

        let res = run(first.clone(), "skip").await;
        assert!(
            res.ok && res.message.starts_with("Skipped existing"),
            "{res:?}"
        );
        let res = run(first.clone(), "error").await;
        assert!(!res.ok, "{res:?}");
        assert!(res.message.contains("SLUS99999"), "{res:?}");

        let plan = |cue: &std::path::Path, policy: &str| {
            let req = json!({
                "operation": "psx.to_pbp",
                "input": cue,
                "output": game,
                "dry_run": true,
                "options": { "on_conflict": policy },
            });
            async move { run_json(&req.to_string(), CancelToken::new()).await }
        };
        let third = write_disc(dir.path(), "third", &ps1_data_track("SCES_999.96", 40));
        for (cue, policy, decision) in [
            (&third, "error", "New"),
            (&first, "skip", "Skip"),
            (&first, "overwrite", "Overwrite"),
        ] {
            let res = plan(cue, policy).await;
            assert!(res.ok, "{policy}: {res:?}");
            let data = serde_json::to_value(res.data.unwrap()).unwrap();
            assert_eq!(data["decision"], decision, "{policy}");
        }
        assert!(!plan(&first, "error").await.ok);
    }

    #[tokio::test]
    async fn psx_to_pbp_skip_names_the_kept_eboot() {
        use crate::sony::psx::pbp::test_fixtures::{ps1_data_track, write_disc};

        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("GAME");
        let cue = write_disc(dir.path(), "game", &ps1_data_track("SLUS_999.99", 40));
        let run = |policy: &str| {
            let req = json!({
                "operation": "psx.to_pbp",
                "input": cue,
                "output": game,
                "options": { "on_conflict": policy },
            });
            async move { run_json(&req.to_string(), CancelToken::new()).await }
        };
        let res = run("error").await;
        assert!(res.ok, "{res:?}");
        let eboot = game.join("SLUS99999").join("EBOOT.PBP");
        assert!(eboot.is_file());

        let res = run("skip").await;
        assert!(res.ok, "{res:?}");
        assert_eq!(
            std::path::Path::new(&res.records[0].output_path),
            eboot,
            "{res:?}"
        );
        assert!(res.message.contains("EBOOT.PBP"), "{res:?}");
    }

    #[tokio::test]
    async fn psx_to_pbp_writes_the_pbp_file_it_is_given() {
        use crate::sony::psx::pbp::test_fixtures::{ps1_data_track, write_disc};

        let dir = tempfile::tempdir().unwrap();
        let cue = write_disc(dir.path(), "game", &ps1_data_track("SLUS_999.99", 40));
        let run = |output: std::path::PathBuf, policy: &str| {
            let req = json!({
                "operation": "psx.to_pbp",
                "input": cue,
                "output": output,
                "options": { "on_conflict": policy },
            });
            async move { run_json(&req.to_string(), CancelToken::new()).await }
        };
        let file = dir.path().join("game.pbp");

        let res = run(file.clone(), "error").await;
        assert!(res.ok, "{res:?}");
        assert!(file.is_file());
        assert!(!dir.path().join("SLUS99999").exists());
        assert_eq!(
            std::path::Path::new(&res.records[0].output_path),
            file,
            "{res:?}"
        );

        let res = run(file.clone(), "error").await;
        assert!(!res.ok && res.message.contains("game.pbp"), "{res:?}");
        let res = run(file.clone(), "skip").await;
        assert!(
            res.ok && res.message.starts_with("Skipped existing"),
            "{res:?}"
        );
        let res = run(file.clone(), "overwrite").await;
        assert!(res.ok, "{res:?}");

        let other = dir.path().join("notes.txt");
        std::fs::write(&other, b"not an EBOOT").unwrap();
        let res = run(other.clone(), "overwrite").await;
        assert!(!res.ok, "{res:?}");
        assert!(
            res.message.contains("expected a folder or a .pbp file"),
            "{res:?}"
        );
        assert_eq!(std::fs::read(&other).unwrap(), b"not an EBOOT");
    }

    #[tokio::test]
    async fn psx_to_pbp_refuses_an_output_file_for_discs_that_need_an_eboot_each() {
        use crate::sony::psx::pbp::test_fixtures::{ps1_data_track, write_disc};

        let dir = tempfile::tempdir().unwrap();
        let names: Vec<String> = (1..=6).map(|n| format!("game (Disc {n})")).collect();
        for name in &names {
            write_disc(dir.path(), name, &ps1_data_track("SLUS_999.99", 40));
        }
        let playlist = dir.path().join("game.m3u");
        let cues: String = names.iter().map(|name| format!("{name}.cue\n")).collect();
        std::fs::write(&playlist, cues).unwrap();
        let file = dir.path().join("sub/game.pbp");

        let req = json!({
            "operation": "psx.to_pbp",
            "input": playlist,
            "output": file,
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert_eq!(res.status, 2, "{res:?}");
        assert!(res.message.contains("need one EBOOT each"), "{res:?}");
        assert!(!dir.path().join("sub").exists());
    }

    #[cfg(not(feature = "embedded-keys"))]
    #[tokio::test]
    async fn psx_to_pbp_names_the_missing_multidisc_key_for_an_output_file() {
        use crate::sony::psx::pbp::test_fixtures::{ps1_data_track, write_disc};

        let dir = tempfile::tempdir().unwrap();
        let names = ["game (Disc 1)", "game (Disc 2)"];
        for name in names {
            write_disc(dir.path(), name, &ps1_data_track("SLUS_999.99", 40));
        }
        let playlist = dir.path().join("game.m3u");
        let cues: String = names.iter().map(|name| format!("{name}.cue\n")).collect();
        std::fs::write(&playlist, cues).unwrap();
        let file = dir.path().join("sub/game.pbp");

        let req = json!({
            "operation": "psx.to_pbp",
            "input": playlist,
            "output": file,
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert_eq!(res.status, 2, "{res:?}");
        assert!(
            res.message.contains("psp_pops_multidisc_table") && res.message.contains("psp.keys"),
            "{res:?}"
        );
        assert!(!dir.path().join("sub").exists());
    }

    #[tokio::test]
    async fn dir_ops_require_output() {
        let res = run_json(
            r#"{"operation":"psp.extract","input":"EBOOT.PBP"}"#,
            CancelToken::new(),
        )
        .await;
        assert_eq!(res.status, 2);
        assert!(res.message.contains("output path is required"));
    }
}
