use crate::info_cache::InfoCache;
use crate::progress::TauriProgress;
use rom_converto_lib::info::{InfoDisplay, InfoOptions, InfoOutput, read_input_info_with_member};
use rom_converto_lib::keys::console::reroute_disc_key;
use rom_converto_lib::nintendo::nx::{find_keys_file, keys_dirs};
use rom_converto_lib::runner::models::{ComparisonData, RunData, RunRequest, RunStatus};
use rom_converto_lib::runner::plan_entry::{PlanEntry, plan_entries};
use rom_converto_lib::runner::{is_cancelled_error, run_request};
use rom_converto_lib::util::HashCache;
use rom_converto_lib::util::fs::{collect_all_files, collect_files_with_exts};
use rom_converto_lib::util::{
    ARCHIVE_EXTS, CancelToken, ConflictPolicy, InputScan, PlanLine, ProgressReporter, ReportFormat,
    ReportRecord, ReportTotals, collect_inputs, write_report,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{AppHandle, State};

use crate::err_to_string;

/// Result of a report-capable command. The message drives the operation log;
/// the records are accumulated client-side and handed back to
/// `cmd_write_report` once the run finishes, matching how the CLI collects
/// records and writes a single report at the end. A recursive run returns one
/// record per file, so the report keeps every row. `input_bytes`/`output_bytes`
/// are always populated (independent of the report toggle) so the batch
/// completion notification can total up space saved without requiring the
/// user to turn reporting on.
#[derive(serde::Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct RunOutcome {
    message: String,
    /// The runner's [`RunStatus`] as an integer: a partial failure completes
    /// the command but did not convert every file, so the frontend marks the
    /// job failed rather than done.
    status: i32,
    records: Vec<ReportRecord>,
    input_bytes: u64,
    output_bytes: u64,
    comparison: Option<ComparisonData>,
    /// The runner's operation-specific payload, handed to the frontend as is
    /// so result cards read structured data instead of parsing a message.
    #[cfg_attr(feature = "ts-export", ts(type = "unknown"))]
    data: Option<serde_json::Value>,
    /// What a dry run would do, one entry per ROM or game folder. Empty for
    /// a real run.
    entries: Vec<PlanEntry>,
}

/// Registry of the cancel tokens for every operation currently running,
/// keyed by task id. Concurrent batch jobs run in their own slot (one
/// task id per slot), so cancelling one must not touch the others.
pub type ActiveCancel = Arc<tokio::sync::Mutex<HashMap<String, CancelToken>>>;

async fn begin(state: &ActiveCancel, key: &str) -> CancelToken {
    let token = CancelToken::new();
    state.lock().await.insert(key.to_string(), token.clone());
    token
}

async fn finish(state: &ActiveCancel, key: &str) {
    state.lock().await.remove(key);
}

/// Cancels one in-flight task by id, or every in-flight task when `task_id`
/// is `None` (the frontend's "abort everything" fallback).
#[tauri::command]
pub async fn cmd_cancel(
    state: State<'_, ActiveCancel>,
    task_id: Option<String>,
) -> Result<(), String> {
    let map = state.lock().await;
    match task_id {
        Some(id) => {
            if let Some(token) = map.get(&id) {
                token.cancel();
            }
        }
        None => {
            for token in map.values() {
                token.cancel();
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod cancel_registry_tests {
    use super::*;

    #[tokio::test]
    async fn cancel_one_leaves_others_live() {
        let state: ActiveCancel = Arc::default();
        let a = {
            let token = CancelToken::new();
            state.lock().await.insert("a".to_string(), token.clone());
            token
        };
        let b = {
            let token = CancelToken::new();
            state.lock().await.insert("b".to_string(), token.clone());
            token
        };
        {
            let map = state.lock().await;
            if let Some(token) = map.get("a") {
                token.cancel();
            }
        }
        assert!(a.is_cancelled());
        assert!(!b.is_cancelled());
    }

    #[tokio::test]
    async fn cancel_all_drains_every_token() {
        let state: ActiveCancel = Arc::default();
        let a = {
            let token = CancelToken::new();
            state.lock().await.insert("a".to_string(), token.clone());
            token
        };
        let b = {
            let token = CancelToken::new();
            state.lock().await.insert("b".to_string(), token.clone());
            token
        };
        {
            let map = state.lock().await;
            for token in map.values() {
                token.cancel();
            }
        }
        assert!(a.is_cancelled());
        assert!(b.is_cancelled());
    }

    #[tokio::test]
    async fn begin_and_finish_track_by_key() {
        let state: ActiveCancel = Arc::default();
        let token = begin(&state, "slot-0").await;
        assert!(state.lock().await.contains_key("slot-0"));
        finish(&state, "slot-0").await;
        assert!(!state.lock().await.contains_key("slot-0"));
        assert!(!token.is_cancelled());
    }
}

/// Runs `body` on a dedicated thread with its own current-thread runtime, for
/// conversions whose futures are not `Send`: the streaming crypt pipelines hold
/// their worker-pool receiver across await points, and `ChdReader`'s nested
/// async types exceed the compiler's Send-inference recursion limit.
///
/// The join blocks, so it waits on the blocking pool: Tauri's async runtime
/// stays free to service `cmd_cancel` while the conversion runs.
async fn on_dedicated_runtime<T, F>(body: F) -> Result<T, String>
where
    F: FnOnce(&tokio::runtime::Runtime) -> Result<T, String> + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(err_to_string)?;
            body(&rt)
        })
        .join()
        .map_err(|_| {
            "The operation failed unexpectedly. Try again, and report a bug if it keeps happening."
                .to_string()
        })?
    })
    .await
    .map_err(err_to_string)?
}

