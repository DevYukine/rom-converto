//! A dry run in plain words: one [`PlanEntry`] per ROM or game folder, which
//! every front end renders instead of wording the plan itself.

use super::models::{OUTPUT_EXISTS, OrganizeRow, RunData, RunResponse, VERIFIED_VALID};
use super::ops::{OUTPUT_DIR_IN_USE, OUTPUT_IS_FILE, SAME_OUTPUT_AS};
use super::organize::detail;
use super::record_verb;
use crate::nintendo::ctr::bundle::BundleKind;
use crate::sony::psx::pbp::EBOOT_EXISTS;
use crate::util::archive::kind_of;
use crate::util::conflict::OUTPUT_EXISTS_TEXT;
use crate::util::fs::collect_all_files;
use crate::util::path::is_same_file;
use crate::util::{CancelToken, FileStatus, PlanDecision, PlanLine, ReportRecord};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const ALREADY_THERE: &str = "Already there";
const DUPLICATE: &str = "Duplicate";
const FAILS: &str = "Fails";
const NOT_RECOGNIZED: &str = "Not recognized";
const SKIPPED: &str = "Skipped";

const REPLACES: &str = "Replaces the existing file";
const REPLACES_DAMAGED: &str = "Replaces the existing file, which is damaged";
const TAKES_NEW_NAME: &str = "The name is taken, so it gets a new one";
const NOT_REPLACED: &str = "Not replaced, because on conflict is set to error";
const KEEPS_VALID: &str = "The existing file was checked and is valid";

/// How a [`PlanEntry`] ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub enum PlanStatus {
    /// Something new is written.
    Write,
    /// It fails, or it replaces, deletes, or works around a file that exists.
    Attention,
    /// Nothing happens.
    Skip,
}

/// What a run would do with one ROM or game folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct PlanEntry {
    pub status: PlanStatus,
    /// What happens, short enough to group by: "Compress to .rvz",
    /// "Not recognized".
    pub label: String,
    /// The ROM file, or the game folder when `files` is set.
    pub source: PathBuf,
    /// How many files the game folder holds. `None` for a single file.
    pub files: Option<u64>,
    /// Where the result is after the run. `None` when nothing lands there.
    pub output: Option<PathBuf>,
    /// The reason or detail only this entry has.
    pub note: Option<String>,
}

impl PlanEntry {
    /// The entry of one planned write. A folder input is a game folder, so
    /// its files are counted.
    pub fn from_line(line: &PlanLine) -> PlanEntry {
        let (status, decided) = match &line.decision {
            PlanDecision::New => (PlanStatus::Write, None),
            PlanDecision::Overwrite if line.output.is_dir() => (
                PlanStatus::Attention,
                Some("Writes into a folder that already holds files"),
            ),
            PlanDecision::Overwrite => (PlanStatus::Attention, Some(REPLACES)),
            PlanDecision::Rename(_) => (PlanStatus::Attention, Some(TAKES_NEW_NAME)),
            PlanDecision::RewriteInvalid => (PlanStatus::Attention, Some(REPLACES_DAMAGED)),
            PlanDecision::Skip => (PlanStatus::Skip, None),
            PlanDecision::KeepValid => (PlanStatus::Skip, Some(KEEPS_VALID)),
        };
        let mut entry = PlanEntry {
            status,
            label: if status == PlanStatus::Skip {
                ALREADY_THERE.to_string()
            } else {
                action_label(&line.operation, &line.input, &line.output)
            },
            source: line.input.clone(),
            files: count_files(&line.input),
            output: Some(line.output.clone()),
            note: decided.map(str::to_string),
        };
        entry.need_keys(line.missing_keys.as_deref());
        entry
    }

    /// Flags a write the real run fails on, because its keys are `missing`.
    fn need_keys(&mut self, missing: Option<&str>) {
        if let Some(missing) = missing
            && self.status != PlanStatus::Skip
        {
            self.status = PlanStatus::Attention;
            // The places a key file was looked for are the same for every game.
            let missing = missing.split("; tried: ").next().unwrap_or_default();
            self.add_note(format!("It needs keys to run: {missing}"));
        }
    }

    fn add_note(&mut self, text: String) {
        self.note = Some(match self.note.take() {
            Some(note) => format!("{note}. {text}"),
            None => text,
        });
    }

    /// Turns the entry into a failure, with the text of its error. A write
    /// organize refuses is worded plainly.
    fn fail(&mut self, error: &str) {
        self.status = PlanStatus::Attention;
        self.label = FAILS.to_string();
        self.output = None;
        let note = refused_write(error).unwrap_or_else(|| error.trim_end_matches('.').to_string());
        self.note = Some(note).filter(|note| !note.is_empty());
    }

    /// Turns the entry into a skip for the reason `detail` gives. Only an
    /// output that is already there stays named.
    fn skip(&mut self, detail: &str, names: &Names) {
        let output = existing_output(detail).or_else(|| self.output.take());
        let (label, note) = skip_reason(detail, &self.source, output.as_deref(), names);
        self.status = PlanStatus::Skip;
        self.label = label.to_string();
        self.note = note;
        self.output = output.filter(|_| label == ALREADY_THERE);
    }
}

/// The entries of a dry run's `response`, in the order the run planned them.
/// Empty for a response that carries no plan.
pub fn plan_entries(response: &RunResponse) -> Vec<PlanEntry> {
    let lines = match &response.data {
        Some(RunData::Organize(data)) => {
            let names = Names::of(&data.rows);
            return data.rows.iter().map(|row| row_entry(row, &names)).collect();
        }
        Some(RunData::Plan(line)) => std::slice::from_ref(line),
        Some(RunData::Plans(data)) => data.plans.as_slice(),
        _ => &[],
    };
    // Every plan line has a record with the same paths, in the same order; a
    // record without a line stands for an input that was not planned.
    let mut lines = lines.iter().peekable();
    let mut entries = Vec::new();
    for record in &response.records {
        let line = lines.next_if(|line| {
            line.input.display().to_string() == record.input_path
                && line.output.display().to_string() == record.output_path
        });
        match line {
            Some(line) => {
                let mut entry = PlanEntry::from_line(line);
                // The output is written, but its source cannot go as asked.
                if record.status == FileStatus::Failed {
                    entry.status = PlanStatus::Attention;
                    entry.add_note(sentence(record.error.as_deref().unwrap_or_default()));
                }
                entries.push(entry);
            }
            None => entries.extend(record_entry(record)),
        }
    }
    entries.extend(lines.map(PlanEntry::from_line));
    entries
}

