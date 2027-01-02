//! Cue, NTR, trim, NX, CTR and ROM patch handlers.

use super::invalid_arg;
use super::models::{RunData, RunPlansData, RunRequest, RunResponse, RunRow, WupTitleInputOption};
use super::ops::{
    ConvertTarget, check_templated_set, conflict_policy, convert_op, cso_format,
    dir_conflict_write, dir_op, dir_op_record, elapsed_ms, info_options, nx_keys_for_run,
    nx_title_tokens, output_or, output_template, plan_record, preflight_space, required_input,
    skipped as skipped_response, skipped_already_done, stage_input, staged_path, template_base,
    template_output_dir, totals_for_records,
};
use super::ops_nx_pack::files_decision;
use super::organize::{FileIdentity, location_under_root};
use crate::info::InfoResult;
use crate::nintendo::ntr::NtrError;
use crate::nintendo::nx::info::{CnmtTitleKind, NxFullInfo};
use crate::nintendo::nx::split::{settle_plan, split_planned_async};
use crate::nintendo::nx::{
    NxError, NxExtractParts, NxExtractPlan, NxMergeFormat, extract_planned_async, plan_extract,
};
use crate::trim::TrimError;
use crate::util::fs::file_len;
use crate::util::{
    CancelToken, Cancelled, ConflictPolicy, OutputVerify, PlanDecision, PlanLine, ProgressReporter,
    ReportRecord, apply_template,
};
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Containers a merge reads, plain or as an archive member.
const MERGE_EXTS: &[&str] = &["nsp", "xci"];

/// Containers an extract reads, plain or as an archive member.
pub(crate) const EXTRACT_EXTS: &[&str] = &["nsp", "xci", "nsz", "xcz"];

/// The scan that collects one game folder's inputs, shared with the
/// recursive run so both agree on what a game is.
pub(crate) fn game_scan(max_depth: Option<usize>) -> crate::util::InputScan<'static> {
    crate::util::InputScan {
        exts: MERGE_EXTS,
        member_exts: None,
        max_depth,
        skip_unpacked_twins: true,
    }
}

pub(crate) async fn cue_to_iso(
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
            operation: "cue.to_iso",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            crate::disc::cue::to_iso::cue_to_iso(progress, input, output, true, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn cue_to_cso(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let format = cso_format(req.options.format.as_deref().unwrap_or("cso"))?;
    let input = required_input(&req)?;
    convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| basis.with_extension(format.extension()),
            operation: "cue.to_cso",
            verify: OutputVerify::Cso,
        },
        cancel,
        |input, output, cancel| async move {
            crate::pipeline::cue_to_cso(progress, input, output, format, true, cancel).await
        },
    )
    .await
}

pub(crate) async fn ntr_encrypt(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let result = convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| crate::nintendo::ntr::derive_encrypted_path(basis),
            operation: "ntr.encrypt",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            crate::nintendo::ntr::encrypt_ntr_rom(progress, input, output, true, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await;
    ntr_already_done(result, &input, "ntr.encrypt", "already encrypted")
}

pub(crate) async fn ntr_decrypt(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let result = convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| crate::nintendo::ntr::derive_decrypted_path(basis),
            operation: "ntr.decrypt",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            crate::nintendo::ntr::decrypt_ntr_rom(progress, input, output, true, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await;
    ntr_already_done(result, &input, "ntr.decrypt", "already decrypted")
}

pub(crate) async fn trim(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let result = convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| crate::trim::derive_trimmed_path(basis),
            operation: "trim",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            crate::trim::trim_rom(progress, input, output, true, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await;
    trim_skipped(result, &input, "trim")
}

pub(crate) async fn untrim(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let result = convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| crate::trim::derive_untrimmed_path(basis),
            operation: "untrim",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            crate::trim::untrim_rom(progress, input, output, true, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await;
    trim_skipped(result, &input, "untrim")
}

/// Applies one patch to a ROM while keeping both inputs untouched.
pub(crate) async fn patch_apply(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let patch_path = req
        .options
        .patch_file
        .clone()
        .ok_or_else(|| invalid_arg("patch file is required"))?;
    if crate::util::is_archive_path(&input) {
        return Err(invalid_arg(
            "archive inputs are not supported, extract the ROM first",
        ));
    }
    let open_path = patch_path.clone();
    let open_cancel = cancel.clone();
    let patch =
        tokio::task::spawn_blocking(move || crate::patch::Patch::open(&open_path, &open_cancel))
            .await??;
    let desired = output_or(&req, &input, &input, || {
        crate::patch::patched_output_path(&input, &patch_path)
    })?;
    if let Ok(identity) = FileIdentity::probe(&desired) {
        for (path, kind) in [(&input, "input ROM"), (&patch_path, "patch file")] {
            if FileIdentity::probe(path).is_ok_and(|source_identity| source_identity == identity) {
                return Err(invalid_arg(format!(
                    "{} is the {kind}; writing the output there would destroy it",
                    desired.display()
                )));
            }
        }
    }
    convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| crate::patch::patched_output_path(basis, &patch_path),
            operation: "patch.apply",
            verify: OutputVerify::None,
        },
        cancel,
        |source, output, cancel| async move {
            tokio::task::spawn_blocking(move || patch.apply(&source, &output, &cancel)).await?
        },
    )
    .await
}

/// A ROM that is already in the target state, or has no secure area to work
/// on, is a skip rather than a failure.
fn ntr_already_done(
    result: Result<RunResponse>,
    input: &std::path::Path,
    operation: &str,
    already: &str,
) -> Result<RunResponse> {
    let Err(err) = result else {
        return result;
    };
    let reason = match err.downcast_ref::<NtrError>() {
        Some(NtrError::AlreadyEncrypted | NtrError::AlreadyDecrypted) => already,
        Some(NtrError::NoSecureArea) => "no secure area",
        Some(NtrError::TooSmall) => "too small for a secure area",
        _ => return Err(err),
    };
    Ok(skipped_already_done(input, operation, reason, &err))
}

/// A ROM with nothing to trim or restore, or of another kind, is a skip
/// rather than a failure.
fn trim_skipped(result: Result<RunResponse>, input: &Path, operation: &str) -> Result<RunResponse> {
    let Err(err) = result else {
        return result;
    };
    let reason = match err.downcast_ref::<TrimError>() {
        Some(TrimError::AlreadyTrimmed) => "already trimmed",
        Some(TrimError::NothingToTrim) => "no padding to trim",
        Some(TrimError::NotTrimmed) => "already full size",
        Some(TrimError::UnknownCartridge) => "not a GBA or DS cartridge ROM",
        _ => return Err(err),
    };
    Ok(skipped_already_done(input, operation, reason, &err))
}

/// Reads `options.inputs` as a path list, rejecting an absent or empty one.
pub(crate) fn option_inputs(req: &RunRequest) -> Result<Vec<PathBuf>> {
    req.options
        .inputs
        .as_ref()
        .map(|inputs| {
            inputs
                .iter()
                .map(|input| match input {
                    WupTitleInputOption::Path(path) | WupTitleInputOption::Object { path, .. } => {
                        path.clone()
                    }
                })
                .collect::<Vec<PathBuf>>()
        })
        .filter(|inputs| !inputs.is_empty())
        .ok_or_else(|| invalid_arg("options.inputs must not be empty"))
}

/// Stages every input, stopping before the next extraction once `cancel`
/// fires so Ctrl-C does not wait for each remaining archive.
fn stage_inputs(
    inputs: &[PathBuf],
    exts: &[&str],
    cancel: &CancelToken,
) -> Result<Vec<crate::util::ResolvedInput>> {
    inputs
        .iter()
        .map(|path| {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            crate::util::resolve_input(path, exts, cancel)
        })
        .collect()
}

pub(crate) async fn nx_merge(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    // A folder without an explicit list is one game: every NSP or XCI, or
    // archive holding one, under it. Its absolute path names the output,
    // since `.` has no file name.
    let (inputs, game) = match req.input.clone() {
        Some(folder) if req.options.inputs.is_none() && folder.is_dir() => {
            // Earlier merges in the output directory are not part of a game.
            let output_dir = req.options.output_dir.as_deref();
            if output_dir
                .and_then(|dir| FileIdentity::probe(dir).ok())
                .is_some_and(|out| FileIdentity::probe(&folder).is_ok_and(|id| id == out))
            {
                return Err(invalid_arg(format!(
                    "{} is the output directory, not a game folder",
                    folder.display()
                )));
            }
            let max_depth = req.options.max_depth;
            let scan_folder = folder.clone();
            let scan_cancel = cancel.clone();
            let mut inputs = tokio::task::spawn_blocking(move || {
                crate::util::collect_inputs(&scan_folder, &game_scan(max_depth), &scan_cancel)
            })
            .await?
            .with_context(|| format!("scanning {}", folder.display()))?;
            // `absolute` keeps a trailing `..`, which has no file name either.
            let named = std::path::absolute(&folder)?;
            let named = if named.file_name().is_some() {
                named
            } else {
                folder.canonicalize()?
            };
            // Under a template, an output directory above the game, such as
            // the working directory it resolves against, holds the whole game.
            if let Some(out) = output_dir.and_then(|dir| dir.canonicalize().ok())
                && (req.options.output_template.is_none() || !location_under_root(&named, &out))
            {
                inputs.retain(|input| !location_under_root(input, &out));
            }
            if inputs.is_empty() {
                return Err(invalid_arg(format!(
                    "no NSP or XCI files found in {}",
                    folder.display()
                )));
            }
            (inputs, Some(named))
        }
        _ => (option_inputs(&req)?, None),
    };
    let format = match req.options.format.as_deref().unwrap_or("nsp") {
        "nsp" => NxMergeFormat::Nsp,
        "xci" => NxMergeFormat::Xci,
        other => return Err(invalid_arg(format!("invalid NX merge format {other:?}"))),
    };
    let (ext, media) = match format {
        NxMergeFormat::Nsp => ("nsp", "NSP"),
        NxMergeFormat::Xci => ("xci", "XCI"),
    };
    // The merge has many inputs but one record; the first one names it.
    let first = req.input.clone().unwrap_or_else(|| inputs[0].clone());
    let template = output_template(&req)?;
    let (keys, missing_keys) = nx_keys_for_run(&req, &first)?;
    let skip_space_check = req.options.skip_space_check.unwrap_or(false);
    // A template names the merge after the base game and every title the
    // inputs hold, so they are staged and read first, in a dry run too.
    let staged = match template {
        Some(template) => {
            fn nx_full(info: &InfoResult) -> Option<&NxFullInfo> {
                match info {
                    InfoResult::Nx(nx) => nx.full.as_ref(),
                    _ => None,
                }
            }
            let basis = game.as_deref().unwrap_or(&first);
            let options = info_options(&req, &first);
            let stage_list = inputs.clone();
            let stage_cancel = cancel.clone();
            let (staged, infos) = tokio::task::spawn_blocking(move || -> Result<_> {
                let staged = stage_inputs(&stage_list, MERGE_EXTS, &stage_cancel)?;
                // Without keys nothing is readable and the basename stands in.
                let infos: Vec<InfoResult> = staged
                    .iter()
                    .filter_map(|resolved| crate::info::read_info(resolved.path(), &options).ok())
                    .filter(|info| nx_full(info).is_some())
                    .collect();
                Ok((staged, infos))
            })
            .await??;
            let base = infos
                .iter()
                .find(|info| {
                    nx_full(info).is_some_and(|full| full.title_kind == CnmtTitleKind::Application)
                })
                .or(infos.first());
            let mut tokens = crate::util::TemplateTokens::new(base, basis, ext);
            // A game folder's name is whole; `file_stem` would cut a dotted
            // one.
            if let Some(name) = game
                .as_deref()
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
            {
                tokens.basename = name.to_string();
            }
            (tokens.latest_version, tokens.content_counts) =
                crate::util::template::nx_latest_version_and_counts(
                    infos
                        .iter()
                        .filter_map(nx_full)
                        .flat_map(NxFullInfo::title_entries),
                );
            let output =
                template_base(&req, basis).join(crate::util::apply_template(template, &tokens)?);
            // The game folder is an input too: a merge inside it would be
            // scanned as one by the next run.
            let guarded: Vec<PathBuf> = inputs.iter().chain(&game).cloned().collect();
            check_templated_set(&req, &guarded, [output.as_path()])?;
            Some((output, staged))
        }
        None => None,
    };
    let mut req = req;
    req.input = Some(first.clone());
    // The staged total is the only honest preflight: convert_op would only
    // size the first input.
    req.options.skip_space_check = Some(true);
    // Conflicts, plan lines and reports see the templated name as an
    // explicit output.
    let staged = match staged {
        Some((output, staged)) => {
            req.output = Some(output);
            req.options.output_template = None;
            Some(staged)
        }
        None => None,
    };
    let mut response = convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &first,
            derive: &|basis, _| {
                crate::nintendo::nx::derive_merged_path(game.as_deref().unwrap_or(basis), ext)
            },
            operation: "nx.merge",
            verify: OutputVerify::None,
        },
        cancel,
        |_input, output, cancel| async move {
            let staged = match staged {
                Some(staged) => staged,
                None => {
                    let stage_cancel = cancel.clone();
                    tokio::task::spawn_blocking(move || {
                        stage_inputs(&inputs, MERGE_EXTS, &stage_cancel)
                    })
                    .await??
                }
            };
            if !skip_space_check {
                preflight_space(
                    output.parent().unwrap_or(&output),
                    staged.iter().map(|r| file_len(r.path())).sum(),
                )?;
            }
            // `staged` owns the temp dirs the merge reads from; it must
            // outlive the merge future.
            let paths = staged
                .iter()
                .map(|resolved| resolved.path().to_path_buf())
                .collect();
            crate::nintendo::nx::merge_containers_async(
                paths, output, format, keys, progress, cancel,
            )
            .await
            .map_err(anyhow::Error::from)
        },
    )
    .await?;
    if let Some(RunData::Plan(line)) = &mut response.data {
        line.media = Some(media.to_string());
        line.missing_keys = missing_keys;
    }
    Ok(response)
}