/// Runs one request through the shared library runner and maps its response
/// onto the GUI's `RunOutcome`. The GUI defaults conflicts to `overwrite`
/// (the runner's own default is `error`) and attaches the app-wide hash cache
/// so digests are shared with the CLI.
#[tauri::command]
pub async fn cmd_run(
    app: AppHandle,
    state: State<'_, ActiveCancel>,
    cache: State<'_, Arc<HashCache>>,
    task_id: Option<String>,
    progress_key: Option<String>,
    mut request: RunRequest,
    report: bool,
) -> Result<RunOutcome, String> {
    // The cancel registry is keyed by the unique task id; progress and row
    // events go out on the op's own channel, which several jobs may share.
    let key = task_id.unwrap_or_else(|| request.operation.clone());
    let progress = Arc::new(TauriProgress::new(
        app,
        progress_key.unwrap_or_else(|| key.clone()),
    ));
    // A default, not an override: an explicit `on_conflict` on the request or
    // in the user's config still wins.
    request.ctx.default_conflict = Some(ConflictPolicy::Overwrite);
    request.ctx.hash_cache = Some(Arc::clone(&cache));
    let dry_run = request.dry_run;
    let token = begin(&state, &key).await;
    let runner_progress = Arc::clone(&progress);
    let outcome = on_dedicated_runtime(move |rt| {
        let response = rt
            .block_on(run_request(request, runner_progress.as_ref(), token))
            .map_err(|err| {
                if is_cancelled_error(&err) {
                    "operation cancelled".to_string()
                } else {
                    err.to_string()
                }
            })?;
        // Listing a folder input reads the disk, so it stays on this thread.
        let entries = if dry_run {
            plan_entries(&response)
        } else {
            Vec::new()
        };
        Ok((response, entries))
    })
    .await;
    // Ops whose outer bar counts units (the dat batches) leave it open; the
    // frontend's running flag clears on this.
    progress.finish();
    finish(&state, &key).await;
    let (mut response, entries) = outcome?;
    if is_run_error(response.status, &entries) {
        return Err(response.message);
    }
    let data = response.data.take();
    let json = data
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .map_err(err_to_string)?;
    let (message, comparison) = match data {
        Some(RunData::Plan(line)) => (line.display_text(), None),
        Some(RunData::Plans(data)) => (
            data.plans
                .iter()
                .map(PlanLine::display_text)
                .collect::<Vec<_>>()
                .join("\n"),
            None,
        ),
        Some(RunData::BasicPlan(plan)) => (
            format!(
                "Would {} {} -> {}",
                plan.operation,
                plan.input.display(),
                plan.output.display()
            ),
            None,
        ),
        Some(RunData::Comparison(data)) => (response.message, Some(data.comparison)),
        _ => (response.message, None),
    };
    let (input_bytes, output_bytes) = response
        .totals
        .as_ref()
        .map(|t| (t.total_input_bytes, t.total_output_bytes))
        .or_else(|| {
            response
                .records
                .first()
                .map(|r| (r.input_bytes, r.output_bytes))
        })
        .or_else(|| comparison.as_ref().map(|c| (c.input_bytes, c.output_bytes)))
        .unwrap_or((0, 0));
    Ok(RunOutcome {
        message,
        status: response.status,
        records: if report { response.records } else { Vec::new() },
        input_bytes,
        output_bytes,
        comparison,
        data: json,
        entries,
    })
}

/// Whether a run that ended in `status` is an error for the frontend. A
/// partial failure is a completed run that carries records for the files that
/// did work. So is a dry run whose every file fails: its `entries` say why.
fn is_run_error(status: i32, entries: &[PlanEntry]) -> bool {
    status == RunStatus::InvalidArgument.as_i32()
        || (status == RunStatus::Failed.as_i32() && entries.is_empty())
}

#[derive(serde::Deserialize)]
pub struct ReportPayload {
    records: Vec<ReportRecord>,
    totals: ReportTotals,
}