/// The entry of a record no plan line covers. `None` for a successful record
/// without an output: a check that only reads has nothing planned.
fn record_entry(record: &ReportRecord) -> Option<PlanEntry> {
    let source = PathBuf::from(&record.input_path);
    let output = (!record.output_path.is_empty()).then(|| PathBuf::from(&record.output_path));
    let error = record.error.as_deref().unwrap_or_default();
    let operation = record.operation.trim_end_matches(" (dry run)");
    let mut entry = PlanEntry {
        status: PlanStatus::Write,
        label: String::new(),
        // A playlist's input is the folder it is made for, not a game.
        files: (operation != "write")
            .then(|| count_files(&source))
            .flatten(),
        source,
        output,
        note: None,
    };
    match record.status {
        FileStatus::Ok => {
            let output = entry.output.as_deref()?;
            entry.label = action_label(operation, &entry.source, output);
            // A rename that only changes the case finds its own source.
            if output.exists() && !is_same_file(&entry.source, output) {
                entry.status = PlanStatus::Attention;
                entry.add_note("A file or folder with this name is already there".to_string());
            }
        }
        FileStatus::Skipped => {
            // A kept output is the only reason a record leaves unnamed.
            let reason = if error.is_empty() && entry.output.is_some() {
                OUTPUT_EXISTS
            } else {
                error
            };
            entry.skip(reason, &Names::default());
        }
        FileStatus::Failed => entry.fail(error),
    }
    Some(entry)
}

/// The entry of one organize row.
fn row_entry(row: &OrganizeRow, names: &Names) -> PlanEntry {
    let (source, files) = match &row.folder {
        Some(folder) => (folder.path.clone(), Some(folder.files)),
        None => (row.input.clone(), None),
    };
    let (detail, kept) = split_kept(row.detail.as_deref().unwrap_or_default());
    let mut entry = PlanEntry {
        status: PlanStatus::Write,
        label: String::new(),
        source,
        files,
        output: row.output.clone(),
        note: None,
    };
    match row.status {
        FileStatus::Failed if detail.starts_with(detail::CLEAN_SKIPPED) => {
            entry.fail("The output folder is not cleaned, because a game failed");
        }
        FileStatus::Failed => entry.fail(detail),
        FileStatus::Skipped => entry.skip(detail, names),
        FileStatus::Ok if row.action == "clean" => {
            entry.status = PlanStatus::Attention;
            entry.output = detail.strip_prefix(detail::BACK_UP_TO).map(PathBuf::from);
            entry.label = if entry.output.is_some() {
                "Back up".to_string()
            } else {
                "Delete".to_string()
            };
            entry.add_note("Nothing in this run uses it".to_string());
        }
        FileStatus::Ok => {
            let replaces = match detail {
                detail::OVERWRITE | detail::PLAYLIST_REWRITTEN => Some(REPLACES),
                detail::REWRITE_INVALID => Some(REPLACES_DAMAGED),
                detail::MERGE => Some("Joins the bundle that is already there"),
                _ if detail.starts_with(detail::RENAME_TO) => Some(TAKES_NEW_NAME),
                _ => None,
            };
            if let Some(note) = replaces {
                entry.status = PlanStatus::Attention;
                entry.add_note(note.to_string());
            }
            let output = entry.output.as_deref().unwrap_or(Path::new(""));
            entry.label = action_label(&row.action, &entry.source, output);
            entry.need_keys(row.missing_keys.as_deref());
            match row.folder.as_ref().map_or(0, |folder| folder.unused) {
                0 => {}
                1 => entry.add_note("1 file is not needed and stays where it is".to_string()),
                unused => entry.add_note(format!(
                    "{unused} files are not needed and stay where they are"
                )),
            }
        }
    }
    for note in kept {
        entry.add_note(note);
    }
    entry
}

/// The path that stops a write under `on_conflict error`, from the message
/// of the refusal.
fn existing_output(detail: &str) -> Option<PathBuf> {
    [
        OUTPUT_EXISTS_TEXT,
        (OUTPUT_DIR_IN_USE, ""),
        (OUTPUT_IS_FILE, ""),
        ("", EBOOT_EXISTS),
    ]
    .iter()
    .find_map(|(before, after)| detail.strip_prefix(before)?.strip_suffix(after))
    .map(PathBuf::from)
}

/// Why organize refuses a write, in words, from the `error` of the refusal.
fn refused_write(error: &str) -> Option<String> {
    let refused = error.strip_prefix(detail::REFUSED)?;
    [
        (
            detail::REFUSED_WRITTEN,
            "the result of another game in this run",
        ),
        (detail::REFUSED_OTHER_SOURCE, "the source of another game"),
        (detail::REFUSED_UNDER_INPUT, "a file in the input folder"),
    ]
    .iter()
    .find_map(|(reason, file)| {
        let (path, _) = refused.split_once(&format!(": {reason}"))?;
        let name = file_name(Path::new(path));
        Some(format!("It would replace {name}, {file}"))
    })
}