/// Extracts the RomFS and ExeFS of every title in `options.inputs`. Each
/// target directory settles its own conflict decision before anything is
/// written, so one refused target fails the job with the others untouched.
pub(crate) async fn nx_extract(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    const OPERATION: &str = "nx.extract";
    let inputs = option_inputs(&req)?;
    let first = req.input.clone().unwrap_or_else(|| inputs[0].clone());
    let template = output_template(&req)?;
    let (romfs, exefs) = (
        req.options.romfs.unwrap_or(false),
        req.options.exefs.unwrap_or(false),
    );
    // Neither flag means both.
    let parts = NxExtractParts {
        romfs: romfs || !exefs,
        exefs: exefs || !romfs,
    };
    let policy = conflict_policy(&req)?;
    let (keys, missing_keys) = nx_keys_for_run(&req, &first)?;
    let started = Instant::now();
    let stage = || {
        let inputs = inputs.clone();
        let cancel = cancel.clone();
        tokio::task::spawn_blocking(move || stage_inputs(&inputs, EXTRACT_EXTS, &cancel))
    };
    // A template names the folder from the first staged input, so staging
    // comes first, before a keyless dry run too.
    let (output_dir, staged) = match template {
        Some(template) => {
            let staged = stage().await??;
            let dir = template_output_dir(&req, template, &first, staged[0].path()).await?;
            (dir, Some(staged))
        }
        None => (
            req.output
                .clone()
                .or_else(|| req.options.output_dir.clone())
                .unwrap_or_else(|| crate::nintendo::nx::derive_extract_dir(&first)),
            None,
        ),
    };
    // Without keys nothing can be read, so a dry run plans the output
    // directory the way nx.merge and nx.split plan theirs. The targets
    // below it need the keys to be named; only a non-directory in the way
    // is known, and every run fails on it.
    if req.dry_run && missing_keys.is_some() {
        // A link to a directory is fine; a dangling one fails like a file.
        if output_dir.symlink_metadata().is_ok() && !output_dir.is_dir() {
            return Err(invalid_arg(format!(
                "output path is not a directory: {}",
                output_dir.display()
            )));
        }
        let line = PlanLine {
            operation: OPERATION.to_string(),
            input: first,
            decision: PlanDecision::New,
            output: output_dir,
            media: None,
            missing_keys,
        };
        return Ok(plans_response(vec![line], progress, started));
    }

    // `staged` owns the temp dirs of archive inputs; it must outlive the
    // extraction the plan reads from.
    let staged = match staged {
        Some(staged) => staged,
        None => stage().await??,
    };
    let staged_paths: Vec<PathBuf> = staged
        .iter()
        .map(|resolved| resolved.path().to_path_buf())
        .collect();
    let plan_dir = output_dir.clone();
    let mut plan =
        tokio::task::spawn_blocking(move || plan_extract(&staged_paths, &plan_dir, parts, &keys))
            .await??;
    for warning in &plan.warnings {
        progress.warn(warning);
    }

    let decisions = plan
        .targets
        .iter()
        .map(|target| extract_decision(&target.dir, policy))
        .collect::<Result<Vec<_>>>()?;
    // An input that is a link into a target counts by where it points too.
    let real_inputs: Vec<PathBuf> = inputs
        .iter()
        .filter_map(|input| input.canonicalize().ok())
        .collect();
    for (target, decision) in plan.targets.iter().zip(&decisions) {
        if *decision == PlanDecision::Skip {
            continue;
        }
        let root = target
            .dir
            .canonicalize()
            .unwrap_or_else(|_| target.dir.clone());
        if inputs
            .iter()
            .chain(&real_inputs)
            .any(|input| location_under_root(input, &root))
        {
            return Err(invalid_arg(format!(
                "{} holds an input; extracting there would overwrite it",
                target.dir.display()
            )));
        }
        super::release::check_output_dir(&target.dir)?;
    }

    if req.dry_run {
        let plans = plan
            .targets
            .iter()
            .zip(decisions)
            .map(|(target, decision)| PlanLine {
                operation: OPERATION.to_string(),
                input: first.clone(),
                output: target.dir.clone(),
                decision,
                media: None,
                missing_keys: None,
            })
            .collect();
        return Ok(plans_response(plans, progress, started));
    }

    let skipped = settle_targets(&mut plan, decisions);
    let skipped_records = skipped
        .iter()
        .flat_map(|dir| skipped_response(&first, dir, OPERATION, None).records);
    if plan.targets.is_empty() {
        return Ok(extract_response(
            format!("Skipped existing {}", output_dir.display()),
            None,
            skipped_records.collect(),
            started,
        ));
    }
    if !req.options.skip_space_check.unwrap_or(false) {
        let total = plan
            .targets
            .iter()
            .fold(0u64, |sum, target| sum.saturating_add(target.bytes));
        preflight_space(&output_dir, total)?;
    }
    let dirs: Vec<PathBuf> = plan
        .targets
        .iter()
        .map(|target| target.dir.clone())
        .collect();
    let written = extract_planned_async(plan, progress, cancel).await?;
    let records = dirs
        .iter()
        .zip(written)
        .map(|(dir, bytes)| dir_op_record(&first, dir, OPERATION, bytes, started))
        .chain(skipped_records)
        .collect();
    Ok(extract_response(
        format!("Wrote {}", output_dir.display()),
        None,
        records,
        started,
    ))
}

/// Drops the targets decided `Skip`, returning their directories, and sets
/// `overwrite` on the rest: only a target that replaces an existing
/// directory is flagged, never a new one.
fn settle_targets(plan: &mut NxExtractPlan, decisions: Vec<PlanDecision>) -> Vec<PathBuf> {
    let mut skipped = Vec::new();
    let targets = std::mem::take(&mut plan.targets);
    for (mut target, decision) in targets.into_iter().zip(decisions) {
        if decision == PlanDecision::Skip {
            skipped.push(target.dir);
        } else {
            target.overwrite = decision == PlanDecision::Overwrite;
            plan.targets.push(target);
        }
    }
    skipped
}

/// A dry run's plan lines, streamed and answered as one `Plans` payload.
pub(crate) fn plans_response(
    plans: Vec<PlanLine>,
    progress: &dyn ProgressReporter,
    started: Instant,
) -> RunResponse {
    for line in &plans {
        progress.row(&RunRow::Plan(line.clone()));
    }
    let records = plans.iter().map(plan_record).collect();
    extract_response(
        "Dry run planned.".to_string(),
        Some(RunData::Plans(RunPlansData { plans })),
        records,
        started,
    )
}

/// What `policy` does with one extract target: a free path is new, an
/// occupied one follows the policy. Nothing is touched. Anything but an
/// empty directory counts as occupied, a dangling symlink included.
fn extract_decision(dir: &std::path::Path, policy: ConflictPolicy) -> Result<PlanDecision> {
    let occupied = match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() => std::fs::read_dir(dir)?.next().is_some(),
        Ok(_) => true,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(err) => return Err(err.into()),
    };
    Ok(if !occupied {
        PlanDecision::New
    } else if dir_conflict_write(dir, policy)? {
        PlanDecision::Overwrite
    } else {
        PlanDecision::Skip
    })
}

/// One response for all targets of an extract run.
pub(crate) fn extract_response(
    message: String,
    data: Option<RunData>,
    records: Vec<ReportRecord>,
    started: Instant,
) -> RunResponse {
    let mut response = RunResponse::ok(message, data);
    response.totals = Some(totals_for_records(&records, elapsed_ms(started)));
    response.records = records;
    response
}

/// Decrypts a Switch firmware folder or `.zip` into one `.dnsp`. The
/// structural checks run before planning so a dry run fails like a real one.
pub(crate) async fn nx_decrypt_firmware(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    if !input.is_dir() && !crate::util::fs::has_ext(&input, "zip") {
        return Err(invalid_arg(format!(
            "{} is neither a firmware folder nor a .zip",
            input.display()
        )));
    }
    tokio::task::spawn_blocking({
        let input = input.clone();
        let cancel = cancel.clone();
        move || crate::nintendo::nx::firmware::list_firmware(&input, &cancel)
    })
    .await??;
    let (keys, missing_keys) = nx_keys_for_run(&req, &input)?;
    let check_space = !req.options.skip_space_check.unwrap_or(false);
    let info = Arc::new(Mutex::new(None));
    let mut response = convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| crate::nintendo::nx::derive_firmware_path(basis),
            operation: "nx.decrypt_firmware",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| {
            let info = Arc::clone(&info);
            async move {
                let decrypted = crate::nintendo::nx::decrypt_firmware_async(
                    input,
                    output,
                    keys,
                    check_space,
                    progress,
                    cancel,
                )
                .await?;
                *info
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(decrypted);
                Ok(())
            }
        },
    )
    .await?;
    if let Some(RunData::Plan(line)) = &mut response.data {
        line.missing_keys = missing_keys;
    }
    if let Some(info) = info
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
    {
        response.message = format!(
            "Decrypted firmware {} ({} NCAs)",
            info.version, info.nca_count
        );
    }
    Ok(response)
}