fn input_size(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// Write a run report from records the frontend accumulated during a run. The
/// format is inferred from the path extension and the file is written directly,
/// bypassing the on-conflict machinery, exactly as the CLI does.
#[tauri::command]
pub async fn cmd_write_report(path: PathBuf, payload: ReportPayload) -> Result<(), String> {
    let format = ReportFormat::from_path(&path);
    tokio::task::spawn_blocking(move || {
        write_report(
            &path,
            &payload.records,
            &payload.totals,
            format,
            &CancelToken::new(),
        )
    })
    .await
    .map_err(err_to_string)?
    .map_err(err_to_string)
}

/// Size of `path` in bytes, or 0 if it cannot be read. Used to fill the
/// `input_bytes` field of a failed record on the frontend, matching the CLI,
/// whose `failed_record` carries the input file size.
#[tauri::command]
pub fn cmd_file_size(path: PathBuf) -> u64 {
    input_size(&path)
}

/// Which `prod.keys` file nx operations would use right now, for the GUI
/// status row. Home-relative results are shortened to `~` for display.
#[tauri::command]
pub fn cmd_nx_keys_resolve(keys: Option<PathBuf>) -> Option<String> {
    find_keys_file(keys.as_deref(), &keys_dirs(None))
        .map(|p| rom_converto_lib::util::contract_tilde(&p))
}

#[tauri::command]
pub async fn cmd_read_info(
    cache: State<'_, Arc<InfoCache>>,
    input: PathBuf,
    keys: Option<PathBuf>,
    key: Option<PathBuf>,
) -> Result<String, String> {
    let cache_inner = cache.inner().clone();
    let result = tokio::task::spawn_blocking(move || -> Result<Arc<InfoOutput>, anyhow::Error> {
        // Inspect has one picker and sends it as `keys`.
        let (mut keys, mut key) = (keys, key);
        reroute_disc_key(&mut keys, &mut key);
        if let Some(cache_key) = InfoCache::key_for(&input, keys.as_deref(), key.as_deref())
            && let Some(hit) = cache_inner.get(&cache_key)
        {
            return Ok(hit);
        }
        let opts = InfoOptions {
            keys_path: keys.clone(),
            key: key.clone(),
            ..Default::default()
        };
        let (info, archive_member) =
            read_input_info_with_member(&input, &opts, &CancelToken::new())?;
        let arc = Arc::new(InfoOutput {
            archive_member: archive_member.map(Box::new),
            ..InfoOutput::from(info)
        });
        if let Some(cache_key) = InfoCache::key_for(&input, keys.as_deref(), key.as_deref()) {
            cache_inner.insert(cache_key, arc.clone());
        }
        Ok(arc)
    })
    .await
    .map_err(err_to_string)?
    .map_err(err_to_string)?;
    serde_json::to_string(&*result).map_err(err_to_string)
}

/// The part of the posted-back info JSON that `cmd_save_icon` reads.
#[derive(serde::Deserialize)]
struct PostedInfo {
    display: InfoDisplay,
}

/// The frontend posts back the info JSON it already holds, so the Rust side
/// does not need to redo the extraction.
#[tauri::command]
pub async fn cmd_save_icon(info_json: String, dest: PathBuf) -> Result<String, String> {
    let posted: PostedInfo = serde_json::from_str(&info_json).map_err(err_to_string)?;
    let icon = posted
        .display
        .icon
        .ok_or_else(|| "This file has no icon to save.".to_string())?;
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(err_to_string)?;
    }
    std::fs::write(&dest, &icon.png_bytes).map_err(err_to_string)?;
    Ok(dest.display().to_string())
}

/// Recursively scan `dir` for files matching `exts`, applying the same junk
/// filter and sort as the CLI batch walk. A `"*"` entry in `exts` matches
/// every file; an empty `exts` matches nothing. When archive extensions are
/// selected, the scan also lists archives containing matching files, and
/// with `skip_twins` leaves out an archive whose member also sits unpacked
/// beside it, in a folder named after the archive, or at the member's own
/// path. A non-directory path surfaces as an error so the caller can
/// fall back to treating it as a single file.
#[tauri::command]
pub async fn cmd_scan_dir(
    dir: PathBuf,
    exts: Vec<String>,
    max_depth: Option<usize>,
    skip_twins: bool,
) -> Result<Vec<PathBuf>, String> {
    tokio::task::spawn_blocking(move || {
        // "*" lists every file; an empty list still matches nothing so folder-input ops stay unexpanded.
        if exts.iter().any(|e| e == "*") {
            return collect_all_files(&dir, max_depth, &CancelToken::new()).map_err(err_to_string);
        }
        let ext_refs: Vec<&str> = exts.iter().map(String::as_str).collect();
        let is_archive_ext = |e: &str| ARCHIVE_EXTS.iter().any(|a| a.eq_ignore_ascii_case(e));
        let image_exts: Vec<&str> = ext_refs
            .iter()
            .copied()
            .filter(|e| !is_archive_ext(e))
            .collect();
        if image_exts.len() < ext_refs.len() {
            collect_inputs(
                &dir,
                &InputScan {
                    exts: &image_exts,
                    member_exts: None,
                    max_depth,
                    skip_unpacked_twins: skip_twins,
                },
                &CancelToken::new(),
            )
        } else {
            collect_files_with_exts(&dir, &ext_refs, max_depth, &CancelToken::new())
        }
        .map_err(err_to_string)
    })
    .await
    .map_err(err_to_string)?
}