/// The label and note of a skip, from its `detail`, the skipped `source`, and
/// the `output` it would have.
fn skip_reason(
    detail: &str,
    source: &Path,
    output: Option<&Path>,
    names: &Names,
) -> (&'static str, Option<String>) {
    let other = |path: &Path| other_name(path, source);
    let same_name = |winner: Option<&Path>| {
        let winner = winner.map_or_else(|| "another game".to_string(), other);
        (
            DUPLICATE,
            Some(format!("Would get the same name as {winner}")),
        )
    };
    if let Some(note) = filter_note(detail) {
        return ("Left out by a filter", Some(note));
    }
    if let Some(winner) = detail.strip_prefix(detail::DUPLICATE_OF) {
        let note = format!("Same game as {}", other(names.input(winner)));
        return (DUPLICATE, Some(note));
    }
    if let Some(path) = detail.strip_prefix(detail::DUPLICATE_OUTPUT) {
        return same_name(names.writer(Path::new(path)));
    }
    if let Some(winner) = detail.strip_prefix(SAME_OUTPUT_AS) {
        return same_name(Some(names.input(winner)));
    }
    if let Some(newer) = detail.strip_prefix(detail::SUPERSEDED_BY) {
        let newer = newer.rsplit_once(" (v").map_or(newer, |(path, _)| path);
        let note = format!("{} is newer", other(names.input(newer)));
        return ("Older version", Some(note));
    }
    if let Some(bundle) = detail.strip_prefix(detail::BUNDLED_IN) {
        let note = format!(
            "{} holds this version or a newer one",
            file_name(Path::new(bundle))
        );
        return (ALREADY_THERE, Some(note));
    }
    if existing_output(detail).is_some() {
        return (ALREADY_THERE, Some(NOT_REPLACED.to_string()));
    }
    let (label, note) = match detail {
        detail::IN_PLACE | OUTPUT_EXISTS | detail::PLAYLIST_CURRENT => (ALREADY_THERE, ""),
        VERIFIED_VALID => (ALREADY_THERE, KEEPS_VALID),
        detail::KEPT_UNDER_INPUT => (
            ALREADY_THERE,
            "The existing file is in the input folder, so it is not replaced",
        ),
        detail::KEPT_WRITTEN => {
            return same_name(output.and_then(|output| names.writer(output)));
        }
        detail::KEPT_OTHER_SOURCE => (
            SKIPPED,
            "The file with this name is the source of another game, so it is not replaced",
        ),
        detail::UNRECOGNIZED | detail::NO_RECOGNIZED_FILES => (NOT_RECOGNIZED, ""),
        detail::EXTRACTED_GAME => (
            "Extracted game folder",
            "Organize does not convert extracted games",
        ),
        detail::UNREAD_TITLE => ("CDN folder organize cannot convert", ""),
        detail::UNSUPPORTED => (SKIPPED, "Organize does not take this format"),
        detail::PATCH_ONLY => (SKIPPED, "Only patched games are written"),
        detail::DROPPED_BASE => (SKIPPED, "Its base game is left out"),
        detail::PLAYLIST_UNDER_INPUT => (
            SKIPPED,
            "The playlist is in the input folder and was not made by organize, so it is not changed",
        ),
        detail::PLAYLIST_SYMLINK => (SKIPPED, "The playlist is a link, so it is not changed"),
        other => {
            return (
                SKIPPED,
                Some(sentence(other)).filter(|note| !note.is_empty()),
            );
        }
    };
    (label, (!note.is_empty()).then(|| note.to_string()))
}

/// The filter that left an input out, in words. `None` when `detail` is not
/// about one.
fn filter_note(detail: &str) -> Option<String> {
    let note = match detail {
        detail::FILTER_REGEX => "The name does not match the pattern to keep",
        detail::FILTER_REGEX_EXCLUDE => "The name matches the pattern to leave out",
        detail::FILTER_LANGUAGE => "Not in a language you chose",
        detail::FILTER_REGION => "Not from a region you chose",
        detail::FILTER_ONLY_TYPE => "Not one of the types you chose",
        detail::FILTER_ONLY_RETAIL => "Not a retail release",
        _ => {
            return Some(match detail.strip_prefix(detail::FILTER_NO_TYPE)? {
                "pendingdump" => "Marked as pending dump".to_string(),
                kind => format!("Marked as {kind}"),
            });
        }
    };
    Some(note.to_string())
}

/// Splits what `--move` adds to a row's `detail` off its decision: one note
/// for each source that stays.
fn split_kept(detail: &str) -> (&str, Vec<String>) {
    let Some(at) = [detail::SOURCE_KEPT, detail::KEPT]
        .iter()
        .filter_map(|note| detail.find(&format!("; {note}")))
        .min()
    else {
        return (detail, Vec::new());
    };
    let notes = detail[at + 2..]
        .split("; ")
        .map(|note| {
            if let Some(reason) = note.strip_prefix(detail::SOURCE_KEPT) {
                return format!("The source stays: {reason}");
            }
            let Some((path, reason)) = note
                .strip_prefix(detail::KEPT)
                .and_then(|kept| kept.rsplit_once(": "))
            else {
                return sentence(note);
            };
            let reason = match reason {
                detail::KEPT_SHARED => "another game uses it too",
                detail::KEPT_OUTSIDE_INPUT => "it is outside the input folder",
                other => other,
            };
            format!("{} stays: {reason}", file_name(Path::new(path)))
        })
        .collect();
    (&detail[..at], notes)
}

/// The names of the games in an organize run, to say which one another lost
/// to.
#[derive(Default)]
struct Names<'a> {
    by_input: HashMap<&'a Path, &'a OrganizeRow>,
    by_output: HashMap<&'a Path, &'a OrganizeRow>,
}

impl<'a> Names<'a> {
    fn of(rows: &'a [OrganizeRow]) -> Self {
        let mut names = Self::default();
        let lost = |row: &OrganizeRow| {
            row.detail.as_deref().is_some_and(|detail| {
                [
                    detail::DUPLICATE_OF,
                    detail::DUPLICATE_OUTPUT,
                    detail::SUPERSEDED_BY,
                    detail::KEPT_WRITTEN,
                ]
                .iter()
                .any(|reason| detail.starts_with(reason))
            })
        };
        // A row that writes an output beats one that only found it there.
        let (writes, others): (Vec<_>, Vec<_>) =
            rows.iter().partition(|row| row.status == FileStatus::Ok);
        for row in writes.into_iter().chain(others) {
            names.by_input.entry(&row.input).or_insert(row);
            if let Some(output) = &row.output
                && !lost(row)
            {
                names.by_output.entry(output).or_insert(row);
            }
        }
        names
    }

    fn input(&self, path: &'a str) -> &'a Path {
        let path = Path::new(path);
        self.by_input.get(path).map_or(path, |row| row_source(row))
    }

    fn writer(&self, output: &Path) -> Option<&'a Path> {
        self.by_output.get(output).map(|row| row_source(row))
    }
}

fn row_source(row: &OrganizeRow) -> &Path {
    row.folder
        .as_ref()
        .map_or(&row.input, |folder| &folder.path)
}

