//! Switch and Switch 2 `.nup` / `.nx` pack, unpack and rebuild handlers.

use super::invalid_arg;
use super::models::{RunData, RunOptions, RunRequest, RunResponse};
use super::ops::{
    ConvertTarget, batch_dir_output, conflict_policy, convert_op, dir_conflict_write,
    dir_op_record, key_basis, planned, preflight_space, prepare_output_dir, required_input,
    skipped, stage_input, staged_path,
};
use super::ops_misc::{extract_response, option_inputs, plans_response};
use super::organize::location_under_root;
use crate::nintendo::nx::pack::{is_tree_folder, switch1};
use crate::nintendo::nx::{
    NxError, PackFormat, Platform, RebuildPlan, keys_dirs, load_keyset, pack_async, plan_pack,
    plan_rebuild, plan_unpack, rebuild_async, unpack_async,
};
use crate::util::fs::{file_len, has_ext};
use crate::util::{
    CancelToken, ConflictPolicy, OutputVerify, PlanDecision, PlanLine, ProgressReporter,
    derive_output_stem, is_archive_path,
};
use anyhow::Result;
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::time::Instant;

/// zstd level a pack uses when the request sets none.
const DEFAULT_PACK_LEVEL: i32 = 3;

/// Default pack output for `input`: a file with its extension switched to
/// the requested format, a folder with the format appended to its name,
/// both beside the input.
pub(crate) fn derive_pack_path(options: &RunOptions, input: &Path) -> PathBuf {
    let ext = options.format.as_deref().unwrap_or_default();
    if input.is_dir() {
        let mut name = input.file_name().unwrap_or_default().to_os_string();
        name.push(".");
        name.push(ext);
        input.with_file_name(name)
    } else {
        input.with_extension(ext)
    }
}

/// Default unpack folder for `input`: its name without the archive
/// wrapper and the `.nup` or `.nx` extension, beside it. A name that is
/// nothing but that wrapper (`...nx` leaves `..`) keeps its full file name
/// plus `_unpacked`, so the result is always a normal folder name.
pub(crate) fn derive_unpack_dir(input: &Path) -> PathBuf {
    let name = input.file_name().unwrap_or_default();
    let stem = Path::new(derive_output_stem(name));
    let stem = if has_ext(stem, "nup") || has_ext(stem, "nx") {
        stem.file_stem().unwrap_or_default()
    } else {
        stem.as_os_str()
    };
    // Windows drops trailing dots and spaces, so `...` or `. ` would name
    // the folder itself; a bare `.nx` keeps its whole name as the stem.
    let stem_text = stem.to_string_lossy();
    if stem_text.trim_end_matches(['.', ' ']).is_empty()
        || stem.eq_ignore_ascii_case(".nx")
        || stem.eq_ignore_ascii_case(".nup")
    {
        let mut fallback = name.to_os_string();
        fallback.push("_unpacked");
        return input.with_file_name(fallback);
    }
    input.with_file_name(stem)
}

/// Whether `inputs` are Switch 1 containers, named or in one folder.
fn holds_containers(inputs: &[PathBuf]) -> Result<bool> {
    Ok(match inputs {
        [dir] if dir.is_dir() => switch1::folder_containers(dir)?.is_some(),
        _ => inputs.iter().any(|input| switch1::is_container(input)),
    })
}