#[tauri::command]
pub fn app_display_version() -> &'static str {
    env!("ROM_CONVERTO_DISPLAY_VERSION")
}

#[cfg(test)]
mod comparison_tests {
    use super::*;
    use rom_converto_lib::runner::models::VerifyReport;
    use serde_json::Value;

    // Assert an object has exactly `expected` keys, catching a stray
    // camelCase field before it reaches the snake_case TS contract.
    fn assert_keys(v: &Value, expected: &[&str]) {
        let obj = v.as_object().expect("object");
        let mut got: Vec<&str> = obj.keys().map(String::as_str).collect();
        got.sort_unstable();
        let mut want: Vec<&str> = expected.to_vec();
        want.sort_unstable();
        assert_eq!(got, want);
    }

    #[test]
    fn comparison_summary_keys_are_snake_case() {
        let summary = ComparisonData {
            input_bytes: 1024,
            output_bytes: 256,
            ratio_pct: Some(75.0),
            input_format: "ISO".into(),
            output_format: "RVZ".into(),
            output_sha1: Some("abc123".into()),
            verify: Some(VerifyReport {
                ok: true,
                round_trip: false,
                verdict: rom_converto_lib::runner::models::VerifyVerdict::Verified,
                message: "Verified".into(),
            }),
        };
        let v = serde_json::to_value(&summary).unwrap();
        assert_keys(
            &v,
            &[
                "input_bytes",
                "output_bytes",
                "ratio_pct",
                "input_format",
                "output_format",
                "output_sha1",
                "verify",
            ],
        );
        assert_keys(&v["verify"], &["ok", "round_trip", "verdict", "message"]);
    }

    // The queue reads `status` to tell a partial failure from a clean run.
    #[test]
    fn run_outcome_carries_run_status() {
        let outcome = RunOutcome {
            message: "2 of 3 files failed".into(),
            status: RunStatus::PartialFailure.as_i32(),
            records: Vec::new(),
            input_bytes: 0,
            output_bytes: 0,
            comparison: None,
            data: None,
            entries: Vec::new(),
        };
        let v = serde_json::to_value(&outcome).unwrap();
        assert_keys(
            &v,
            &[
                "message",
                "status",
                "records",
                "input_bytes",
                "output_bytes",
                "comparison",
                "data",
                "entries",
            ],
        );
        assert_eq!(v["status"], RunStatus::PartialFailure.as_i32());
    }

    #[test]
    fn a_failed_dry_run_with_entries_is_not_an_error() {
        use rom_converto_lib::runner::plan_entry::PlanStatus;

        let entries = [PlanEntry {
            status: PlanStatus::Attention,
            label: "Fails".into(),
            source: PathBuf::from("/in/a.iso"),
            files: None,
            output: None,
            note: None,
        }];
        for (status, without, with) in [
            (RunStatus::Ok, false, false),
            (RunStatus::PartialFailure, false, false),
            (RunStatus::Failed, true, false),
            (RunStatus::InvalidArgument, true, true),
        ] {
            assert_eq!(is_run_error(status.as_i32(), &[]), without, "{status:?}");
            assert_eq!(is_run_error(status.as_i32(), &entries), with, "{status:?}");
        }
    }
}

#[cfg(test)]
mod save_icon_tests {
    use super::*;
    use rom_converto_lib::info::{Image, InfoResult, VpkInfo};

    fn posted_json(icon: Option<Image>) -> String {
        let info = InfoResult::Vpk(VpkInfo {
            icon,
            ..Default::default()
        });
        serde_json::to_string(&InfoOutput::from(info)).unwrap()
    }

    #[tokio::test]
    async fn writes_the_display_icon_png() {
        let png = vec![0x89, b'P', b'N', b'G', 1, 2, 3];
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("icon.png");
        let json = posted_json(Some(Image::new(png.clone(), 1, 1)));
        cmd_save_icon(json, dest.clone()).await.unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), png);
    }

    #[tokio::test]
    async fn rejects_info_without_an_icon() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("icon.png");
        assert!(
            cmd_save_icon(posted_json(None), dest.clone())
                .await
                .is_err()
        );
        assert!(!dest.exists());
    }
}