pub(crate) async fn nx_split(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    if let Some(template) = output_template(&req)? {
        return nx_split_templated(&req, template, &input, progress, cancel).await;
    }
    let desired = req
        .output
        .clone()
        .or_else(|| req.options.output_dir.clone())
        .unwrap_or_else(|| crate::nintendo::nx::derive_split_dir(&input));
    let (keys, missing_keys) = nx_keys_for_run(&req, &input)?;
    // A single-title container is a skip, not a conversion. Counting titles
    // before staging and the space preflight keeps a plain NSP from being
    // extracted, or a full disk from turning the skip into an error; the
    // dry run settles it as a skipped record too. Undecidable inputs fall
    // through to the normal path, which surfaces the same error.
    if !crate::util::is_archive_path(&input) {
        match tokio::task::spawn_blocking({
            let input = input.clone();
            let keys = keys.clone();
            move || crate::nintendo::nx::plan_split(&input, &keys)
        })
        .await
        {
            // A split that proceeds replays the warnings itself; only the
            // skip path, which never reaches it, reports them here.
            Ok(Ok(plan)) if plan.is_single_title_skip() => {
                for warning in plan.warnings() {
                    progress.warn(warning);
                }
                return Ok(skipped_already_done(
                    &input,
                    "nx.split",
                    "single title",
                    &NxError::SingleTitle,
                ));
            }
            Ok(Ok(_)) => {}
            // Planning errors are re-raised by the split itself.
            Ok(Err(_)) => {}
            Err(join) => return Err(join.into()),
        }
    }
    let mut response = match dir_op(
        &req,
        &input,
        || Ok(desired),
        "nx.split",
        file_len,
        cancel,
        |source, output_dir, cancel| async move {
            let files = crate::nintendo::nx::split_container_async(
                source, output_dir, keys, progress, cancel,
            )
            .await?;
            Ok((files.iter().map(|p| file_len(p)).sum(), None))
        },
    )
    .await
    {
        Ok(response) => response,
        Err(err) => match err.downcast_ref::<NxError>() {
            Some(NxError::SingleTitle) => {
                return Ok(skipped_already_done(
                    &input,
                    "nx.split",
                    "single title",
                    &err,
                ));
            }
            _ => return Err(err),
        },
    };
    if let Some(RunData::Plan(line)) = &mut response.data {
        line.missing_keys = missing_keys;
    }
    Ok(response)
}

/// Splits `input` into one NSP per title, each named by `template` from
/// that title's own metadata under the template base. Every name and its
/// conflict is settled before anything is written, so a refused file fails
/// the job with nothing written and a skipped one keeps its target.
async fn nx_split_templated(
    req: &RunRequest,
    template: &str,
    input: &Path,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    const OPERATION: &str = "nx.split";
    let (keys, missing_keys) = nx_keys_for_run(req, input)?;
    let policy = conflict_policy(req)?;
    let started = Instant::now();
    let base = template_base(req, input);
    // `resolved` owns the temp dir of an archive input until the split ran.
    let resolved = stage_input(input, OPERATION, &cancel).await?;
    let source = staged_path(&resolved, input).to_path_buf();
    let options = info_options(req, input);
    let read = source.clone();
    let (planned, info) = tokio::task::spawn_blocking(move || {
        let planned = crate::nintendo::nx::plan_split(&read, &keys);
        let info = planned
            .is_ok()
            .then(|| crate::info::read_info(&read, &options).ok())
            .flatten();
        (planned, info)
    })
    .await?;
    let plan = match planned {
        Ok(plan) => plan,
        // Without keys no title can be named, so the dry run plans the
        // folder the titles go to.
        Err(_) if req.dry_run && missing_keys.is_some() => {
            let line = PlanLine {
                operation: OPERATION.to_string(),
                input: input.to_path_buf(),
                decision: PlanDecision::New,
                output: base,
                media: None,
                missing_keys,
            };
            return Ok(plans_response(vec![line], progress, started));
        }
        Err(err) => return Err(err.into()),
    };
    let plan = match settle_plan(plan, input, progress) {
        Err(NxError::SingleTitle) => {
            return Ok(skipped_already_done(
                input,
                OPERATION,
                "single title",
                &NxError::SingleTitle,
            ));
        }
        plan => plan?,
    };

    let full = match &info {
        Some(InfoResult::Nx(nx)) => nx.full.as_ref(),
        _ => None,
    };
    let controls: Vec<_> = full
        .into_iter()
        .flat_map(|full| {
            std::iter::once((full.application_title_id, full.title_kind, &full.control)).chain(
                full.related_titles
                    .iter()
                    .map(|r| (r.title_id, r.kind, &r.control)),
            )
        })
        .filter_map(|(id, kind, control)| Some((id, kind, control.as_ref()?)))
        .collect();
    let mut targets = Vec::new();
    for (title_id, title) in plan.titles() {
        let base_id = title.and_then(|t| t.base_id).unwrap_or(title_id);
        let own = controls
            .iter()
            .find(|(id, ..)| *id == title_id)
            .map(|(.., control)| *control);
        let base_game = controls
            .iter()
            .find(|(id, kind, _)| *id == base_id && *kind == CnmtTitleKind::Application)
            .map(|(.., control)| *control);
        let mut tokens = nx_title_tokens(
            Some(NxFullInfo {
                application_title_id: title_id,
                title_version: title.map_or(0, |t| t.version),
                title_kind: title.map_or(CnmtTitleKind::Unknown, |t| {
                    CnmtTitleKind::from_byte(t.content_type)
                }),
                base_application_id: title.and_then(|t| t.base_id),
                control: own.or(base_game).cloned(),
                ..NxFullInfo::default()
            }),
            &source,
            "nsp",
        );
        // A title without its own NACP borrows the base game's name only.
        if own.is_none() {
            tokens.display_version = None;
        }
        targets.push((title_id, base.join(apply_template(template, &tokens)?)));
    }
    check_templated_set(
        req,
        &[input.to_path_buf()],
        targets.iter().map(|(_, path)| path.as_path()),
    )?;
    let decisions = targets
        .iter()
        .map(|(_, path)| files_decision([path.as_path()], policy))
        .collect::<Result<Vec<_>>>()?;
    for ((_, path), decision) in targets.iter().zip(&decisions) {
        if *decision != PlanDecision::Skip {
            super::release::check_output(path, false)?;
        }
    }

    if req.dry_run {
        let plans = targets
            .into_iter()
            .zip(decisions)
            .map(|((_, output), decision)| PlanLine {
                operation: OPERATION.to_string(),
                input: input.to_path_buf(),
                output,
                decision,
                media: None,
                missing_keys: missing_keys.clone(),
            })
            .collect();
        return Ok(plans_response(plans, progress, started));
    }

    let mut records = Vec::new();
    let mut names = BTreeMap::new();
    for ((title_id, path), decision) in targets.into_iter().zip(decisions) {
        if decision == PlanDecision::Skip {
            records.extend(skipped_response(input, &path, OPERATION, None).records);
        } else {
            names.insert(title_id, path);
        }
    }
    if names.is_empty() {
        return Ok(extract_response(
            format!("Skipped existing files in {}", base.display()),
            None,
            records,
            started,
        ));
    }
    if !req.options.skip_space_check.unwrap_or(false) {
        preflight_space(&base, file_len(&source))?;
    }
    let written = split_planned_async(plan, base, Some(names), progress, cancel).await?;
    records.extend(
        written
            .iter()
            .map(|path| dir_op_record(input, path, OPERATION, file_len(path), started)),
    );
    Ok(extract_response(
        format!("Split into {} files", written.len()),
        None,
        records,
        started,
    ))
}