/// The name of the game at `path` in a note about `source`. Copies in two
/// folders often share a name, so that one also names its folder.
fn other_name(path: &Path, source: &Path) -> String {
    match path.parent().and_then(Path::file_name) {
        Some(folder) if path.file_name() == source.file_name() => {
            format!("{} in {}", file_name(path), folder.to_string_lossy())
        }
        _ => file_name(path),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// How many files the folder `path` holds. `None` for a file, or a folder
/// that cannot be listed.
fn count_files(path: &Path) -> Option<u64> {
    path.is_dir()
        .then(|| collect_all_files(path, None, &CancelToken::new()).ok())?
        .map(|files| files.len() as u64)
}

/// What the operation `op` does, from its verb and the format of `output`.
fn action_label(op: &str, source: &Path, output: &Path) -> String {
    let ext_of = |path: &Path| {
        path.extension()
            .map(|ext| ext.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default()
    };
    // Its output is a folder, whose name can hold a dot.
    if op == "xenon.convert" {
        return "Convert to Games on Demand".to_string();
    }
    let ext = ext_of(output);
    let verb = record_verb(op);
    let places = matches!(verb.as_str(), "copy" | "move" | "link");
    // Organize names the child op of a game that goes into a bundle.
    if BundleKind::from_ext(&ext).is_some()
        && !(places && (ext_of(source) == ext || kind_of(source).is_some()))
    {
        return format!("Bundle to .{ext}");
    }
    let to_format = |action: &str| match ext.as_str() {
        "" => action.to_string(),
        ext => format!("{action} to .{ext}"),
    };
    match verb.as_str() {
        "compress" => to_format("Compress"),
        "decompress" => to_format("Decompress"),
        "pack" => to_format("Pack"),
        "zip" if ext == "gz" => "Pack to .tar.gz".to_string(),
        "zip" if ext != "zip" => to_format("Pack"),
        "convert" | "migrate" => to_format("Convert"),
        "decrypt" if matches!(ext.as_str(), "zcia" | "zcci" | "zcxi" | "z3dsx" | "chd") => {
            to_format("Decrypt and compress")
        }
        // Its output is a folder as well.
        "to-pbp" => "Convert to .pbp".to_string(),
        "generate-cdn-ticket" => "Create a ticket".to_string(),
        "apply" => "Apply the patch".to_string(),
        "write" | "playlist" => "Write playlist".to_string(),
        verb if verb.starts_with("cdn-to-") => to_format("Convert CDN files"),
        verb if verb.starts_with("to-") || verb.contains("-to-") => to_format("Convert"),
        verb => capitalize(&verb.replace('-', " ")),
    }
}

/// `text` as a note: a capital letter in front, no period at the end. A
/// leading file name or path keeps its spelling.
fn sentence(text: &str) -> String {
    let text = text.trim().trim_end_matches('.');
    let first = text.split_whitespace().next().unwrap_or_default();
    if first
        .trim_end_matches([',', ':'])
        .chars()
        .all(char::is_alphabetic)
    {
        capitalize(text)
    } else {
        text.to_string()
    }
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::models::{GameFolderData, OrganizeData, RunPlansData};
    use crate::runner::ops::OPS;
    use crate::util::ReportRecordInput;
    use std::collections::BTreeSet;

    fn line(operation: &str, input: &Path, output: &Path, decision: PlanDecision) -> PlanLine {
        PlanLine {
            operation: operation.to_string(),
            input: input.to_path_buf(),
            output: output.to_path_buf(),
            decision,
            media: None,
            missing_keys: None,
        }
    }

    fn record(
        operation: &str,
        input: &str,
        output: &str,
        status: FileStatus,
        error: Option<&str>,
    ) -> ReportRecord {
        ReportRecord::new(ReportRecordInput {
            input_path: input.to_string(),
            output_path: output.to_string(),
            operation: format!("{operation} (dry run)"),
            status,
            input_bytes: 1,
            output_bytes: 0,
            elapsed_ms: 0,
            error: error.map(str::to_string),
        })
    }

    fn records_response(data: Option<RunData>, records: Vec<ReportRecord>) -> RunResponse {
        RunResponse {
            records,
            ..RunResponse::ok("Dry run planned.", data)
        }
    }

    fn row(
        action: &str,
        input: &str,
        output: Option<&str>,
        status: FileStatus,
        detail: &str,
    ) -> OrganizeRow {
        OrganizeRow {
            input: PathBuf::from(input),
            output: output.map(PathBuf::from),
            console: None,
            action: action.to_string(),
            status,
            planned: true,
            detail: Some(detail.to_string()),
            verify: None,
            input_bytes: 1,
            output_bytes: 0,
            elapsed_ms: 0,
            folder: None,
            missing_keys: None,
        }
    }

    fn folder(path: &str, files: u64, unused: u64) -> Option<GameFolderData> {
        Some(GameFolderData {
            path: PathBuf::from(path),
            files,
            unused,
        })
    }

    fn organize_entries(rows: Vec<OrganizeRow>) -> Vec<PlanEntry> {
        plan_entries(&RunResponse::ok(
            "Organize complete.",
            Some(RunData::Organize(OrganizeData {
                rows,
                dry_run: true,
                ok: 0,
                skipped: 0,
                failed: 0,
                playlists: Vec::new(),
            })),
        ))
    }

    /// Operations that only read, or whose dry run reports something other
    /// than planned files.
    const WITHOUT_A_LABEL: &[&str] = &[
        "cso.verify",
        "chd.verify",
        "dol.verify",
        "rvl.verify",
        "ctr.verify",
        "nx.verify",
        "nx2.verify",
        "wup.verify",
        "ps3.verify",
        "ps4.verify",
        "ps5.verify",
        "xenon.verify",
        "x1z.verify",
        "dat.verify",
        "dat.scan",
        "dat.identify",
        "dat.fixdat",
        "hash",
        "info",
        "organize",
    ];

    /// The operation, its input and output, and what it is called.
    const LABELS: &[(&str, &str, &str, &str)] = &[
        ("cso.compress", "a.iso", "a.cso", "Compress to .cso"),
        ("cso.decompress", "a.cso", "a.iso", "Decompress to .iso"),
        ("cso.to_chd", "a.cso", "a.chd", "Convert to .chd"),
        ("chd.compress", "a.cue", "a.chd", "Compress to .chd"),
        ("chd.migrate", "a.chd", "a.v5.chd", "Convert to .chd"),
        ("chd.extract", "a.chd", "a", "Extract"),
        ("chd.to_cso", "a.chd", "a.cso", "Convert to .cso"),
        ("dol.compress", "a.iso", "a.rvz", "Compress to .rvz"),
        ("dol.convert", "a.rvz", "a.WBFS", "Convert to .wbfs"),
        ("dol.decompress", "a.rvz", "a.iso", "Decompress to .iso"),
        ("dol.migrate", "a.gcz", "a.rvz", "Convert to .rvz"),
        ("rvl.compress", "a.wbfs", "a.rvz", "Compress to .rvz"),
        ("rvl.convert", "a.rvz", "a.gcz", "Convert to .gcz"),
        ("rvl.decompress", "a.rvz", "a.iso", "Decompress to .iso"),
        ("rvl.migrate", "a.wia", "a.rvz", "Convert to .rvz"),
        ("rvz.compress", "a.iso", "a.rvz", "Compress to .rvz"),
        ("rvz.decompress", "a.rvz", "a.iso", "Decompress to .iso"),
        ("rvz.migrate", "a.gcz", "a.rvz", "Convert to .rvz"),
        (
            "ctr.cdn_to_cia",
            "a",
            "a.zcia",
            "Convert CDN files to .zcia",
        ),
        ("ctr.cdn_to_cia", "a", "a.bcia", "Bundle to .bcia"),
        (
            "ctr.generate_cdn_ticket",
            "a",
            "a/ticket.tik",
            "Create a ticket",
        ),
        ("ctr.decrypt", "a.cia", "a.decrypted.cia", "Decrypt"),
        (
            "ctr.decrypt",
            "a.cia",
            "a.zcia",
            "Decrypt and compress to .zcia",
        ),
        ("ctr.encrypt", "a.cia", "a.encrypted.cia", "Encrypt"),
        ("ctr.compress", "a.cci", "a.zcci", "Compress to .zcci"),
        ("ctr.decompress", "a.zcci", "a.cci", "Decompress to .cci"),
        ("ctr.convert", "a.cia", "a.cci", "Convert to .cci"),
        ("ctr.gba_to_cia", "a.gba", "a.cia", "Convert to .cia"),
        ("ctr.bundle", "a.cia", "a.bcia", "Bundle to .bcia"),
        ("ctr.unbundle", "a.bcia", "a", "Unbundle"),
        ("nx.compress", "a.nsp", "a.nsz", "Compress to .nsz"),
        ("nx.decompress", "a.nsz", "a.nsp", "Decompress to .nsp"),
        ("nx.decrypt", "a.nsp", "a.dnsp", "Decrypt"),
        ("nx.decrypt_firmware", "a", "b", "Decrypt firmware"),
        ("nx.merge", "a.nsp", "a.xci", "Merge"),
        ("nx.extract", "a.nsp", "a", "Extract"),
        ("nx.split", "a.xci", "a v1.0", "Split"),
        ("nx.pack", "a", "a.nsp", "Pack to .nsp"),
        ("nx.unpack", "a.nsp", "a", "Unpack"),
        ("nx.rebuild", "a.nsp", "b.nsp", "Rebuild"),
        ("nx2.pack", "a", "a.nsp", "Pack to .nsp"),
        ("nx2.unpack", "a.nsp", "a", "Unpack"),
        ("wup.compress", "a", "a.wua", "Compress to .wua"),
        ("wup.cdn_to_wua", "a", "a.wua", "Convert CDN files to .wua"),
        ("wup.decrypt", "a", "b", "Decrypt"),
        ("wup.to_wux", "a.wud", "a.wux", "Convert to .wux"),
        ("wup.to_wud", "a.wux", "a.wud", "Convert to .wud"),
        ("rvl.cdn_to_wad", "a", "a.wad", "Convert CDN files to .wad"),
        ("cue.merge", "a.cue", "b.cue", "Merge"),
        ("cue.to_iso", "a.cue", "a.iso", "Convert to .iso"),
        ("cue.to_cso", "a.cue", "a.cso", "Convert to .cso"),
        ("ntr.encrypt", "a.nds", "a.encrypted.nds", "Encrypt"),
        ("ntr.decrypt", "a.nds", "a.decrypted.nds", "Decrypt"),
        ("trim", "a.nds", "a.trimmed.nds", "Trim"),
        ("untrim", "a.nds", "a.untrimmed.nds", "Untrim"),
        ("ps3.decrypt", "a.iso", "a.decrypted.iso", "Decrypt"),
        (
            "ps3.decrypt",
            "a.iso",
            "a.chd",
            "Decrypt and compress to .chd",
        ),
        ("ps3.compress", "a", "a.zar", "Compress to .zar"),
        ("ps3.extract", "a.iso", "a", "Extract"),
        ("ps4.to_zar", "a.pkg", "a.zar", "Convert to .zar"),
        ("ps4.extract", "a.pkg", "a", "Extract"),
        ("ps5.compress", "a", "a.zar", "Compress to .zar"),
        ("ps5.extract", "a.pkg", "a", "Extract"),
        ("psp.to_iso", "a.pbp", "a.iso", "Convert to .iso"),
        ("psp.extract", "a.pbp", "a", "Extract"),
        ("psx.to_pbp", "a.cue", "Game v1.1", "Convert to .pbp"),
        ("vita.extract", "a.vpk", "a", "Extract"),
        ("xbox.convert", "a.iso", "a.xiso", "Convert to .xiso"),
        ("xbox.extract", "a.iso", "a", "Extract"),
        ("xenon.compress", "a.iso", "a.zar", "Compress to .zar"),
        ("xenon.extract", "a.zar", "a", "Extract"),
        (
            "xenon.convert",
            "a.iso",
            "Game v1.1",
            "Convert to Games on Demand",
        ),
        ("x1z.compress", "a", "a.x1z", "Compress to .x1z"),
        ("x1z.extract", "a.x1z", "a", "Extract"),
        ("patch.apply", "a.nes", "b.nes", "Apply the patch"),
        ("playlist.write", "a", "a.m3u", "Write playlist"),
        ("dat.rename", "a.nes", "b.nes", "Rename"),
        // What organize does itself.
        ("zip", "a.gba", "a.zip", "Zip"),
        ("zip", "a.gba", "a.7z", "Pack to .7z"),
        ("zip", "a.gba", "a.tar.gz", "Pack to .tar.gz"),
        ("copy", "a.iso", "b.iso", "Copy"),
        ("move", "a.iso", "b.iso", "Move"),
        ("link", "a.iso", "b.iso", "Link"),
        ("copy", "a.bcia", "b.bcia", "Copy"),
        ("copy", "a.zip", "b.bcia", "Copy"),
        ("copy", "a.zcia", "b.bcia", "Bundle to .bcia"),
        ("playlist", "a", "a.m3u", "Write playlist"),
    ];

    #[test]
    fn every_operation_has_a_plain_label() {
        for &(op, source, output, label) in LABELS {
            let shown = action_label(op, Path::new(source), Path::new(output));
            assert_eq!(shown, label, "{op}");
            assert!(!shown.contains('_'), "{op}: {shown}");
        }
        let covered: BTreeSet<&str> = LABELS
            .iter()
            .map(|(op, ..)| *op)
            .chain(WITHOUT_A_LABEL.iter().copied())
            .collect();
        let missing: Vec<&str> = OPS
            .iter()
            .map(|op| op.name)
            .filter(|name| !covered.contains(name))
            .collect();
        assert!(missing.is_empty(), "{missing:?}");
    }

    #[test]
    fn a_plan_line_takes_its_status_from_the_decision() {
        use PlanStatus::{Attention, Skip, Write};
        let taken = PlanDecision::Rename(PathBuf::from("/out/a (1).cso"));
        for (decision, status, label, note) in [
            (PlanDecision::New, Write, "Compress to .cso", None),
            (
                PlanDecision::Overwrite,
                Attention,
                "Compress to .cso",
                Some(REPLACES),
            ),
            (taken, Attention, "Compress to .cso", Some(TAKES_NEW_NAME)),
            (
                PlanDecision::RewriteInvalid,
                Attention,
                "Compress to .cso",
                Some(REPLACES_DAMAGED),
            ),
            (PlanDecision::Skip, Skip, ALREADY_THERE, None),
            (
                PlanDecision::KeepValid,
                Skip,
                ALREADY_THERE,
                Some(KEEPS_VALID),
            ),
        ] {
            let output = Path::new("/out/a.cso");
            let entry = PlanEntry::from_line(&line(
                "cso.compress",
                Path::new("/in/a.iso"),
                output,
                decision.clone(),
            ));
            assert_eq!(
                entry,
                PlanEntry {
                    status,
                    label: label.to_string(),
                    source: PathBuf::from("/in/a.iso"),
                    files: None,
                    output: Some(output.to_path_buf()),
                    note: note.map(str::to_string),
                },
                "{decision:?}"
            );
        }
    }

    #[test]
    fn missing_keys_need_attention_unless_nothing_is_written() {
        for (decision, status) in [
            (PlanDecision::New, PlanStatus::Attention),
            (PlanDecision::Skip, PlanStatus::Skip),
        ] {
            let mut planned = line(
                "nx.compress",
                Path::new("/in/a.nsp"),
                Path::new("/out/a.nsz"),
                decision,
            );
            planned.missing_keys = Some("prod.keys not found; tried: /keys".to_string());

            let entry = PlanEntry::from_line(&planned);

            assert_eq!(entry.status, status);
            assert_eq!(
                entry.note.is_some_and(|note| note.contains("prod.keys")),
                status == PlanStatus::Attention
            );
        }
    }

    #[test]
    fn a_folder_input_is_a_game_folder_with_its_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        for name in ["tmd", "sub/content"] {
            std::fs::write(dir.path().join(name), b"data").unwrap();
        }
        let output = dir.path().join("sub");

        let entry = PlanEntry::from_line(&line(
            "wup.decrypt",
            dir.path(),
            &output,
            PlanDecision::Overwrite,
        ));

        assert_eq!(entry.files, Some(2));
        assert_ne!(entry.note.as_deref(), Some(REPLACES));
    }

    /// A batch returns a line and a record for each planned input, and a
    /// record alone for the others.
    #[test]
    fn a_batch_lists_each_input_once() {
        let plans = vec![
            line(
                "chd.compress",
                Path::new("/in/a.iso"),
                Path::new("/out/a.chd"),
                PlanDecision::New,
            ),
            line(
                "chd.compress",
                Path::new("/in/b.iso"),
                Path::new("/out/b.chd"),
                PlanDecision::Skip,
            ),
            line(
                "chd.compress",
                Path::new("/in/f.iso"),
                Path::new("/out/f.chd"),
                PlanDecision::New,
            ),
        ];
        let refused = "output already exists: /out/d.chd; \
                       pass --on-conflict overwrite to replace it";
        let records = vec![
            record("compress", "/in/a.iso", "/out/a.chd", FileStatus::Ok, None),
            record(
                "compress",
                "/in/a.cue",
                "",
                FileStatus::Skipped,
                Some("would write the same output as /in/a.iso"),
            ),
            record(
                "compress",
                "/in/b.iso",
                "/out/b.chd",
                FileStatus::Skipped,
                Some("output exists"),
            ),
            record(
                "compress",
                "/in/d.iso",
                "",
                FileStatus::Skipped,
                Some(refused),
            ),
            record(
                "compress",
                "/in/e.cue",
                "",
                FileStatus::Failed,
                Some("cannot read e.bin."),
            ),
            record(
                "compress",
                "/in/f.iso",
                "/out/f.chd",
                FileStatus::Failed,
                Some("source kept: no output check for this format"),
            ),
        ];

        let entries = plan_entries(&records_response(
            Some(RunData::Plans(RunPlansData { plans })),
            records,
        ));

        let shown: Vec<_> = entries
            .iter()
            .map(|entry| {
                (
                    entry.source.to_str().unwrap(),
                    entry.status,
                    entry.label.as_str(),
                    entry.output.as_deref().and_then(Path::to_str),
                    entry.note.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                (
                    "/in/a.iso",
                    PlanStatus::Write,
                    "Compress to .chd",
                    Some("/out/a.chd"),
                    None
                ),
                (
                    "/in/a.cue",
                    PlanStatus::Skip,
                    DUPLICATE,
                    None,
                    Some("Would get the same name as a.iso")
                ),
                (
                    "/in/b.iso",
                    PlanStatus::Skip,
                    ALREADY_THERE,
                    Some("/out/b.chd"),
                    None
                ),
                (
                    "/in/d.iso",
                    PlanStatus::Skip,
                    ALREADY_THERE,
                    Some("/out/d.chd"),
                    Some(NOT_REPLACED)
                ),
                (
                    "/in/e.cue",
                    PlanStatus::Attention,
                    FAILS,
                    None,
                    Some("cannot read e.bin")
                ),
                (
                    "/in/f.iso",
                    PlanStatus::Attention,
                    "Compress to .chd",
                    Some("/out/f.chd"),
                    Some("Source kept: no output check for this format")
                ),
            ]
        );
    }

    #[test]
    fn records_alone_list_what_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let taken = dir.path().join("Taken.m3u");
        std::fs::write(&taken, b"old").unwrap();
        let input = dir.path().to_str().unwrap();
        let records = vec![
            record("write", input, "/out/New.m3u", FileStatus::Ok, None),
            record(
                "write",
                input,
                taken.to_str().unwrap(),
                FileStatus::Ok,
                None,
            ),
            record(
                "write",
                input,
                taken.to_str().unwrap(),
                FileStatus::Skipped,
                None,
            ),
            record("verify", "/in/a.iso", "", FileStatus::Ok, None),
        ];

        let entries = plan_entries(&records_response(None, records));

        let shown: Vec<_> = entries
            .iter()
            .map(|entry| (entry.status, entry.label.as_str(), entry.files))
            .collect();
        assert_eq!(
            shown,
            [
                (PlanStatus::Write, "Write playlist", None),
                (PlanStatus::Attention, "Write playlist", None),
                (PlanStatus::Skip, ALREADY_THERE, None),
            ]
        );
        assert!(plan_entries(&RunResponse::ok("Done.", None)).is_empty());
    }

    /// What a row's detail turns into: the status, the label, the note, and
    /// whether the output stays named.
    #[test]
    fn organize_details_become_plain_words() {
        use FileStatus::{Failed, Ok, Skipped};
        use PlanStatus::{Attention, Skip, Write};
        const COMPRESS: &str = "Compress to .rvz";
        const FILTER: &str = "Left out by a filter";
        type Case = (
            FileStatus,
            &'static str,
            PlanStatus,
            &'static str,
            Option<&'static str>,
            bool,
        );
        let cases: &[Case] = &[
            (Ok, "new", Write, COMPRESS, None, true),
            (Ok, "overwrite", Attention, COMPRESS, Some(REPLACES), true),
            (
                Ok,
                "rename to /out/a (1).rvz",
                Attention,
                COMPRESS,
                Some(TAKES_NEW_NAME),
                true,
            ),
            (
                Ok,
                "rewrite (invalid)",
                Attention,
                COMPRESS,
                Some(REPLACES_DAMAGED),
                true,
            ),
            (
                Ok,
                "new; source kept: /in/a holds 2 entries",
                Write,
                COMPRESS,
                Some("The source stays: /in/a holds 2 entries"),
                true,
            ),
            (
                Ok,
                "overwrite; kept /in/Shared.bin: another scanned unit references it; \
                 kept /x/b.bin: it lies outside the input",
                Attention,
                COMPRESS,
                Some(
                    "Replaces the existing file. Shared.bin stays: another game uses it too. \
                     b.bin stays: it is outside the input folder",
                ),
                true,
            ),
            (
                Failed,
                "cannot open a.iso",
                Attention,
                FAILS,
                Some("cannot open a.iso"),
                false,
            ),
            (
                Failed,
                "refusing to overwrite /in/b.rvz: it is another unit's source file (/in/b.rvz)",
                Attention,
                FAILS,
                Some("It would replace b.rvz, the source of another game"),
                false,
            ),
            (
                Failed,
                "refusing to overwrite /out/a.rvz: this run already wrote it",
                Attention,
                FAILS,
                Some("It would replace a.rvz, the result of another game in this run"),
                false,
            ),
            (
                Failed,
                "refusing to overwrite /in/a.rvz: it is under the input directory",
                Attention,
                FAILS,
                Some("It would replace a.rvz, a file in the input folder"),
                false,
            ),
            (
                Failed,
                "clean skipped: a unit failed to stage, resolve its output path, or match the DAT",
                Attention,
                FAILS,
                Some("The output folder is not cleaned, because a game failed"),
                false,
            ),
            (
                Ok,
                "merge",
                Attention,
                COMPRESS,
                Some("Joins the bundle that is already there"),
                true,
            ),
            (
                Ok,
                "rewrote playlist that differed",
                Attention,
                COMPRESS,
                Some(REPLACES),
                true,
            ),
            (Skipped, "already in place", Skip, ALREADY_THERE, None, true),
            (Skipped, "output exists", Skip, ALREADY_THERE, None, true),
            (Skipped, "already current", Skip, ALREADY_THERE, None, true),
            (
                Skipped,
                VERIFIED_VALID,
                Skip,
                ALREADY_THERE,
                Some(KEEPS_VALID),
                true,
            ),
            (
                Skipped,
                "existing output verified valid; source kept: /in/a holds 2 entries",
                Skip,
                ALREADY_THERE,
                Some(
                    "The existing file was checked and is valid. \
                     The source stays: /in/a holds 2 entries",
                ),
                true,
            ),
            (
                Skipped,
                "already bundled in /out/Game.bcia",
                Skip,
                ALREADY_THERE,
                Some("Game.bcia holds this version or a newer one"),
                true,
            ),
            (
                Skipped,
                "superseded by /in/Game (Rev 1).iso (v1)",
                Skip,
                "Older version",
                Some("Game (Rev 1).iso is newer"),
                false,
            ),
            (Skipped, "unrecognized", Skip, NOT_RECOGNIZED, None, false),
            (
                Skipped,
                "no recognized files",
                Skip,
                NOT_RECOGNIZED,
                None,
                false,
            ),
            (
                Skipped,
                "extracted game folder",
                Skip,
                "Extracted game folder",
                Some("Organize does not convert extracted games"),
                false,
            ),
            (
                Skipped,
                "CDN folder organize cannot convert",
                Skip,
                "CDN folder organize cannot convert",
                None,
                false,
            ),
            (
                Skipped,
                "kept: existing output is in the input tree, not rewritten",
                Skip,
                ALREADY_THERE,
                Some("The existing file is in the input folder, so it is not replaced"),
                true,
            ),
            (
                Skipped,
                "kept: it is another unit's source file",
                Skip,
                SKIPPED,
                Some(
                    "The file with this name is the source of another game, so it is not replaced",
                ),
                false,
            ),
            (
                Skipped,
                "unsupported",
                Skip,
                SKIPPED,
                Some("Organize does not take this format"),
                false,
            ),
            (
                Skipped,
                "patch-only",
                Skip,
                SKIPPED,
                Some("Only patched games are written"),
                false,
            ),
            (
                Skipped,
                "single dropped its base",
                Skip,
                SKIPPED,
                Some("Its base game is left out"),
                false,
            ),
            (
                Skipped,
                "playlist is under the input directory",
                Skip,
                SKIPPED,
                Some(
                    "The playlist is in the input folder and was not made by organize, \
                     so it is not changed",
                ),
                false,
            ),
            (
                Skipped,
                "playlist is a symlink",
                Skip,
                SKIPPED,
                Some("The playlist is a link, so it is not changed"),
                false,
            ),
            (
                Skipped,
                "filtered: no filter_region match",
                Skip,
                FILTER,
                Some("Not from a region you chose"),
                false,
            ),
            (
                Skipped,
                "filtered: no_type demo",
                Skip,
                FILTER,
                Some("Marked as demo"),
                false,
            ),
            (
                Skipped,
                "holds several CDN titles; an archive converts only one",
                Skip,
                SKIPPED,
                Some("Holds several CDN titles; an archive converts only one"),
                false,
            ),
            (
                Skipped,
                "--no-decrypt cannot keep it",
                Skip,
                SKIPPED,
                Some("--no-decrypt cannot keep it"),
                false,
            ),
        ];
        for &(status, detail, expected, label, note, keeps_output) in cases {
            let rows = vec![row(
                "dol.compress",
                "/in/a.iso",
                Some("/out/a.rvz"),
                status,
                detail,
            )];
            let entry = &organize_entries(rows)[0];
            assert_eq!(entry.status, expected, "{detail}");
            assert_eq!(entry.label, label, "{detail}");
            assert_eq!(entry.note.as_deref(), note, "{detail}");
            assert_eq!(entry.output.is_some(), keeps_output, "{detail}");
        }
    }

    /// Every filter is named in words, not by its option.
    #[test]
    fn filters_are_named_in_words() {
        for filter in [
            "filtered: no filter_regex match",
            "filtered: filter_regex_exclude match",
            "filtered: no filter_language match",
            "filtered: no filter_region match",
            "filtered: no_type demo",
            "filtered: no_type pendingdump",
            "filtered: only_type unmatched",
            "filtered: only_retail",
        ] {
            let note = filter_note(filter).unwrap_or_else(|| panic!("{filter}"));
            assert!(!note.contains('_'), "{filter}: {note}");
        }
    }

    /// Every refusal of an existing output says which file is there.
    #[test]
    fn a_refused_output_is_found_in_its_message() {
        use crate::runner::ops::dir_conflict_write;
        use crate::sony::psx::pbp::PsxPbpError;
        use crate::util::{ConflictPolicy, OutputExists};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("taken");
        std::fs::write(&file, b"old").unwrap();
        let refused = |path: &Path| {
            dir_conflict_write(path, ConflictPolicy::Error)
                .unwrap_err()
                .to_string()
        };
        for (message, path) in [
            (OutputExists(file.clone()).to_string(), file.as_path()),
            (PsxPbpError::EbootExists(file.clone()).to_string(), &file),
            (refused(&file), &file),
            (refused(dir.path()), dir.path()),
        ] {
            let refusal = record(
                "to-pbp",
                "/in/a.cue",
                "",
                FileStatus::Skipped,
                Some(&message),
            );
            let entry = record_entry(&refusal).unwrap();
            assert_eq!(entry.label, ALREADY_THERE, "{message}");
            assert_eq!(entry.output.as_deref(), Some(path), "{message}");
            assert_eq!(entry.note.as_deref(), Some(NOT_REPLACED), "{message}");
        }
    }

    /// An organize row without its keys fails in the real run, so it says so
    /// the way a plan line does. A skip needs none.
    #[test]
    fn an_organize_row_without_its_keys_needs_attention() {
        for (status, detail, expected) in [
            (FileStatus::Ok, "new", PlanStatus::Attention),
            (FileStatus::Skipped, "output exists", PlanStatus::Skip),
        ] {
            let mut game = row(
                "nx.compress",
                "/in/a.nsp",
                Some("/out/a.nsz"),
                status,
                detail,
            );
            game.missing_keys = Some("prod.keys not found; tried: /keys".to_string());

            let entry = &organize_entries(vec![game])[0];

            assert_eq!(entry.status, expected, "{detail}");
            assert_eq!(
                entry.note.as_deref(),
                (expected == PlanStatus::Attention)
                    .then_some("It needs keys to run: prod.keys not found"),
                "{detail}"
            );
        }
    }

    /// A duplicate names the game it lost to: a title folder by its folder,
    /// not by the TMD its row stands for.
    #[test]
    fn a_duplicate_names_the_game_it_lost_to() {
        let mut winner = row(
            "ctr.cdn_to_cia",
            "/in/Game/tmd",
            Some("/out/Game.zcia"),
            FileStatus::Ok,
            "new",
        );
        winner.folder = folder("/in/Game", 3, 0);
        let lost = |detail: &str| {
            row(
                "skip",
                "/in/copy.cia",
                Some("/out/Game.zcia"),
                FileStatus::Skipped,
                detail,
            )
        };
        for (detail, note) in [
            ("duplicate of /in/Game/tmd", "Same game as Game"),
            (
                "duplicate output /out/Game.zcia",
                "Would get the same name as Game",
            ),
            (
                "kept: this run already wrote the output",
                "Would get the same name as Game",
            ),
            (
                "duplicate output /out/Other.zcia",
                "Would get the same name as another game",
            ),
        ] {
            let entries = organize_entries(vec![lost(detail), winner.clone()]);
            assert_eq!(entries[0].label, DUPLICATE, "{detail}");
            assert_eq!(entries[0].note.as_deref(), Some(note), "{detail}");
            assert_eq!(entries[0].output, None, "{detail}");
        }
    }

    #[test]
    fn a_duplicate_with_the_same_file_name_names_the_other_folder() {
        let entries = organize_entries(vec![
            row(
                "zip",
                "/in/gba/Game.gba",
                Some("/out/Game.zip"),
                FileStatus::Ok,
                "new",
            ),
            row(
                "skip",
                "/in/copies/Game.gba",
                Some("/out/Game.zip"),
                FileStatus::Skipped,
                "duplicate output /out/Game.zip",
            ),
        ]);

        assert_eq!(
            entries[1].note.as_deref(),
            Some("Would get the same name as Game.gba in gba")
        );
    }

    #[test]
    fn a_game_folder_row_shows_its_folder_and_leftovers() {
        for (unused, note) in [
            (0, None),
            (1, Some("1 file is not needed and stays where it is")),
            (3, Some("3 files are not needed and stay where they are")),
        ] {
            let mut title = row(
                "ctr.cdn_to_cia",
                "/in/Game/tmd",
                Some("/out/Game.zcia"),
                FileStatus::Ok,
                "new",
            );
            title.folder = folder("/in/Game", 3 + unused, unused);

            let entry = &organize_entries(vec![title])[0];

            assert_eq!(entry.status, PlanStatus::Write);
            assert_eq!(entry.source, Path::new("/in/Game"));
            assert_eq!(entry.files, Some(3 + unused));
            assert_eq!(entry.note.as_deref(), note);
        }
    }

    #[test]
    fn a_clean_row_says_where_the_stale_file_goes() {
        for (detail, label, output) in [
            ("would delete", "Delete", None),
            (
                "would back up to /backup/Old.rvz",
                "Back up",
                Some("/backup/Old.rvz"),
            ),
        ] {
            let rows = vec![row("clean", "/out/Old.rvz", None, FileStatus::Ok, detail)];
            let entry = &organize_entries(rows)[0];
            assert_eq!(entry.status, PlanStatus::Attention, "{detail}");
            assert_eq!(entry.label, label, "{detail}");
            assert_eq!(entry.output.as_deref(), output.map(Path::new), "{detail}");
        }
    }
}