/// Packs one game (a RAW dump folder, or a `.nup` or `.nx` to convert) into
/// a `.nup` or `.nx` as the `family` platform. The plan reads and checks
/// the inputs before anything is decided, so a dry run and a refusal write
/// nothing.
pub(crate) async fn nx_pack(
    req: RunRequest,
    family: Platform,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let operation = &format!("{}.pack", family.family());
    let (format, media) = match req.options.format.as_deref() {
        Some("nup") => (PackFormat::Nup, "NUP"),
        Some("nx") => (PackFormat::Nx, "NX"),
        other => {
            return Err(invalid_arg(format!(
                "invalid pack format {other:?}, expected nup or nx"
            )));
        }
    };
    let inputs = match req.options.inputs {
        Some(_) => option_inputs(&req)?,
        None => vec![required_input(&req)?],
    };
    // The pack has many inputs but one record; the first one names it.
    let mut req = req;
    let first = req.input.clone().unwrap_or_else(|| inputs[0].clone());
    req.input = Some(first.clone());
    // `.` and `..` have no name to derive the output from.
    let basis = match first.file_name() {
        Some(_) => first.clone(),
        None => first.canonicalize()?,
    };
    let default = derive_pack_path(&req.options, &basis);
    let keys_path = req.options.keys.clone();
    let keys_dirs = keys_dirs(Some(key_basis(&req, &first)));
    let mut plan = tokio::task::spawn_blocking(move || -> Result<_> {
        // Only Switch 1 containers need keys, and Switch 2 has none. A
        // missing default key file is fine until an encrypted NCA needs it.
        let keys = if holds_containers(&inputs)? {
            if family == Platform::Switch2 {
                return Err(NxError::WrongPlatform {
                    found: Platform::Switch1,
                }
                .into());
            }
            match load_keyset(keys_path.as_deref(), &keys_dirs) {
                Err(NxError::KeyfileMissing(_)) if keys_path.is_none() => None,
                keys => Some(keys?),
            }
        } else {
            None
        };
        Ok(plan_pack(&inputs, default, format, family, keys)?)
    })
    .await??;
    for warning in &plan.warnings {
        progress.warn(warning);
    }
    let level = req.options.level.unwrap_or(DEFAULT_PACK_LEVEL);
    let mut response = convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &first,
            derive: &|_, _| derive_pack_path(&req.options, &basis),
            operation,
            verify: OutputVerify::None,
        },
        cancel,
        |_source, output, cancel| async move {
            // The output was settled after planning (an explicit path, the
            // output directory, a rename).
            plan.output = output;
            pack_async(plan, level, true, progress, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await?;
    if let Some(RunData::Plan(line)) = &mut response.data {
        line.media = Some(media.to_string());
    }
    Ok(response)
}

/// The first `.nup`, `.nx` or archive below `dir`, outside the `exefs`,
/// `romfs` and `program<N>` trees whose game files may have any name.
/// Links are not followed: replacing `dir` removes a link, not its target.
fn held_input(dir: &Path) -> std::io::Result<Option<PathBuf>> {
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let path = entry.path();
            if kind.is_dir() {
                if !entry.file_name().to_str().is_some_and(is_tree_folder) {
                    pending.push(path);
                }
            } else if kind.is_file()
                && (has_ext(&path, "nup") || has_ext(&path, "nx") || is_archive_path(&path))
            {
                return Ok(Some(path));
            }
        }
    }
    Ok(None)
}

/// Unpacks a `.nup` or `.nx` into a RAW dump folder. The archive is planned
/// before a dry run returns, so its tables are checked either way, and the
/// space preflight counts the tree bytes the folder will hold.
pub(crate) async fn nx_unpack(
    req: RunRequest,
    operation: &'static str,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    // `output` is the dump folder itself; `output_dir` is the parent it goes
    // under, so an overwrite never replaces a folder the user keeps other
    // things in.
    let desired = req.output.clone().unwrap_or_else(|| {
        batch_dir_output(derive_unpack_dir, &input, req.options.output_dir.clone())
    });
    // A `.` or `..` name would make the publish replace a parent folder.
    if !matches!(desired.components().next_back(), Some(Component::Normal(_))) {
        return Err(invalid_arg(format!(
            "{} does not name a folder to unpack into",
            desired.display()
        )));
    }
    let prepared = prepare_output_dir(&req, &input, &desired, operation)?;
    let Some(output) = prepared.output else {
        return Ok(skipped(&input, &desired, operation, None));
    };
    // Replacing a folder that holds the input would delete it. A link
    // counts where it sits and where it points.
    let root = output.canonicalize().unwrap_or_else(|_| output.clone());
    if std::iter::once(input.clone())
        .chain(input.canonicalize().ok())
        .any(|path| location_under_root(&path, &root))
    {
        return Err(invalid_arg(format!(
            "{} holds the input; unpacking there would overwrite it",
            output.display()
        )));
    }
    // An overwrite replaces the whole folder, so it must not hold another
    // input of a recursive run.
    if output.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        let target = output.clone();
        if let Some(held) = tokio::task::spawn_blocking(move || held_input(&target)).await?? {
            return Err(invalid_arg(format!(
                "{} holds {}; unpacking there would overwrite it",
                output.display(),
                held.display()
            )));
        }
    }
    let resolved = stage_input(&input, operation, &cancel).await?;
    let source = staged_path(&resolved, &input).to_path_buf();
    let plan_dir = output.clone();
    let plan = tokio::task::spawn_blocking(move || plan_unpack(&source, plan_dir)).await??;
    for warning in &plan.warnings {
        progress.warn(warning);
    }
    if let Some(line) = prepared.line {
        return Ok(planned(line));
    }
    if !req.options.skip_space_check.unwrap_or(false) {
        preflight_space(&output, plan.logical_size)?;
    }
    let started = Instant::now();
    // prepare_output_dir already settled the conflict policy.
    let written = unpack_async(plan, true, progress, cancel).await?;
    Ok(RunResponse::ok(format!("Wrote {}", output.display()), None)
        .with_record(dir_op_record(&input, &output, operation, written, started)))
}