pub(crate) async fn ctr_bundle(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let inputs = option_inputs(&req)?;
    let plan = crate::nintendo::ctr::bundle::plan_bundle(&inputs)
        .map_err(|e| invalid_arg(e.to_string()))?;
    // The bundle has many inputs but one record; the first one names it.
    let mut req = req;
    let first = req.input.clone().unwrap_or_else(|| inputs[0].clone());
    req.input = Some(first.clone());
    let (basis, kind) = (plan.members[0].clone(), plan.kind);
    // A templated name is resolved here so the extension check below sees it.
    if output_template(&req)?.is_some() {
        // Tokens read the main ROM, which also names the default bundle.
        let output = output_or(&req, &first, &basis, || {
            crate::nintendo::ctr::bundle::derive_bundle_path(&basis, kind)
        })?;
        req.output = Some(output);
        req.options.output_template = None;
    }
    // Check the extension before planning so a dry run and the conflict
    // handling see the rejection too, not only the real write.
    if let Some(output) = &req.output {
        plan.check_output_extension(output)
            .map_err(|e| invalid_arg(e.to_string()))?;
    }
    let mut response = convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &first,
            derive: &|_, _| crate::nintendo::ctr::bundle::derive_bundle_path(&basis, kind),
            operation: "ctr.bundle",
            verify: OutputVerify::None,
        },
        cancel,
        |_, output, cancel| async move {
            crate::nintendo::ctr::bundle::bundle_async(plan, output, progress, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await?;
    if let Some(RunData::Plan(line)) = &mut response.data {
        line.media = Some(kind.ext().to_uppercase());
    }
    Ok(response)
}

pub(crate) async fn ctr_unbundle(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let user_input = input.clone();
    dir_op(
        &req,
        &input,
        || {
            Ok(req
                .output
                .clone()
                .or_else(|| req.options.output_dir.clone())
                .unwrap_or_else(|| crate::nintendo::ctr::bundle::derive_unbundle_dir(&input)))
        },
        "ctr.unbundle",
        file_len,
        cancel,
        |source, output_dir, cancel| async move {
            let files = crate::nintendo::ctr::bundle::unbundle_async(
                source, user_input, output_dir, progress, cancel,
            )
            .await?;
            Ok((files.iter().map(|p| file_len(p)).sum(), None))
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::super::run_json;
    use crate::nintendo::nx::test_fixtures::{TEST_HEADER_KEY, TEST_KAK_APPLICATION_00};
    use crate::runner::models::ProgressEvent;
    use crate::util::CancelToken;
    use serde_json::json;

    /// The synthetic key set the test containers are built with, written as
    /// a keys file so the runner loads it like a user's `prod.keys`.
    fn write_keys_file(dir: &std::path::Path) -> std::path::PathBuf {
        let path = dir.join("prod.keys");
        std::fs::write(
            &path,
            format!(
                "header_key = {}\nkey_area_key_application_00 = {}\n",
                hex::encode(TEST_HEADER_KEY),
                hex::encode(TEST_KAK_APPLICATION_00)
            ),
        )
        .unwrap();
        path
    }

    /// Four encrypted NCAs: the SystemUpdate meta, the version data title
    /// with its metadata, and one program.
    fn firmware_files() -> Vec<(String, Vec<u8>)> {
        use crate::nintendo::nx::models::nca::{CONTENT_TYPE_DATA, CONTENT_TYPE_PROGRAM};
        use crate::nintendo::nx::test_fixtures::{
            build_meta_nca, build_nca, noise, pfs0_section, romfs_image, romfs_section,
        };

        let name = |byte: u8, suffix: &str| format!("{}{suffix}", hex::encode([byte; 16]));
        let mut sysver = vec![0u8; 0x100];
        sysver[..3].copy_from_slice(&[23, 0, 1]);
        sysver[0x68..0x6E].copy_from_slice(b"23.0.1");
        let update_meta = build_meta_nca(0x0100_0000_0000_0816, 0x1700_0100, 0x03, &[[0x44; 16]]);
        let data_meta = build_meta_nca(0x0100_0000_0000_0809, 0x1700_0100, 0x02, &[[0x99; 16]]);
        let data = build_nca(
            CONTENT_TYPE_DATA,
            0x0100_0000_0000_0809,
            [0; 16],
            &[romfs_section(&romfs_image(&[("file", sysver)]).0)],
        );
        let program = build_nca(
            CONTENT_TYPE_PROGRAM,
            0x0100_0000_0000_0801,
            [0; 16],
            &[pfs0_section(&[("main".into(), noise(0x3000, 7))])],
        );
        vec![
            (name(0xee, ".nca"), program),
            (name(0x22, ".cnmt.nca"), update_meta),
            (name(0x99, ".nca"), data),
            (name(0x44, ".cnmt.nca"), data_meta),
        ]
    }

    #[tokio::test]
    async fn nx_decrypt_firmware_writes_a_dnsp_for_a_folder_and_a_zip() {
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let keys = write_keys_file(dir.path());
        let files = firmware_files();
        let folder_root = dir.path().join("folder");
        let zip_root = dir.path().join("zip");
        let folder = folder_root.join("Firmware 23.0.1");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&zip_root).unwrap();
        for (name, data) in &files {
            std::fs::write(folder.join(name), data).unwrap();
        }
        let zip_path = zip_root.join("Firmware 23.0.1.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        for (name, data) in &files {
            zip.start_file(name.as_str(), zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();

        for (input, dnsp) in [
            (&folder, folder_root.join("Firmware 23.0.1.dnsp")),
            (&zip_path, zip_root.join("Firmware 23.0.1.dnsp")),
        ] {
            let req = json!({
                "operation": "nx.decrypt_firmware",
                "input": input,
                "options": { "keys": keys }
            });
            let res = run_json(&req.to_string(), CancelToken::new()).await;
            assert!(res.ok, "{input:?}: {res:?}");
            assert!(dnsp.is_file(), "{dnsp:?}");
            assert!(res.message.contains("23.0.1"), "{}", res.message);
            assert!(res.message.contains("4 NCAs"), "{}", res.message);
        }
    }

    #[tokio::test]
    async fn nx_decrypt_firmware_rejects_a_plain_file_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("Firmware.nca");
        std::fs::write(&input, b"x").unwrap();

        let req = json!({ "operation": "nx.decrypt_firmware", "input": input });
        let res = run_json(&req.to_string(), CancelToken::new()).await;

        assert!(!res.ok, "{res:?}");
        assert_eq!(res.code, "invalid_argument", "{res:?}");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn single_title_nsp_is_a_skipped_record_with_plan_warnings() {
        use crate::nintendo::nx::models::cnmt::CNMT_TYPE_APPLICATION;
        use crate::nintendo::nx::test_fixtures::{build_meta_nca, build_test_nsp};

        let meta = build_meta_nca(
            0x0100_5151_0000_0000,
            0,
            CNMT_TYPE_APPLICATION,
            &[[0x77; 16]],
        );
        let files = vec![
            (format!("{}.cnmt.nca", hex::encode([0x66; 16])), meta),
            (
                format!("{}.nca", hex::encode([0x77; 16])),
                vec![0xAB; 0x800],
            ),
            // No CNMT references this NCA and its header is unreadable, so
            // planning warns about it; the warning must reach the run even
            // though the split itself is skipped.
            (format!("{}.nca", hex::encode([0x99; 16])), vec![0u8; 0x400]),
        ];
        let dir = tempfile::tempdir().unwrap();
        let nsp_path = dir.path().join("single.nsp");
        std::fs::write(&nsp_path, build_test_nsp(&files)).unwrap();
        let keys = write_keys_file(dir.path());
        let req = json!({
            "operation": "nx.split",
            "input": nsp_path,
            "options": { "keys": keys }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert_eq!(res.records.len(), 1, "{res:?}");
        assert_eq!(res.records[0].status, crate::util::FileStatus::Skipped);
        assert!(
            res.records[0]
                .error
                .as_deref()
                .is_some_and(|error| error.contains("single title")),
            "{res:?}"
        );
        assert!(
            res.events.iter().any(|event| matches!(
                event,
                ProgressEvent::Warn { message } if message.contains(&hex::encode([0x99; 16]))
            )),
            "{res:?}"
        );
        // Nothing was written: the skip leaves no split directory behind.
        assert!(!dir.path().join("single_split").exists());
    }

    const SPLIT_APP: u64 = 0x0100_5252_0000_0000;

    /// `super.nsp` in `dir`: a base, its update and one DLC, without NACPs.
    fn write_super_nsp(dir: &std::path::Path) -> std::path::PathBuf {
        use crate::nintendo::nx::models::cnmt::{
            CNMT_TYPE_ADD_ON_CONTENT, CNMT_TYPE_APPLICATION, CNMT_TYPE_PATCH,
        };
        use crate::nintendo::nx::test_fixtures::{build_meta_nca, build_test_nsp};

        let mut files = Vec::new();
        for (n, title_id, version, kind) in [
            (1u8, SPLIT_APP, 0, CNMT_TYPE_APPLICATION),
            (2, SPLIT_APP | 0x800, 65536, CNMT_TYPE_PATCH),
            (3, SPLIT_APP + 0x1001, 0, CNMT_TYPE_ADD_ON_CONTENT),
        ] {
            files.push((
                format!("{}.cnmt.nca", hex::encode([n; 16])),
                build_meta_nca(title_id, version, kind, &[[0x10 + n; 16]]),
            ));
            files.push((
                format!("{}.nca", hex::encode([0x10 + n; 16])),
                vec![0xAB; 0x800],
            ));
        }
        let nsp = dir.join("super.nsp");
        std::fs::write(&nsp, build_test_nsp(&files)).unwrap();
        nsp
    }

    async fn run_split(
        nsp: &std::path::Path,
        options: serde_json::Value,
        dry_run: bool,
    ) -> crate::runner::models::RunResponse {
        let req = json!({
            "operation": "nx.split",
            "input": nsp,
            "dry_run": dry_run,
            "options": options,
        });
        run_json(&req.to_string(), CancelToken::new()).await
    }

    /// A recursive run keeps every line of a child that plans several files,
    /// so an overwrite among them still shows, and streams each once.
    #[tokio::test]
    async fn a_recursive_nx_split_template_keeps_every_plan_line() {
        use crate::runner::models::{RunData, RunRow};
        use crate::util::{PlanDecision, ProgressReporter};
        use std::sync::atomic::{AtomicUsize, Ordering};
        #[derive(Default)]
        struct PlanRows(AtomicUsize);
        impl ProgressReporter for PlanRows {
            fn start(&self, _: u64, _: &str) {}
            fn inc(&self, _: u64) {}
            fn finish(&self) {}
            fn row(&self, row: &RunRow) {
                if matches!(row, RunRow::Plan(_)) {
                    self.0.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let keys = write_keys_file(dir.path());
        let games = dir.path().join("games");
        let out = dir.path().join("out");
        std::fs::create_dir(&games).unwrap();
        std::fs::create_dir(&out).unwrap();
        write_super_nsp(&games);
        let taken = out.join(format!("{SPLIT_APP:016X}.nsp"));
        std::fs::write(&taken, b"old").unwrap();
        let req = serde_json::from_value(json!({
            "operation": "nx.split",
            "input": games,
            "dry_run": true,
            "options": {
                "recursive": true,
                "keys": keys,
                "output_dir": out,
                "output_template": "{titleId}.{ext}",
                "on_conflict": "overwrite"
            }
        }))
        .unwrap();
        let rows = PlanRows::default();

        let res = crate::runner::run_request(req, &rows, CancelToken::new())
            .await
            .unwrap();

        let Some(RunData::Plans(data)) = res.data else {
            panic!("expected plan lines: {res:?}");
        };
        assert_eq!(data.plans.len(), 3, "{:?}", data.plans);
        let replaced: Vec<_> = data
            .plans
            .iter()
            .filter(|line| line.decision == PlanDecision::Overwrite)
            .map(|line| line.output.as_path())
            .collect();
        assert_eq!(replaced, [taken.as_path()]);
        assert_eq!(rows.0.load(Ordering::Relaxed), 3);
    }

    #[tokio::test]
    async fn nx_split_template_refuses_two_titles_or_the_input_on_one_name() {
        let dir = tempfile::tempdir().unwrap();
        let nsp = write_super_nsp(dir.path());
        let keys = write_keys_file(dir.path());
        let before = std::fs::read(&nsp).unwrap();
        let out = dir.path().join("out");

        let res = run_split(
            &nsp,
            json!({ "keys": keys, "output_dir": out, "output_template": "game.{ext}" }),
            false,
        )
        .await;
        assert!(!res.ok && res.message.contains("two titles"), "{res:?}");
        assert!(!out.exists());

        // The input's name ignoring case is the input on a case-insensitive
        // volume. A case-sensitive one keeps them apart, so there the titles
        // only collide with each other.
        let folds_case = dir.path().join("SUPER.nsp").exists();
        let res = run_split(
            &nsp,
            json!({
                "keys": keys,
                "output_dir": dir.path(),
                "output_template": "SUPER.{ext}",
                "on_conflict": "overwrite"
            }),
            false,
        )
        .await;
        let refusal = if folds_case {
            "the input"
        } else {
            "two titles"
        };
        assert!(!res.ok && res.message.contains(refusal), "{res:?}");
        assert_eq!(std::fs::read(&nsp).unwrap(), before);
    }

    #[tokio::test]
    async fn nx_split_template_decides_each_file_on_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let nsp = write_super_nsp(dir.path());
        let keys = write_keys_file(dir.path());
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        let name = |id: u64| format!("{id:016X}.nsp");
        let existing = out.join(name(SPLIT_APP));
        std::fs::write(&existing, b"keep").unwrap();
        let options = |policy: &str| {
            json!({
                "keys": keys,
                "output_dir": out,
                "output_template": "{titleId}.{ext}",
                "on_conflict": policy
            })
        };

        let res = run_split(&nsp, options("error"), false).await;
        assert!(!res.ok, "{res:?}");
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);

        let res = run_split(&nsp, options("skip"), true).await;
        let decision = |id: u64, decision: &str| (name(id), decision.to_string());
        assert_eq!(
            plan_decisions(&res),
            [
                decision(SPLIT_APP, "Skip"),
                decision(SPLIT_APP | 0x800, "New"),
                decision(SPLIT_APP + 0x1001, "New"),
            ]
        );
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);

        let res = run_split(&nsp, options("skip"), false).await;
        assert!(res.ok, "{res:?}");
        assert_eq!(std::fs::read(&existing).unwrap(), b"keep");
        for id in [SPLIT_APP | 0x800, SPLIT_APP + 0x1001] {
            assert!(out.join(name(id)).is_file(), "{res:?}");
        }
        let skipped = res
            .records
            .iter()
            .filter(|record| record.status == crate::util::FileStatus::Skipped)
            .count();
        assert_eq!((res.records.len(), skipped), (3, 1), "{res:?}");
    }

    #[tokio::test]
    async fn multi_title_split_reports_each_plan_warning_once() {
        use crate::nintendo::nx::models::cnmt::CNMT_TYPE_APPLICATION;
        use crate::nintendo::nx::test_fixtures::{build_meta_nca, build_test_nsp};

        let mut files = Vec::new();
        for n in [1u8, 2] {
            files.push((
                format!("{}.cnmt.nca", hex::encode([n; 16])),
                build_meta_nca(
                    0x0100_0000_0000_0000 + u64::from(n) * 0x1000,
                    0,
                    CNMT_TYPE_APPLICATION,
                    &[[0x10 + n; 16]],
                ),
            ));
            files.push((
                format!("{}.nca", hex::encode([0x10 + n; 16])),
                vec![0xAB; 0x800],
            ));
        }
        files.push((format!("{}.nca", hex::encode([0x99; 16])), vec![0u8; 0x400]));
        let dir = tempfile::tempdir().unwrap();
        let nsp = dir.path().join("multi.nsp");
        std::fs::write(&nsp, build_test_nsp(&files)).unwrap();
        let keys = write_keys_file(dir.path());
        let req = json!({
            "operation": "nx.split",
            "input": nsp,
            "options": { "keys": keys }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let warned = res
            .events
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    ProgressEvent::Warn { message } if message.contains(&hex::encode([0x99; 16]))
                )
            })
            .count();
        assert_eq!(warned, 1, "{res:?}");
    }

    #[test]
    fn merge_staging_stops_once_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let inputs: Vec<std::path::PathBuf> = ["a.nsp", "b.nsp"]
            .iter()
            .map(|name| {
                let path = dir.path().join(name);
                std::fs::write(&path, b"nsp").unwrap();
                path
            })
            .collect();
        let token = CancelToken::new();
        assert_eq!(
            super::stage_inputs(&inputs, &["nsp"], &token)
                .unwrap()
                .len(),
            2
        );
        token.cancel();
        let err = super::stage_inputs(&inputs, &["nsp"], &token).unwrap_err();
        assert!(crate::runner::is_cancelled_error(&err));
    }

    #[tokio::test]
    async fn nx_merge_stages_archive_inputs() {
        use crate::nintendo::nx::models::cnmt::CNMT_TYPE_APPLICATION;
        use crate::nintendo::nx::test_fixtures::{build_meta_nca, build_test_nsp};
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let keys = write_keys_file(dir.path());
        let mut inputs = Vec::new();
        for (n, title) in [(1u8, 0x0100_AAAA_0000_0000u64), (2, 0x0100_BBBB_0000_0000)] {
            let meta = build_meta_nca(title, 0, CNMT_TYPE_APPLICATION, &[[0x10 + n; 16]]);
            let nsp = build_test_nsp(&[
                (format!("{}.cnmt.nca", hex::encode([n; 16])), meta),
                (
                    format!("{}.nca", hex::encode([0x10 + n; 16])),
                    vec![0xAB; 0x800],
                ),
            ]);
            let archive = dir.path().join(format!("title{n}.zip"));
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
            let opts: zip::write::SimpleFileOptions = zip::write::FileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            zip.start_file(format!("title{n}.nsp"), opts).unwrap();
            zip.write_all(&nsp).unwrap();
            zip.finish().unwrap();
            inputs.push(archive);
        }
        let output = dir.path().join("merged.nsp");
        let req = json!({
            "operation": "nx.merge",
            "input": inputs[0],
            "output": output,
            "options": { "inputs": inputs, "keys": keys }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let merged = std::fs::read(&output).unwrap();
        let names = crate::nintendo::nx::models::Pfs0::read(&mut std::io::Cursor::new(&merged))
            .unwrap()
            .files
            .into_iter()
            .map(|file| file.name)
            .collect::<Vec<_>>();
        // Both archives' contents were staged and merged.
        assert_eq!(names.len(), 4, "{names:?}");
    }

    /// A one-title NSP: a meta NCA plus the program NCA it references.
    fn merge_fixture_nsp(
        meta_id: u8,
        content_id: u8,
        title_id: u64,
        title_type: u8,
        version: u32,
    ) -> Vec<u8> {
        use crate::nintendo::nx::test_fixtures::{build_meta_nca, build_test_nsp};
        build_test_nsp(&[
            (
                format!("{}.cnmt.nca", hex::encode([meta_id; 16])),
                build_meta_nca(title_id, version, title_type, &[[content_id; 16]]),
            ),
            (
                format!("{}.nca", hex::encode([content_id; 16])),
                vec![0xAB; 0x800],
            ),
        ])
    }

    /// `base/` with `Game A` (a valid base plus update), `Game B` (an NSP of
    /// garbage) and a valid loose `loose.nsp` that is not part of any game.
    fn merge_batch_base(dir: &std::path::Path) -> std::path::PathBuf {
        use crate::nintendo::nx::models::cnmt::{CNMT_TYPE_APPLICATION, CNMT_TYPE_PATCH};

        let base = dir.join("base");
        let game_a = base.join("Game A");
        let game_b = base.join("Game B");
        std::fs::create_dir_all(&game_a).unwrap();
        std::fs::create_dir_all(&game_b).unwrap();
        std::fs::write(
            game_a.join("base.nsp"),
            merge_fixture_nsp(1, 0x11, 0x0100_AAAA_0000_0000, CNMT_TYPE_APPLICATION, 0),
        )
        .unwrap();
        std::fs::write(
            game_a.join("update.nsp"),
            merge_fixture_nsp(2, 0x22, 0x0100_AAAA_0000_0800, CNMT_TYPE_PATCH, 1),
        )
        .unwrap();
        std::fs::write(game_b.join("broken.nsp"), vec![0xEE; 0x400]).unwrap();
        std::fs::write(
            base.join("loose.nsp"),
            merge_fixture_nsp(3, 0x33, 0x0100_CCCC_0000_0000, CNMT_TYPE_APPLICATION, 0),
        )
        .unwrap();
        base
    }

    fn all_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                out.extend(all_files(&path));
            } else {
                out.push(path);
            }
        }
        out
    }

    fn assert_is_pfs0(path: &std::path::Path) {
        let blob = std::fs::read(path).unwrap();
        crate::nintendo::nx::models::Pfs0::read(&mut std::io::Cursor::new(&blob)).unwrap();
    }

    fn pfs0_entry_count(path: &std::path::Path) -> usize {
        let blob = std::fs::read(path).unwrap();
        crate::nintendo::nx::models::Pfs0::read(&mut std::io::Cursor::new(&blob))
            .unwrap()
            .files
            .len()
    }

    fn record_for<'a>(
        res: &'a crate::runner::models::RunResponse,
        game: &str,
    ) -> &'a crate::util::ReportRecord {
        let hits: Vec<_> = res
            .records
            .iter()
            .filter(|r| r.input_path.contains(game) || r.output_path.contains(game))
            .collect();
        assert_eq!(hits.len(), 1, "{game}: {res:?}");
        hits[0]
    }

    async fn run_merge_batch(
        base: &std::path::Path,
        keys: &std::path::Path,
        extra: serde_json::Value,
    ) -> crate::runner::models::RunResponse {
        let mut options = json!({ "recursive": true, "keys": keys });
        options
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let req = json!({ "operation": "nx.merge", "input": base, "options": options });
        run_json(&req.to_string(), CancelToken::new()).await
    }

    #[tokio::test]
    async fn nx_merge_recursive_merges_each_game_folder_and_isolates_failures() {
        let dir = tempfile::tempdir().unwrap();
        let keys = write_keys_file(dir.path());
        let base = merge_batch_base(dir.path());

        let res = run_merge_batch(&base, &keys, json!({})).await;

        assert_eq!(res.code, "partial_failure", "{res:?}");
        assert_eq!(res.records.len(), 2, "{res:?}");
        let merged = base.join("Game A (Merged).nsp");
        assert_is_pfs0(&merged);
        let a = record_for(&res, "Game A");
        assert_eq!(a.status, crate::util::FileStatus::Ok, "{res:?}");
        assert_eq!(
            record_for(&res, "Game B").status,
            crate::util::FileStatus::Failed,
            "{res:?}"
        );
        assert!(!base.join("Game B (Merged).nsp").exists());
        assert!(!base.join("loose (Merged).nsp").exists());
        assert!(
            all_files(dir.path())
                .iter()
                .all(|p| !p.to_string_lossy().contains("loose (Merged)")),
            "loose.nsp is not a game"
        );
    }

    #[tokio::test]
    async fn nx_merge_recursive_rerun_skips_games_already_merged() {
        let dir = tempfile::tempdir().unwrap();
        let keys = write_keys_file(dir.path());
        let base = merge_batch_base(dir.path());
        let first = run_merge_batch(&base, &keys, json!({})).await;
        let merged = base.join("Game A (Merged).nsp");
        assert_eq!(
            record_for(&first, "Game A").status,
            crate::util::FileStatus::Ok,
            "{first:?}"
        );
        let before = std::fs::read(&merged).unwrap();

        let second = run_merge_batch(&base, &keys, json!({})).await;

        assert_eq!(
            record_for(&second, "Game A").status,
            crate::util::FileStatus::Skipped,
            "{second:?}"
        );
        assert_eq!(std::fs::read(&merged).unwrap(), before);

        // Without the broken game, a rerun that only skips passes.
        std::fs::remove_dir_all(base.join("Game B")).unwrap();
        let third = run_merge_batch(&base, &keys, json!({})).await;

        assert!(third.ok, "{third:?}");
        assert_eq!(
            record_for(&third, "Game A").status,
            crate::util::FileStatus::Skipped,
            "{third:?}"
        );
        assert_eq!(std::fs::read(&merged).unwrap(), before);
    }

    #[tokio::test]
    async fn nx_merge_recursive_writes_into_output_dir_and_does_not_treat_it_as_a_game() {
        let dir = tempfile::tempdir().unwrap();
        let keys = write_keys_file(dir.path());
        let base = merge_batch_base(dir.path());
        let out = base.join("merged");
        std::fs::create_dir(&out).unwrap();
        std::fs::write(out.join("X (Merged).nsp"), b"earlier output").unwrap();

        let res = run_merge_batch(&base, &keys, json!({ "output_dir": out })).await;

        // Game A and Game B only: the output directory ran as no game.
        assert_eq!(res.records.len(), 2, "{res:?}");
        assert!(
            res.records
                .iter()
                .all(|r| !std::path::Path::new(&r.input_path).starts_with(&out)),
            "{res:?}"
        );
        assert_is_pfs0(&out.join("Game A (Merged).nsp"));
        assert!(!base.join("Game A (Merged).nsp").exists());
        assert!(
            all_files(dir.path())
                .iter()
                .all(|p| !p.to_string_lossy().contains("merged (Merged)")),
            "{res:?}"
        );
        assert_eq!(
            std::fs::read(out.join("X (Merged).nsp")).unwrap(),
            b"earlier output"
        );
    }

    #[tokio::test]
    async fn nx_merge_game_folder_input_merges_it_as_one_game() {
        use crate::nintendo::nx::models::cnmt::CNMT_TYPE_ADD_ON_CONTENT;

        let dir = tempfile::tempdir().unwrap();
        let keys = write_keys_file(dir.path());
        let base = merge_batch_base(dir.path());
        let dlc = base.join("Game A").join("DLC");
        std::fs::create_dir(&dlc).unwrap();
        std::fs::write(
            dlc.join("dlc.nsp"),
            merge_fixture_nsp(4, 0x44, 0x0100_AAAA_0000_1001, CNMT_TYPE_ADD_ON_CONTENT, 0),
        )
        .unwrap();
        let req = json!({
            "operation": "nx.merge",
            "input": base.join("Game A"),
            "options": { "keys": keys }
        });

        let res = run_json(&req.to_string(), CancelToken::new()).await;

        assert!(res.ok, "{res:?}");
        // Base, update and the nested DLC: two NCAs each.
        assert_eq!(pfs0_entry_count(&base.join("Game A (Merged).nsp")), 6);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn nx_merge_recursive_does_not_follow_a_linked_subfolder() {
        use crate::nintendo::nx::models::cnmt::CNMT_TYPE_APPLICATION;

        let dir = tempfile::tempdir().unwrap();
        let keys = write_keys_file(dir.path());
        let base = merge_batch_base(dir.path());
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::write(
            elsewhere.join("game.nsp"),
            merge_fixture_nsp(5, 0x55, 0x0100_DDDD_0000_0000, CNMT_TYPE_APPLICATION, 0),
        )
        .unwrap();
        std::os::unix::fs::symlink(&elsewhere, base.join("Linked")).unwrap();

        let res = run_merge_batch(&base, &keys, json!({})).await;

        assert_eq!(res.records.len(), 2, "{res:?}");
        assert!(
            res.records
                .iter()
                .all(|record| !record.input_path.contains("Linked")),
            "{res:?}"
        );
        assert!(!base.join("Linked (Merged).nsp").exists());
    }

    #[tokio::test]
    async fn nx_merge_recursive_report_has_one_row_per_game() {
        let dir = tempfile::tempdir().unwrap();
        let keys = write_keys_file(dir.path());
        let base = merge_batch_base(dir.path());
        let report = dir.path().join("report.csv");

        run_merge_batch(&base, &keys, json!({ "report": report })).await;

        let csv = std::fs::read_to_string(&report).unwrap();
        let rows: Vec<&str> = csv
            .lines()
            .filter(|line| line.contains(&*base.to_string_lossy()))
            .collect();
        assert_eq!(rows.len(), 2, "{csv}");
        for game in ["Game A", "Game B"] {
            assert!(rows.iter().any(|row| row.contains(game)), "{game}: {csv}");
        }
    }

    fn write_zip_member(path: &std::path::Path, name: &str, data: &[u8]) {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        let opts: zip::write::SimpleFileOptions =
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zip.start_file(name, opts).unwrap();
        zip.write_all(data).unwrap();
        zip.finish().unwrap();
    }

    #[tokio::test]
    async fn nx_merge_recursive_ignores_a_folder_of_unrelated_archives() {
        let dir = tempfile::tempdir().unwrap();
        let keys = write_keys_file(dir.path());
        let base = merge_batch_base(dir.path());
        std::fs::remove_dir_all(base.join("Game B")).unwrap();
        let extras = base.join("Extras");
        std::fs::create_dir(&extras).unwrap();
        write_zip_member(&extras.join("manual.zip"), "manual.txt", b"no container");

        let res = run_merge_batch(&base, &keys, json!({})).await;

        assert!(res.ok, "{res:?}");
        assert_eq!(res.records.len(), 1, "{res:?}");
        assert_eq!(
            record_for(&res, "Game A").status,
            crate::util::FileStatus::Ok,
            "{res:?}"
        );
    }

    #[tokio::test]
    async fn nx_merge_recursive_merges_a_game_folder_holding_only_an_archive() {
        use crate::nintendo::nx::models::cnmt::CNMT_TYPE_APPLICATION;

        let dir = tempfile::tempdir().unwrap();
        let keys = write_keys_file(dir.path());
        let base = merge_batch_base(dir.path());
        std::fs::remove_dir_all(base.join("Game B")).unwrap();
        let zipped = base.join("Game Z");
        std::fs::create_dir(&zipped).unwrap();
        write_zip_member(
            &zipped.join("game.zip"),
            "game.nsp",
            &merge_fixture_nsp(6, 0x66, 0x0100_FFFF_0000_0000, CNMT_TYPE_APPLICATION, 0),
        );

        let res = run_merge_batch(&base, &keys, json!({})).await;

        assert!(res.ok, "{res:?}");
        assert_eq!(
            record_for(&res, "Game Z").status,
            crate::util::FileStatus::Ok,
            "{res:?}"
        );
        assert_eq!(pfs0_entry_count(&base.join("Game Z (Merged).nsp")), 2);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn nx_merge_recursive_skips_an_unreadable_folder() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let keys = write_keys_file(dir.path());
        let base = merge_batch_base(dir.path());
        std::fs::remove_dir_all(base.join("Game B")).unwrap();
        let locked = base.join("Locked");
        std::fs::create_dir(&locked).unwrap();
        let set_mode = |mode| {
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        set_mode(0o000);
        // Root reads it anyway, which leaves nothing to test.
        if std::fs::read_dir(&locked).is_ok() {
            set_mode(0o755);
            return;
        }

        let res = run_merge_batch(&base, &keys, json!({})).await;
        set_mode(0o755);

        assert!(res.ok, "{res:?}");
        assert_eq!(
            record_for(&res, "Locked").status,
            crate::util::FileStatus::Skipped,
            "{res:?}"
        );
        assert_eq!(
            record_for(&res, "Game A").status,
            crate::util::FileStatus::Ok,
            "{res:?}"
        );
    }

    #[tokio::test]
    async fn nx_merge_game_folder_that_is_the_output_dir_fails_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let keys = write_keys_file(dir.path());
        let base = merge_batch_base(dir.path());
        let game = base.join("Game A");
        let sorted_files = || {
            let mut files = all_files(dir.path());
            files.sort();
            files
        };
        let before = sorted_files();
        let req = json!({
            "operation": "nx.merge",
            "input": game,
            "options": { "keys": keys, "output_dir": game }
        });

        let res = run_json(&req.to_string(), CancelToken::new()).await;

        assert_eq!(res.code, "invalid_argument", "{res:?}");
        assert_eq!(sorted_files(), before);
    }

    #[tokio::test]
    async fn nx_merge_game_folder_does_not_read_an_output_dir_nested_in_it() {
        use crate::nintendo::nx::models::cnmt::CNMT_TYPE_APPLICATION;

        let dir = tempfile::tempdir().unwrap();
        let keys = write_keys_file(dir.path());
        let base = merge_batch_base(dir.path());
        let game = base.join("Game A");
        let out = game.join("merged");
        std::fs::create_dir(&out).unwrap();
        std::fs::write(
            out.join("Earlier (Merged).nsp"),
            merge_fixture_nsp(7, 0x77, 0x0100_EEEE_0000_0000, CNMT_TYPE_APPLICATION, 0),
        )
        .unwrap();
        let req = json!({
            "operation": "nx.merge",
            "input": game,
            "options": { "keys": keys, "output_dir": out }
        });

        let res = run_json(&req.to_string(), CancelToken::new()).await;

        assert!(res.ok, "{res:?}");
        // Base and update only: the earlier merge is not an input.
        assert_eq!(pfs0_entry_count(&out.join("Game A (Merged).nsp")), 4);
    }

    #[tokio::test]
    async fn nx_merge_game_folder_max_depth_one_reads_only_top_level_files() {
        use crate::nintendo::nx::models::cnmt::{CNMT_TYPE_APPLICATION, CNMT_TYPE_PATCH};

        let dir = tempfile::tempdir().unwrap();
        let keys = write_keys_file(dir.path());
        let game = dir.path().join("Game");
        std::fs::create_dir_all(game.join("Updates")).unwrap();
        std::fs::write(
            game.join("base.nsp"),
            merge_fixture_nsp(1, 0x11, 0x0100_AAAA_0000_0000, CNMT_TYPE_APPLICATION, 0),
        )
        .unwrap();
        std::fs::write(
            game.join("Updates").join("update.nsp"),
            merge_fixture_nsp(2, 0x22, 0x0100_AAAA_0000_0800, CNMT_TYPE_PATCH, 1),
        )
        .unwrap();
        let req = json!({
            "operation": "nx.merge",
            "input": game,
            "options": { "keys": keys, "max_depth": 1 }
        });

        let res = run_json(&req.to_string(), CancelToken::new()).await;

        assert!(res.ok, "{res:?}");
        // Only the base's meta and program NCA: the update one level down is
        // past the limit.
        assert_eq!(pfs0_entry_count(&dir.path().join("Game (Merged).nsp")), 2);
    }

    const EXTRACT_TITLE: u64 = 0x0100_1234_AAAA_0000;

    /// An encrypted base-game NSP in `dir` whose ExeFS and RomFS each hold
    /// one file.
    fn write_base_nsp(dir: &std::path::Path) -> std::path::PathBuf {
        use crate::nintendo::nx::models::cnmt::{CNMT_CONTENT_TYPE_PROGRAM, CNMT_TYPE_APPLICATION};
        use crate::nintendo::nx::models::nca::CONTENT_TYPE_PROGRAM;
        use crate::nintendo::nx::test_fixtures::{
            build_meta_nca_records, build_nca, build_test_nsp, pfs0_section, romfs_image,
            romfs_section,
        };

        let exefs = [("main".to_string(), vec![0x5A; 0x400])];
        let romfs = [("a.bin".to_string(), vec![0xA5; 0x300])];
        let program = build_nca(
            CONTENT_TYPE_PROGRAM,
            EXTRACT_TITLE,
            [0; 16],
            &[pfs0_section(&exefs), romfs_section(&romfs_image(&romfs).0)],
        );
        let meta = build_meta_nca_records(
            EXTRACT_TITLE,
            0,
            CNMT_TYPE_APPLICATION,
            &[0; 0x10],
            &[([0x11; 16], CNMT_CONTENT_TYPE_PROGRAM, 0)],
        );
        let files = [
            (format!("{}.cnmt.nca", hex::encode([0x22; 16])), meta),
            (format!("{}.nca", hex::encode([0x11; 16])), program),
        ];
        let path = dir.join("game.nsp");
        std::fs::write(&path, build_test_nsp(&files)).unwrap();
        path
    }

    async fn run_extract(
        nsp: &std::path::Path,
        keys: &std::path::Path,
        out: &std::path::Path,
        extra: serde_json::Value,
        dry_run: bool,
    ) -> crate::runner::models::RunResponse {
        let mut options = json!({ "inputs": [nsp], "keys": keys });
        options.as_object_mut().unwrap().extend(
            extra
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), v.clone())),
        );
        let req = json!({
            "operation": "nx.extract",
            "input": nsp,
            "output": out,
            "dry_run": dry_run,
            "options": options
        });
        run_json(&req.to_string(), CancelToken::new()).await
    }

    fn plan_decisions(res: &crate::runner::models::RunResponse) -> Vec<(String, String)> {
        let data = serde_json::to_value(res.data.as_ref().unwrap()).unwrap();
        data["plans"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| {
                let output = std::path::Path::new(line["output"].as_str().unwrap());
                (
                    output.file_name().unwrap().to_string_lossy().into_owned(),
                    line["decision"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    }

    #[tokio::test]
    async fn nx_extract_dry_run_plans_each_target_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let nsp = write_base_nsp(dir.path());
        let keys = write_keys_file(dir.path());
        let out = dir.path().join("out");

        let res = run_extract(&nsp, &keys, &out, json!({}), true).await;

        assert!(res.ok, "{res:?}");
        let new = |part: &str| (part.to_string(), "New".to_string());
        assert_eq!(plan_decisions(&res), [new("exefs"), new("romfs")]);
        assert!(!out.exists());

        let res = run_extract(&nsp, &keys, &out, json!({ "romfs": true }), true).await;
        assert_eq!(plan_decisions(&res), [new("romfs")]);
    }

    #[tokio::test]
    async fn nx_extract_conflict_policies_decide_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        let nsp = write_base_nsp(dir.path());
        let keys = write_keys_file(dir.path());
        let out = dir.path().join("out");
        let romfs = out.join(format!("{EXTRACT_TITLE:016X}")).join("romfs");
        std::fs::create_dir_all(&romfs).unwrap();
        std::fs::write(romfs.join("stale.txt"), b"stale").unwrap();
        let exefs = romfs.with_file_name("exefs");

        let decide = |policy: &'static str| {
            let (nsp, keys, out) = (nsp.clone(), keys.clone(), out.clone());
            async move { run_extract(&nsp, &keys, &out, json!({ "on_conflict": policy }), true).await }
        };
        let skip = decide("skip").await;
        assert_eq!(
            plan_decisions(&skip),
            [
                ("exefs".to_string(), "New".to_string()),
                ("romfs".to_string(), "Skip".to_string())
            ]
        );
        let overwrite = decide("overwrite").await;
        assert_eq!(
            plan_decisions(&overwrite),
            [
                ("exefs".to_string(), "New".to_string()),
                ("romfs".to_string(), "Overwrite".to_string())
            ]
        );
        for policy in ["error", "rename"] {
            let res = decide(policy).await;
            assert!(!res.ok, "{policy}: {res:?}");
        }

        // A refused target fails the job before the free one is written.
        let res = run_extract(&nsp, &keys, &out, json!({ "on_conflict": "error" }), false).await;
        assert!(!res.ok, "{res:?}");
        assert!(!exefs.exists());

        // Skip keeps the occupied target and still writes the free one.
        let res = run_extract(&nsp, &keys, &out, json!({ "on_conflict": "skip" }), false).await;
        assert!(res.ok, "{res:?}");
        assert!(romfs.join("stale.txt").exists());
        assert!(exefs.join("main").exists());

        // Overwrite replaces the stale tree.
        let res = run_extract(
            &nsp,
            &keys,
            &out,
            json!({ "on_conflict": "overwrite" }),
            false,
        )
        .await;
        assert!(res.ok, "{res:?}");
        assert!(!romfs.join("stale.txt").exists());
        assert_eq!(
            std::fs::read(romfs.join("a.bin")).unwrap(),
            vec![0xA5; 0x300]
        );

        // Everything already extracted: a skipped response, nothing rewritten.
        let res = run_extract(&nsp, &keys, &out, json!({ "on_conflict": "skip" }), false).await;
        assert!(res.ok, "{res:?}");
        assert!(
            res.records
                .iter()
                .all(|r| r.status == crate::util::FileStatus::Skipped)
        );
    }

    #[tokio::test]
    async fn nx_extract_refuses_a_target_holding_an_input() {
        let dir = tempfile::tempdir().unwrap();
        let keys = write_keys_file(dir.path());
        let target = dir
            .path()
            .join(format!("{EXTRACT_TITLE:016X}"))
            .join("romfs");
        std::fs::create_dir_all(&target).unwrap();
        let nsp = write_base_nsp(&target);

        let res = run_extract(
            &nsp,
            &keys,
            dir.path(),
            json!({ "on_conflict": "overwrite", "romfs": true }),
            false,
        )
        .await;

        assert!(!res.ok && res.message.contains("holds an input"), "{res:?}");
        assert!(nsp.exists());
    }

    #[tokio::test]
    async fn nx_extract_dry_run_without_keys_plans_the_output_dir() {
        let dir = tempfile::tempdir().unwrap();
        let nsp = write_base_nsp(dir.path());
        let missing_keys = dir.path().join("missing.keys");
        let out = dir.path().join("out");

        let res = run_extract(&nsp, &missing_keys, &out, json!({}), true).await;

        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.as_ref().unwrap()).unwrap();
        let plans = data["plans"].as_array().unwrap();
        assert_eq!(plans.len(), 1, "{data}");
        assert_eq!(plans[0]["decision"], "New");
        assert!(plans[0]["missing_keys"].is_string(), "{data}");
        assert!(!out.exists());

        // A reused output dir is not a conflict: only the targets below it
        // could be, and naming them needs the keys.
        std::fs::create_dir_all(out.join("older")).unwrap();
        let res = run_extract(&nsp, &missing_keys, &out, json!({}), true).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.as_ref().unwrap()).unwrap();
        assert_eq!(data["plans"][0]["decision"], "New", "{data}");
        std::fs::remove_dir_all(&out).unwrap();

        // A file at the output path fails every run, whatever the policy.
        std::fs::write(&out, b"x").unwrap();
        let res = run_extract(
            &nsp,
            &missing_keys,
            &out,
            json!({ "on_conflict": "overwrite" }),
            true,
        )
        .await;
        assert!(!res.ok, "{res:?}");
        std::fs::remove_file(&out).unwrap();

        // A link to a directory is a directory.
        #[cfg(unix)]
        {
            let real = dir.path().join("real");
            std::fs::create_dir(&real).unwrap();
            std::os::unix::fs::symlink(&real, &out).unwrap();
            let res = run_extract(&nsp, &missing_keys, &out, json!({}), true).await;
            assert!(res.ok, "{res:?}");
            std::fs::remove_file(&out).unwrap();
        }

        let res = run_extract(&nsp, &missing_keys, &out, json!({}), false).await;
        assert!(!res.ok, "{res:?}");
    }

    /// A target is never replaced while it holds the only copy of a source
    /// an earlier `delete_source` run deleted.
    #[tokio::test]
    async fn nx_extract_never_overwrites_a_target_holding_an_only_copy() {
        let dir = tempfile::tempdir().unwrap();
        let nsp = write_base_nsp(dir.path());
        let keys = write_keys_file(dir.path());
        let out = dir.path().join("out");
        let title = out.join(format!("{EXTRACT_TITLE:016X}"));
        let held = title.join("romfs").join("Game.cso");
        std::fs::create_dir_all(held.parent().unwrap()).unwrap();
        std::fs::write(&held, b"only copy").unwrap();
        crate::runner::release::claim_output(&dir.path().join("Deleted.iso"), &held, true)
            .unwrap()
            .commit();

        let overwrite = json!({ "on_conflict": "overwrite" });
        for dry_run in [true, false] {
            let res = run_extract(&nsp, &keys, &out, overwrite.clone(), dry_run).await;
            assert!(
                !res.ok && res.message.contains("is the only copy of"),
                "{res:?}"
            );
        }
        assert_eq!(std::fs::read(&held).unwrap(), b"only copy");
        assert!(!title.join("exefs").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn nx_extract_counts_a_dangling_symlink_target_as_occupied() {
        let dir = tempfile::tempdir().unwrap();
        let nsp = write_base_nsp(dir.path());
        let keys = write_keys_file(dir.path());
        let out = dir.path().join("out");
        let title = out.join(format!("{EXTRACT_TITLE:016X}"));
        std::fs::create_dir_all(&title).unwrap();
        std::os::unix::fs::symlink(dir.path().join("nowhere"), title.join("romfs")).unwrap();

        let res = run_extract(&nsp, &keys, &out, json!({ "on_conflict": "skip" }), true).await;
        assert_eq!(
            plan_decisions(&res),
            [
                ("exefs".to_string(), "New".to_string()),
                ("romfs".to_string(), "Skip".to_string())
            ]
        );

        let res = run_extract(&nsp, &keys, &out, json!({ "on_conflict": "error" }), false).await;
        assert!(!res.ok, "{res:?}");
        assert!(!title.join("exefs").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn nx_extract_refuses_an_input_that_links_into_an_overwritten_target() {
        let dir = tempfile::tempdir().unwrap();
        let keys = write_keys_file(dir.path());
        let target = dir
            .path()
            .join("out")
            .join(format!("{EXTRACT_TITLE:016X}"))
            .join("romfs");
        std::fs::create_dir_all(&target).unwrap();
        let real = write_base_nsp(&target);
        let link = dir.path().join("link.nsp");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let res = run_extract(
            &link,
            &keys,
            &dir.path().join("out"),
            json!({ "on_conflict": "overwrite", "romfs": true }),
            false,
        )
        .await;

        assert!(!res.ok && res.message.contains("holds an input"), "{res:?}");
        assert!(real.exists());
    }

    #[test]
    fn nx_extract_flags_overwrite_only_on_replaced_targets() {
        use crate::nintendo::nx::test_fixtures::synthetic_keyset;
        use crate::nintendo::nx::{NxExtractParts, plan_extract};
        use crate::util::PlanDecision;

        let dir = tempfile::tempdir().unwrap();
        let nsp = write_base_nsp(dir.path());
        let parts = NxExtractParts {
            romfs: true,
            exefs: true,
        };
        let mut plan =
            plan_extract(&[nsp], &dir.path().join("out"), parts, &synthetic_keyset()).unwrap();
        assert_eq!(plan.targets.len(), 2);
        let (first, second) = (plan.targets[0].dir.clone(), plan.targets[1].dir.clone());

        let skipped =
            super::settle_targets(&mut plan, vec![PlanDecision::Overwrite, PlanDecision::New]);

        assert!(skipped.is_empty());
        assert!(plan.targets[0].overwrite && plan.targets[0].dir == first);
        assert!(!plan.targets[1].overwrite && plan.targets[1].dir == second);

        let mut plan = plan_extract(
            &[dir.path().join("game.nsp")],
            &dir.path().join("out"),
            parts,
            &synthetic_keyset(),
        )
        .unwrap();
        let skipped = super::settle_targets(&mut plan, vec![PlanDecision::Skip, PlanDecision::New]);
        assert_eq!(skipped, [first]);
        assert_eq!(plan.targets.len(), 1);
    }

    #[tokio::test]
    async fn misc_ops_dry_run_plans() {
        let dir = tempfile::tempdir().unwrap();
        let cue = dir.path().join("game.cue");
        let nds = dir.path().join("game.nds");
        let nsp = dir.path().join("game.nsp");
        let cci = dir.path().join("game.cci");
        let cia = dir.path().join("update.cia");
        let bcci = dir.path().join("pack.bcci");
        for path in [&cue, &nds, &nsp, &cci, &cia, &bcci] {
            std::fs::write(path, b"x").unwrap();
        }
        let missing_keys = dir.path().join("missing.keys");
        let fw_dir = dir.path().join("Firmware 23.0.1");
        std::fs::create_dir(&fw_dir).unwrap();
        std::fs::write(fw_dir.join(format!("{}.nca", "ab".repeat(16))), b"x").unwrap();
        let fw_zip = dir.path().join("Firmware 23.0.1.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&fw_zip).unwrap());
        zip.start_file(
            format!("{}.nca", "ab".repeat(16)),
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        std::io::Write::write_all(&mut zip, b"x").unwrap();
        zip.finish().unwrap();
        let (rom, ips) = write_patch_fixture(dir.path());
        let cases = [
            ("cue.to_iso", &cue, json!({}), dir.path().join("game.iso")),
            (
                "patch.apply",
                &rom,
                json!({ "patch_file": ips }),
                dir.path().join("hack.sfc"),
            ),
            (
                "cue.to_cso",
                &cue,
                json!({ "format": "zso" }),
                dir.path().join("game.zso"),
            ),
            (
                "ntr.encrypt",
                &nds,
                json!({}),
                dir.path().join("game.encrypted.nds"),
            ),
            (
                "ntr.decrypt",
                &nds,
                json!({}),
                dir.path().join("game.decrypted.nds"),
            ),
            ("trim", &nds, json!({}), dir.path().join("game.trimmed.nds")),
            (
                "untrim",
                &nds,
                json!({}),
                dir.path().join("game.untrimmed.nds"),
            ),
            (
                "nx.merge",
                &nsp,
                json!({ "inputs": [nsp], "keys": missing_keys }),
                dir.path().join("game (Merged).nsp"),
            ),
            (
                "nx.split",
                &nsp,
                json!({ "keys": missing_keys }),
                dir.path().join("game_split"),
            ),
            (
                "nx.decrypt",
                &nsp,
                json!({ "keys": missing_keys }),
                dir.path().join("game.dnsp"),
            ),
            (
                "nx.decrypt_firmware",
                &fw_dir,
                json!({ "keys": missing_keys }),
                dir.path().join("Firmware 23.0.1.dnsp"),
            ),
            (
                "nx.decrypt_firmware",
                &fw_zip,
                json!({ "keys": missing_keys }),
                dir.path().join("Firmware 23.0.1.dnsp"),
            ),
            (
                "ctr.bundle",
                &cci,
                json!({ "inputs": [cci, cia] }),
                dir.path().join("game.bcci"),
            ),
            (
                "ctr.unbundle",
                &bcci,
                json!({}),
                dir.path().join("pack_unbundled"),
            ),
        ];
        for (operation, input, options, output) in cases {
            let req = json!({
                "operation": operation,
                "input": input,
                "dry_run": true,
                "options": options
            });
            let res = run_json(&req.to_string(), CancelToken::new()).await;
            assert!(res.ok, "{operation}: {res:?}");
            let data = serde_json::to_value(res.data.unwrap()).unwrap();
            assert_eq!(data["operation"], operation);
            assert_eq!(data["decision"], "New", "{operation}");
            assert_eq!(data["output"].as_str(), output.to_str(), "{operation}");
            if operation.starts_with("nx.") {
                assert!(data["missing_keys"].is_string(), "{operation}: {data}");
            }
            if operation == "ctr.bundle" {
                assert_eq!(data["media"], "BCCI", "{operation}: {data}");
            }
        }
    }

    #[tokio::test]
    async fn ctr_bundle_then_unbundle_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let cci = dir.path().join("game.cci");
        let cia = dir.path().join("update.cia");
        std::fs::write(&cci, b"cci-bytes").unwrap();
        std::fs::write(&cia, b"cia-bytes").unwrap();

        let bundle_req = json!({
            "operation": "ctr.bundle",
            "input": cci,
            "options": { "inputs": [cci, cia] }
        });
        let res = run_json(&bundle_req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let bundle = dir.path().join("game.bcci");
        assert!(bundle.exists());

        let unbundle_req = json!({ "operation": "ctr.unbundle", "input": bundle });
        let res = run_json(&unbundle_req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let members = dir.path().join("game_unbundled");
        assert_eq!(
            std::fs::read(members.join("game.cci")).unwrap(),
            b"cci-bytes"
        );
        assert_eq!(
            std::fs::read(members.join("update.cia")).unwrap(),
            b"cia-bytes"
        );
    }

    #[tokio::test]
    async fn ctr_bundle_rejects_a_mismatched_output_extension_even_on_dry_run() {
        let dir = tempfile::tempdir().unwrap();
        let cci = dir.path().join("game.cci");
        std::fs::write(&cci, b"cci-bytes").unwrap();
        let out = dir.path().join("out.zip");
        let req = json!({
            "operation": "ctr.bundle",
            "input": cci,
            "output": out,
            "dry_run": true,
            "options": { "inputs": [cci] }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
        assert!(!out.exists());
    }

    #[tokio::test]
    async fn ctr_bundle_without_input_names_the_record_after_the_first_input() {
        let dir = tempfile::tempdir().unwrap();
        let cia = dir.path().join("update.cia");
        let cci = dir.path().join("game.cci");
        std::fs::write(&cia, b"cia-bytes").unwrap();
        std::fs::write(&cci, b"cci-bytes").unwrap();
        // The CIA is listed first; the bundle itself is named after the main.
        let req = json!({
            "operation": "ctr.bundle",
            "dry_run": true,
            "options": { "inputs": [cia, cci] }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        assert_eq!(data["input"].as_str(), cia.to_str());
        assert_eq!(
            data["output"].as_str(),
            dir.path().join("game.bcci").to_str()
        );
    }

    fn write_patch_fixture(dir: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
        let rom = dir.join("game.sfc");
        let patch = dir.join("hack.ips");
        std::fs::write(&rom, [0u8; 16]).unwrap();
        std::fs::write(&patch, b"PATCH\0\0\x04\0\x02\xaa\xbbEOF").unwrap();
        (rom, patch)
    }

    #[tokio::test]
    async fn patch_apply_writes_patched_copy() {
        let dir = tempfile::tempdir().unwrap();
        let (rom, patch) = write_patch_fixture(dir.path());
        let req = json!({
            "operation": "patch.apply",
            "input": rom,
            "options": { "patch_file": patch }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let mut expected = [0u8; 16];
        expected[4..6].copy_from_slice(&[0xaa, 0xbb]);
        assert_eq!(
            std::fs::read(dir.path().join("hack.sfc")).unwrap(),
            expected
        );
        assert_eq!(std::fs::read(&rom).unwrap(), [0u8; 16]);
    }

    #[tokio::test]
    async fn patch_apply_places_the_copy_in_the_output_dir() {
        let dir = tempfile::tempdir().unwrap();
        let (rom, patch) = write_patch_fixture(dir.path());
        let out = dir.path().join("patched");
        let req = json!({
            "operation": "patch.apply",
            "input": rom,
            "options": { "patch_file": patch, "output_dir": out }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert!(out.join("hack.sfc").is_file());
        assert!(!dir.path().join("hack.sfc").exists());
    }

    /// Template tokens describe the ROM, so a plain template resolves onto
    /// the ROM itself and is refused; the same template with another
    /// output directory writes the copy there.
    #[tokio::test]
    async fn patch_apply_template_refuses_the_rom_but_works_elsewhere() {
        let dir = tempfile::tempdir().unwrap();
        let (rom, patch) = write_patch_fixture(dir.path());
        let req = json!({
            "operation": "patch.apply",
            "input": rom,
            "options": {
                "patch_file": patch,
                "output_template": "{basename}.{ext}",
                "on_conflict": "overwrite"
            }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert_eq!(res.status, 2, "{res:?}");
        assert_eq!(std::fs::read(&rom).unwrap(), [0u8; 16]);

        let out = dir.path().join("patched");
        let req = json!({
            "operation": "patch.apply",
            "input": rom,
            "options": {
                "patch_file": patch,
                "output_template": "{basename}.{ext}",
                "output_dir": out
            }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert!(out.join("game.sfc").is_file());
    }

    #[tokio::test]
    async fn patch_apply_without_patch_file_is_invalid() {
        let dir = tempfile::tempdir().unwrap();
        let (rom, _) = write_patch_fixture(dir.path());
        let req = json!({ "operation": "patch.apply", "input": rom });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
        assert_eq!(res.status, 2);
        assert_eq!(std::fs::read(&rom).unwrap(), [0u8; 16]);
        assert!(!dir.path().join("hack.sfc").exists());
    }

    #[tokio::test]
    async fn patch_apply_refuses_output_on_the_rom() {
        let dir = tempfile::tempdir().unwrap();
        let (rom, patch) = write_patch_fixture(dir.path());
        for dry_run in [false, true] {
            let req = json!({
                "operation": "patch.apply",
                "input": rom,
                "output": rom,
                "dry_run": dry_run,
                "options": { "patch_file": patch, "on_conflict": "overwrite" }
            });
            let res = run_json(&req.to_string(), CancelToken::new()).await;
            assert!(!res.ok, "{res:?}");
            assert_eq!(res.status, 2);
            assert_eq!(std::fs::read(&rom).unwrap(), [0u8; 16]);
            assert!(!dir.path().join("hack.sfc").exists());
        }
    }

    #[tokio::test]
    async fn patch_apply_refuses_output_on_the_patch() {
        let dir = tempfile::tempdir().unwrap();
        let (rom, patch) = write_patch_fixture(dir.path());
        let original = std::fs::read(&patch).unwrap();
        for dry_run in [false, true] {
            let req = json!({
                "operation": "patch.apply",
                "input": rom,
                "output": patch,
                "dry_run": dry_run,
                "options": { "patch_file": patch, "on_conflict": "overwrite" }
            });
            let res = run_json(&req.to_string(), CancelToken::new()).await;
            assert!(!res.ok, "{res:?}");
            assert_eq!(res.status, 2);
            assert_eq!(std::fs::read(&patch).unwrap(), original);
            assert_eq!(std::fs::read(&rom).unwrap(), [0u8; 16]);
            assert!(!dir.path().join("hack.sfc").exists());
        }
    }

    #[tokio::test]
    async fn patch_apply_refuses_archive_input() {
        let dir = tempfile::tempdir().unwrap();
        let (rom, patch) = write_patch_fixture(dir.path());
        let archive = dir.path().join("rom.zip");
        std::fs::write(&archive, b"archive").unwrap();
        let req = json!({
            "operation": "patch.apply",
            "input": archive,
            "options": { "patch_file": patch }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
        assert_eq!(res.status, 2);
        assert_eq!(std::fs::read(&archive).unwrap(), b"archive");
        assert_eq!(std::fs::read(&rom).unwrap(), [0u8; 16]);
        assert!(!dir.path().join("hack.zip").exists());
    }

    #[tokio::test]
    async fn patch_apply_opens_the_patch_even_on_dry_run() {
        let dir = tempfile::tempdir().unwrap();
        let (rom, _) = write_patch_fixture(dir.path());
        let unsupported = dir.path().join("hack.txt");
        std::fs::write(&unsupported, b"PATCH\0\0\x04\0\x02\xaa\xbbEOF").unwrap();
        for patch in [dir.path().join("missing.ips"), unsupported] {
            let req = json!({
                "operation": "patch.apply",
                "input": rom,
                "dry_run": true,
                "options": { "patch_file": patch }
            });
            let res = run_json(&req.to_string(), CancelToken::new()).await;
            assert!(!res.ok, "{res:?}");
            assert_eq!(std::fs::read(&rom).unwrap(), [0u8; 16]);
            assert!(!dir.path().join("missing.sfc").exists());
        }
        assert!(!dir.path().join("hack.sfc").exists());
    }

    #[tokio::test]
    async fn unknown_op_stays_invalid_after_registration() {
        let res = run_json(r#"{"operation":"ntr.compress"}"#, CancelToken::new()).await;
        assert!(!res.ok);
        assert_eq!(res.status, 2);
        assert!(res.message.contains("unknown operation"));
    }
}