/// What `policy` does with a rebuild: none of its files existing is new,
/// else the first existing one follows the policy. Nothing is touched.
fn rebuild_decision(plan: &RebuildPlan, policy: ConflictPolicy) -> Result<PlanDecision> {
    match plan
        .outputs
        .iter()
        .find(|(path, _)| path.symlink_metadata().is_ok())
    {
        None => Ok(PlanDecision::New),
        Some((path, _)) if dir_conflict_write(path, policy)? => Ok(PlanDecision::Overwrite),
        Some(_) => Ok(PlanDecision::Skip),
    }
}

/// Rebuilds the DNSP and DXCI files each `.nx` keeps recipes for, into the
/// output directory or else the input's own folder. Every input is planned
/// and its conflict settled before anything is written, so a refused input
/// fails the job with nothing written.
pub(crate) async fn nx_rebuild(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    const OPERATION: &str = "nx.rebuild";
    let inputs = match req.options.inputs {
        Some(_) => option_inputs(&req)?,
        None => vec![required_input(&req)?],
    };
    let policy = conflict_policy(&req)?;
    let started = Instant::now();
    let mut jobs = Vec::new();
    let mut outputs = HashSet::new();
    for input in inputs {
        let output_dir = match req
            .output
            .clone()
            .or_else(|| req.options.output_dir.clone())
        {
            Some(dir) => dir,
            None => input
                .parent()
                .filter(|dir| !dir.as_os_str().is_empty())
                .unwrap_or(Path::new("."))
                .to_path_buf(),
        };
        // `resolved` owns the temp dir of an archive input until its
        // rebuild ran.
        let resolved = stage_input(&input, OPERATION, &cancel).await?;
        let source = staged_path(&resolved, &input).to_path_buf();
        let plan_dir = output_dir.clone();
        let plan = tokio::task::spawn_blocking(move || plan_rebuild(&source, plan_dir)).await??;
        for (path, _) in &plan.outputs {
            if !outputs.insert(path.clone()) {
                return Err(invalid_arg(format!(
                    "two inputs rebuild {}",
                    path.display()
                )));
            }
            super::release::check_output(path, false)?;
        }
        let decision = rebuild_decision(&plan, policy)?;
        jobs.push((input, output_dir, resolved, plan, decision));
    }

    if req.dry_run {
        let plans = jobs
            .into_iter()
            .map(|(input, output, _, _, decision)| PlanLine {
                operation: OPERATION.to_string(),
                input,
                output,
                decision,
                media: None,
                missing_keys: None,
            })
            .collect();
        return Ok(plans_response(plans, progress, started));
    }

    let mut records = Vec::new();
    let mut files = 0;
    for (input, output_dir, _resolved, plan, decision) in jobs {
        if decision == PlanDecision::Skip {
            records.extend(skipped(&input, &output_dir, OPERATION, None).records);
            continue;
        }
        if !req.options.skip_space_check.unwrap_or(false) {
            let total = plan
                .outputs
                .iter()
                .fold(0u64, |sum, (_, size)| sum.saturating_add(*size));
            preflight_space(&output_dir, total)?;
        }
        let job_started = Instant::now();
        let written = rebuild_async(
            plan,
            decision == PlanDecision::Overwrite,
            progress,
            cancel.clone(),
        )
        .await?;
        files += written.len();
        let bytes = written.iter().map(|path| file_len(path)).sum();
        records.push(dir_op_record(
            &input,
            &output_dir,
            OPERATION,
            bytes,
            job_started,
        ));
    }
    Ok(extract_response(
        format!("Rebuilt {files} files"),
        None,
        records,
        started,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::run_json;
    use serde_json::{Value, json};

    async fn run(req: Value) -> RunResponse {
        run_json(&req.to_string(), CancelToken::new()).await
    }

    #[test]
    fn derived_outputs_sit_beside_the_input() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Game v1.0");
        std::fs::create_dir(&folder).unwrap();
        let options = RunOptions {
            format: Some("nx".to_string()),
            ..RunOptions::default()
        };

        assert_eq!(
            derive_pack_path(&options, &folder),
            dir.path().join("Game v1.0.nx")
        );
        assert_eq!(
            derive_pack_path(&options, Path::new("/g/game.nup")),
            Path::new("/g/game.nx")
        );
        assert_eq!(
            derive_unpack_dir(Path::new("/g/game.nx")),
            Path::new("/g/game")
        );
        assert_eq!(
            derive_unpack_dir(Path::new("/g/game.nup.zip")),
            Path::new("/g/game")
        );
    }

    #[tokio::test]
    async fn pack_verify_and_unpack_need_no_keys() {
        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("raw");
        std::fs::create_dir_all(raw.join("romfs")).unwrap();
        std::fs::write(raw.join("romfs/a.bin"), b"data").unwrap();
        let keys = dir.path().join("missing.keys");
        let archive = dir.path().join("raw.nup");
        let dump = dir.path().join("dump");

        let plan = run(json!({
            "operation": "nx2.pack", "input": raw, "dry_run": true,
            "options": { "format": "nup" }
        }))
        .await;
        let Some(RunData::Plan(line)) = plan.data else {
            panic!("{plan:?}");
        };
        assert_eq!(line.output, archive);
        assert_eq!(line.media.as_deref(), Some("NUP"));
        assert!(!archive.exists());

        let packed = run(json!({
            "operation": "nx.pack", "input": raw, "options": { "format": "nup", "keys": keys }
        }))
        .await;
        let verified = run(json!({
            "operation": "nx.verify", "input": archive, "options": { "keys": keys }
        }))
        .await;
        let unpacked = run(json!({
            "operation": "nx2.unpack", "input": archive, "options": { "output_dir": dump }
        }))
        .await;

        assert!(packed.ok, "{packed:?}");
        assert!(verified.ok, "{verified:?}");
        assert!(unpacked.ok, "{unpacked:?}");
        assert_eq!(
            std::fs::read(dump.join("raw/base/romfs/a.bin")).unwrap(),
            b"data"
        );
    }

    #[tokio::test]
    async fn unpack_output_dir_is_a_parent_and_keeps_its_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("raw");
        std::fs::create_dir_all(raw.join("romfs")).unwrap();
        std::fs::write(raw.join("romfs/a.bin"), b"data").unwrap();
        let archive = dir.path().join("raw.nup");
        let parent = dir.path().join("games");
        std::fs::create_dir(&parent).unwrap();
        std::fs::write(parent.join("keep.txt"), b"keep").unwrap();
        let packed = run(json!({
            "operation": "nx2.pack", "input": raw, "options": { "format": "nup" }
        }))
        .await;
        assert!(packed.ok, "{packed:?}");

        for _ in 0..2 {
            let unpacked = run(json!({
                "operation": "nx2.unpack", "input": archive,
                "options": { "output_dir": parent, "on_conflict": "overwrite" }
            }))
            .await;
            assert!(unpacked.ok, "{unpacked:?}");
        }

        assert_eq!(std::fs::read(parent.join("keep.txt")).unwrap(), b"keep");
        assert_eq!(
            std::fs::read(parent.join("raw/base/romfs/a.bin")).unwrap(),
            b"data"
        );
    }

    #[tokio::test]
    async fn unpack_never_replaces_a_folder_holding_other_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("raw");
        std::fs::create_dir_all(raw.join("romfs")).unwrap();
        std::fs::write(raw.join("romfs/a.bin"), b"data").unwrap();
        let lib = dir.path().join("lib");
        std::fs::create_dir(&lib).unwrap();
        let archive = lib.join("Game.nup");
        let packed = run(json!({
            "operation": "nx2.pack", "input": raw, "output": archive,
            "options": { "format": "nup" }
        }))
        .await;
        assert!(packed.ok, "{packed:?}");
        let target = lib.join("Game");
        let unpack = || {
            run(json!({
                "operation": "nx2.unpack", "input": archive,
                "options": { "on_conflict": "overwrite" }
            }))
        };

        for held in ["Sub.nup", "updates/Other.NX", "base/notes.zip"] {
            let held = target.join(held);
            std::fs::create_dir_all(held.parent().unwrap()).unwrap();
            std::fs::write(&held, b"keep").unwrap();

            let res = unpack().await;

            assert!(!res.ok, "{}: {res:?}", held.display());
            assert!(res.message.contains("would overwrite it"), "{res:?}");
            assert_eq!(std::fs::read(&held).unwrap(), b"keep");
            std::fs::remove_file(held).unwrap();
        }

        // Game files may be archives, so an earlier dump holding one inside
        // its romfs is replaced.
        std::fs::create_dir_all(target.join("base/romfs")).unwrap();
        std::fs::write(target.join("base/romfs/old.zip"), b"old").unwrap();
        let res = unpack().await;
        assert!(res.ok, "{res:?}");
        assert!(!target.join("base/romfs/old.zip").exists());
        assert_eq!(
            std::fs::read(target.join("base/romfs/a.bin")).unwrap(),
            b"data"
        );
    }

    #[tokio::test]
    async fn degenerate_archive_names_never_target_the_output_dir() {
        for name in ["...nx", "...nx.zip", ".nx", ".NUP", "....nx", ". .nx"] {
            let derived = derive_unpack_dir(Path::new("/g").join(name).as_path());
            assert_eq!(derived, Path::new("/g").join(format!("{name}_unpacked")));
        }

        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("raw");
        std::fs::create_dir_all(raw.join("romfs")).unwrap();
        std::fs::write(raw.join("romfs/a.bin"), b"data").unwrap();
        let packed = run(json!({
            "operation": "nx2.pack", "input": raw, "options": { "format": "nup" }
        }))
        .await;
        assert!(packed.ok, "{packed:?}");
        let archive = dir.path().join("raw.nup");
        let src = dir.path().join("src");
        std::fs::create_dir(&src).unwrap();

        for name in ["..nup", "...nup", "...nup.zip"] {
            let input = src.join(name);
            if name.ends_with(".zip") {
                let file = std::fs::File::create(&input).unwrap();
                let mut zip = zip::ZipWriter::new(file);
                zip.start_file("inner.nup", zip::write::SimpleFileOptions::default())
                    .unwrap();
                std::io::Write::write_all(&mut zip, &std::fs::read(&archive).unwrap()).unwrap();
                zip.finish().unwrap();
            } else {
                std::fs::copy(&archive, &input).unwrap();
            }
            let parent = dir.path().join(format!("out{}", name.replace('.', "_")));
            std::fs::create_dir(&parent).unwrap();
            std::fs::write(parent.join("keep.txt"), b"keep").unwrap();

            let res = run(json!({
                "operation": "nx2.unpack", "input": input,
                "options": { "output_dir": parent, "on_conflict": "overwrite" }
            }))
            .await;

            assert!(res.ok, "{name}: {res:?}");
            assert_eq!(std::fs::read(parent.join("keep.txt")).unwrap(), b"keep");
            assert!(
                parent
                    .join(format!("{name}_unpacked/base/romfs/a.bin"))
                    .exists()
            );
        }
    }

    #[tokio::test]
    async fn unpack_refuses_an_output_without_a_folder_name() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.nup");
        std::fs::write(&archive, b"x").unwrap();
        for output in [dir.path().join("sub/..")] {
            let res = run(json!({
                "operation": "nx2.unpack", "input": archive, "output": output,
                "options": { "on_conflict": "overwrite" }
            }))
            .await;
            assert!(!res.ok, "{output:?}");
            assert!(res.message.contains("does not name a folder"), "{res:?}");
        }
    }

    #[tokio::test]
    async fn nx2_pack_refuses_switch_1_containers() {
        let dir = tempfile::tempdir().unwrap();
        let nsp = dir.path().join("game.nsp");
        std::fs::write(&nsp, b"PFS0").unwrap();

        let res = run(json!({
            "operation": "nx2.pack", "input": nsp, "options": { "format": "nx" }
        }))
        .await;

        assert!(!res.ok);
        assert!(res.message.contains("Switch 1"), "{res:?}");
        assert!(!dir.path().join("game.nx").exists());
    }

    #[tokio::test]
    async fn nx2_verify_refuses_a_container() {
        let dir = tempfile::tempdir().unwrap();
        let nsp = dir.path().join("game.nsp");
        std::fs::write(&nsp, b"PFS0").unwrap();

        let res = run(json!({ "operation": "nx2.verify", "input": nsp })).await;

        assert!(!res.ok);
        assert!(res.message.contains("not a .nup or .nx"), "{res:?}");
    }
}
