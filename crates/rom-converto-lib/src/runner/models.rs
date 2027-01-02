use crate::dat::model::DatFileSummary;
pub use crate::dat::run::{DatMatchData, DatTrackCheck, ExternalId};
pub use crate::dat::scan::{DatScanData, DatScanRow};
use crate::util::report::ser_status;
use crate::util::{FileDigests, FileStatus, PlanLine, ReportRecord, ReportTotals};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use super::RUN_SCHEMA;
use super::cli_echo::{CliEchoManifest, manifest as cli_echo_manifest};
use super::ops::{operation_names, totals_for};

/// The runner's request/response schema: required and optional request
/// fields, response fields, supported operations, and common option names.
#[derive(Debug, Serialize)]
pub struct RunSchemaManifest {
    pub schema: &'static str,
    pub request: RequestSchema,
    pub response: ResponseSchema,
    pub operations: &'static [&'static str],
    pub common_options: CommonOptionsSchema,
    pub cli: CliEchoManifest,
}

/// Version and schema manifest returned by the C ABI's version query.
#[derive(Debug, Serialize)]
pub struct FfiVersionManifest {
    pub schema: &'static str,
    pub abi_version: u32,
    pub library_version: &'static str,
    pub runner_schema: RunSchemaManifest,
    pub status_codes: StatusCodeSchema,
}

impl FfiVersionManifest {
    /// Builds the manifest for the given ABI version and library version.
    pub fn current(schema: &'static str, abi_version: u32, library_version: &'static str) -> Self {
        Self {
            schema,
            abi_version,
            library_version,
            runner_schema: RunSchemaManifest::current(),
            status_codes: StatusCodeSchema::current(),
        }
    }
}

impl RunSchemaManifest {
    /// Builds the current runner schema manifest.
    pub fn current() -> Self {
        Self {
            schema: RUN_SCHEMA,
            request: RequestSchema {
                required: &["operation"],
                fields: RequestFieldsSchema {
                    schema: "string",
                    operation: "string",
                    input: "path",
                    output: "path",
                    config: "path",
                    preset: "string",
                    dry_run: "bool",
                    options: "object",
                },
            },
            response: ResponseSchema {
                status_codes: StatusCodeSchema::current(),
                fields: &[
                    "schema", "ok", "status", "code", "message", "details", "totals", "records",
                    "events", "data",
                ],
            },
            operations: operation_names(),
            common_options: CommonOptionsSchema {
                on_conflict: &["error", "overwrite", "skip", "rename", "overwrite_invalid"],
                recursive: "bool",
                output_dir: "path",
                output_template: "string",
                max_depth: "usize",
                report: "path",
                dat: "bool",
                move_source: "bool",
                delete_source: "bool",
                source_root: "path",
                playlists: "bool",
                bundle: "bool",
                no_trim: "bool",
                no_migrate: "bool",
                no_decrypt: "bool",
                no_compress: "bool",
                skip_space_check: "bool",
                verify_after: "bool",
                quick: "bool",
                skip_probe: "bool",
                media_patch: "bool",
                title: "string",
            },
            cli: cli_echo_manifest(),
        }
    }
}

/// Schema of a [`RunRequest`]: which fields are required and what type
/// each field is.
#[derive(Debug, Serialize)]
pub struct RequestSchema {
    pub required: &'static [&'static str],
    pub fields: RequestFieldsSchema,
}

/// Type name of each [`RunRequest`] field, for the schema manifest.
#[derive(Debug, Serialize)]
pub struct RequestFieldsSchema {
    pub schema: &'static str,
    pub operation: &'static str,
    pub input: &'static str,
    pub output: &'static str,
    pub config: &'static str,
    pub preset: &'static str,
    pub dry_run: &'static str,
    pub options: &'static str,
}

/// Schema of a [`RunResponse`]: status codes and the set of possible fields.
#[derive(Debug, Serialize)]
pub struct ResponseSchema {
    pub status_codes: StatusCodeSchema,
    pub fields: &'static [&'static str],
}

/// Numeric status codes for each [`RunStatus`] variant.
#[derive(Debug, Serialize)]
pub struct StatusCodeSchema {
    pub ok: i32,
    pub failed: i32,
    pub invalid_argument: i32,
    pub partial_failure: i32,
    pub cancelled: i32,
    pub internal_error: i32,
}

impl StatusCodeSchema {
    fn current() -> Self {
        Self {
            ok: RunStatus::Ok.as_i32(),
            failed: RunStatus::Failed.as_i32(),
            invalid_argument: RunStatus::InvalidArgument.as_i32(),
            partial_failure: RunStatus::PartialFailure.as_i32(),
            cancelled: RunStatus::Cancelled.as_i32(),
            internal_error: RunStatus::InternalError.as_i32(),
        }
    }
}

/// Type names of the [`RunOptions`] fields shared across operations.
#[derive(Debug, Serialize)]
pub struct CommonOptionsSchema {
    pub on_conflict: &'static [&'static str],
    pub recursive: &'static str,
    pub output_dir: &'static str,
    pub output_template: &'static str,
    pub max_depth: &'static str,
    pub report: &'static str,
    pub dat: &'static str,
    pub move_source: &'static str,
    pub delete_source: &'static str,
    pub source_root: &'static str,
    pub playlists: &'static str,
    pub bundle: &'static str,
    pub no_trim: &'static str,
    pub no_migrate: &'static str,
    pub no_decrypt: &'static str,
    pub no_compress: &'static str,
    pub skip_space_check: &'static str,
    pub verify_after: &'static str,
    pub quick: &'static str,
    pub skip_probe: &'static str,
    pub media_patch: &'static str,
    pub title: &'static str,
}

/// Outcome category of a run, mapped to a stable numeric exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Ok,
    Failed,
    InvalidArgument,
    PartialFailure,
    Cancelled,
    InternalError,
}

impl RunStatus {
    /// Numeric exit code for this status.
    pub fn as_i32(self) -> i32 {
        match self {
            Self::Ok => 0,
            Self::Failed => 1,
            Self::InvalidArgument => 2,
            Self::PartialFailure => 3,
            Self::Cancelled => 130,
            Self::InternalError => 255,
        }
    }

    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Failed => "failed",
            Self::InvalidArgument => "invalid_argument",
            Self::PartialFailure => "partial_failure",
            Self::Cancelled => "cancelled",
            Self::InternalError => "internal_error",
        }
    }
}

/// JSON-encoded result of one run: status, message, records, progress
/// events, and operation-specific data.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct RunResponse {
    pub schema: &'static str,
    pub ok: bool,
    pub status: i32,
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub details: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub totals: Option<ReportTotals>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub records: Vec<ReportRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<ProgressEvent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub data: Option<RunData>,
}

impl RunResponse {
    /// Builds a successful response carrying `data`.
    pub fn ok(message: impl Into<String>, data: Option<RunData>) -> Self {
        Self {
            schema: RUN_SCHEMA,
            ok: true,
            status: RunStatus::Ok.as_i32(),
            code: RunStatus::Ok.code().to_string(),
            message: message.into(),
            details: None,
            totals: None,
            records: Vec::new(),
            events: Vec::new(),
            data,
        }
    }

    /// Builds a failed response with the given status and message.
    pub fn error(status: RunStatus, message: impl Into<String>, details: Option<String>) -> Self {
        Self {
            schema: RUN_SCHEMA,
            ok: false,
            status: status.as_i32(),
            code: status.code().to_string(),
            message: message.into(),
            details,
            totals: None,
            records: Vec::new(),
            events: Vec::new(),
            data: None,
        }
    }

    pub(crate) fn with_record(mut self, record: ReportRecord) -> Self {
        self.totals = Some(totals_for(&record));
        self.records.push(record);
        self
    }
}

/// Operation-specific payload of a [`RunResponse`], one variant per
/// operation family.
#[derive(Debug, Serialize)]
#[serde(untagged)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub enum RunData {
    Plan(PlanLine),
    Plans(RunPlansData),
    Hash(FileDigests),
    Hashes(Vec<HashRow>),
    Comparison(RunComparisonData),
    BasicPlan(BasicPlanData),
    CtrVerify(crate::nintendo::ctr::verify::CtrVerifyResult),
    DolVerify(crate::nintendo::dol::verify::DolVerifyResult),
    RvlVerify(crate::nintendo::rvl::verify::RvlVerifyResult),
    NxVerify(crate::nintendo::nx::NxVerifyResult),
    WupVerify(crate::nintendo::wup::WupVerifyResult),
    XenonVerify(XenonVerifyData),
    XenonConvert(XenonConvertData),
    X1zVerify(X1zVerifyData),
    Info(crate::info::InfoOutput),
    Organize(OrganizeData),
    Playlists(PlaylistsData),
    DatMatch(DatMatchData),
    DatVerify(DatVerifyData),
    DatScan(DatScanData),
    DatRename(DatRenameData),
    FixdatPlan(FixdatPlanData),
    FixdatWritten(FixdatWrittenData),
}

/// Dry-run plan lines for an operation that plans to a list of actions.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct RunPlansData {
    pub plans: Vec<PlanLine>,
}

/// One file's digests from a recursive `hash` run.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct HashRow {
    pub path: PathBuf,
    pub digests: FileDigests,
}

/// Wraps a [`ComparisonData`] for the response's `data` field.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct RunComparisonData {
    pub comparison: ComparisonData,
}

/// Input/output size comparison for a completed conversion.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct ComparisonData {
    pub input_bytes: u64,
    pub output_bytes: u64,
    pub ratio_pct: Option<f64>,
    pub input_format: String,
    pub output_format: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub output_sha1: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub verify: Option<VerifyReport>,
}

/// Whether a post-conversion verification ran to a verdict: `verified` and
/// `failed` are verdicts the check itself produced; `unverified` means it
/// never could: a missing key, an environment error, or cancellation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
#[serde(rename_all = "lowercase")]
pub enum VerifyVerdict {
    Verified,
    Failed,
    Unverified,
}

/// Outcome of a post-conversion verification pass.
#[derive(Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct VerifyReport {
    pub ok: bool,
    pub round_trip: bool,
    pub verdict: VerifyVerdict,
    pub message: String,
}

/// Message prefix of a [`VerifyReport`] whose check never produced a verdict:
/// an I/O, open, unsupported-input, or cancellation error rather than an
/// integrity mismatch, so a caller can tell "ran and failed" from "could
/// not run".
pub(crate) const COULD_NOT_VERIFY: &str = "Could not verify: ";

/// Row detail and record error of an output that is kept because it is
/// already there.
pub(crate) const OUTPUT_EXISTS: &str = "output exists";

/// Row detail of a placement skipped because its existing output verified
/// valid under `overwrite-invalid`, and of the conversion records that fold
/// into the same spelling. The CLI detects a kept valid output by this text.
pub const VERIFIED_VALID: &str = "existing output verified valid";

/// Result of a `xenon.verify`, `ps3.verify`, `ps4.verify` or `ps5.verify` run.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct XenonVerifyData {
    pub blocks: u64,
    pub logical_bytes: u64,
    pub hash_ok: bool,
}

/// Dry-run plan for a simple one-input-one-output operation. No runner
/// operation emits it any more; every dry run plans a [`PlanLine`].
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct BasicPlanData {
    pub operation: &'static str,
    pub input: PathBuf,
    pub output: PathBuf,
}

/// Result of a `xenon.convert` run: the Games on Demand container written.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct XenonConvertData {
    pub title_id: u32,
    pub media_id: u32,
    pub part_count: u64,
    pub total_bytes: u64,
}

/// Result of an `x1z.verify` run that found no damage.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct X1zVerifyData {
    pub files: u64,
    /// Compressed blocks in the container. Repeated data shares a block.
    pub blocks: u64,
    /// The size of all files together.
    pub logical_bytes: u64,
    /// Lowercase hex of the id that equal file trees share.
    pub content_id: String,
}

/// Result of a `playlist.write` run: the playlists that were (or would be)
/// written.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct PlaylistsData {
    pub playlists: Vec<PlaylistPlanData>,
}

/// One planned or written `.m3u` playlist.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct PlaylistPlanData {
    pub base_title: String,
    pub output: PathBuf,
    pub contents: String,
    pub disc_count: usize,
    pub has_duplicate_numbers: bool,
}

/// One library item handled by an `organize` run.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct OrganizeRow {
    /// The unit's primary path: the file, the cue of a set, or the archive.
    pub input: PathBuf,
    /// Planned or written target path.
    pub output: Option<PathBuf>,
    /// Console folder label the unit was placed under.
    pub console: Option<String>,
    /// Child op name ("dol.compress", ...) or "zip" | "copy" | "move" |
    /// "link" | "skip" | "clean" | "playlist" | "organize".
    pub action: String,
    #[serde(serialize_with = "ser_status")]
    #[cfg_attr(feature = "ts-export", ts(type = "\"ok\" | \"skipped\" | \"failed\""))]
    pub status: FileStatus,
    /// True for dry-run rows, which plan without writing.
    pub planned: bool,
    /// Skip reason, plan decision text, or error.
    pub detail: Option<String>,
    /// Row-level verify verdict from a post-conversion comparison or the
    /// placement's `verify_after` pass: `verified` marks an output the check
    /// passed, `failed` marks the output invalid (clean sweeps the path as
    /// stale), while `unverified` means the check never produced a verdict
    /// and the path keeps its clean protection. `None` means no check ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub verify: Option<VerifyVerdict>,
    pub input_bytes: u64,
    pub output_bytes: u64,
    pub elapsed_ms: u64,
    /// Set in a dry run when the item is a game folder rather than one file.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub folder: Option<GameFolderData>,
    /// The keys a real run needs and a dry run did not find.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub missing_keys: Option<String>,
}

/// The folder an [`OrganizeRow`] stands for: a CDN title, an extracted game,
/// or a folder that holds nothing organize reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct GameFolderData {
    pub path: PathBuf,
    /// Files the row covers, a ticket beside the folder included.
    pub files: u64,
    /// How many of `files` the run does not read. They stay where they are.
    pub unused: u64,
}

/// Result of an `organize` run: one row per library item.
#[derive(Debug, Default, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct OrganizeData {
    pub rows: Vec<OrganizeRow>,
    pub dry_run: bool,
    pub ok: usize,
    pub skipped: usize,
    pub failed: usize,
    pub playlists: Vec<PlaylistPlanData>,
}

/// Result of a `dat.verify` run over a directory: per-verdict counts and one
/// [`DatMatchData`] per unit in walk order.
#[derive(Debug, Default, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct DatVerifyData {
    pub verified: usize,
    pub hint: usize,
    pub unknown: usize,
    pub unsupported: usize,
    pub failed: usize,
    pub rows: Vec<DatMatchData>,
}

impl DatVerifyData {
    /// Append a row, bumping the count for its verdict.
    pub fn push(&mut self, row: DatMatchData) {
        match row.verdict.as_str() {
            "verified" => self.verified += 1,
            "hint" => self.hint += 1,
            "unknown" => self.unknown += 1,
            "unsupported" => self.unsupported += 1,
            _ => self.failed += 1,
        }
        self.rows.push(row);
    }
}

/// Result of a `dat.rename` run: the planned or applied renames and how many
/// were renamed (or would be), skipped, or failed.
#[derive(Debug, Default, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct DatRenameData {
    pub rows: Vec<DatRenameRowData>,
    pub dry_run: bool,
    pub renamed: usize,
    pub skipped: usize,
    pub failed: usize,
}

/// One planned or applied rename.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct DatRenameRowData {
    pub from: PathBuf,
    pub to: Option<PathBuf>,
    pub action: &'static str,
    pub detail: Option<String>,
}

/// Dry-run result of a `dat.fixdat` run: the DAT file, how many of its games
/// are missing locally, and how many files those games span.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct FixdatPlanData {
    pub dat_file: DatFileSummary,
    pub total_games: usize,
    pub missing_count: usize,
    pub missing_files: usize,
    pub output: PathBuf,
}

/// Result of a `dat.fixdat` run: the DAT file and what was written.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct FixdatWrittenData {
    pub dat_file: DatFileSummary,
    pub total_games: usize,
    pub missing_count: usize,
    pub missing_files: usize,
    pub output: PathBuf,
}

/// One row emitted to a live consumer during a run: a finished file's
/// report record, or a dry-run plan line.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub enum RunRow {
    Record(ReportRecord),
    Plan(PlanLine),
    Hash(HashRow),
    DatMatch(Box<DatMatchData>),
    DatScan(DatScanRow),
    DatRename(DatRenameRowData),
    Organize(OrganizeRow),
}

/// One progress update emitted during a run.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub enum ProgressEvent {
    Start {
        total: u64,
        message: String,
    },
    Advance {
        delta: u64,
        /// Cumulative fraction done (0.0-1.0) since the preceding `Start`,
        /// clamped to 1.0. `None` when the total was 0 or unknown.
        #[serde(skip_serializing_if = "Option::is_none", default)]
        fraction: Option<f64>,
    },
    Finish,
    Phase {
        message: String,
    },
    Warn {
        message: String,
    },
}

/// Deserialized JSON request: operation name, input/output paths, and
/// per-operation options.
#[derive(Clone, Debug, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct RunRequest {
    #[serde(default)]
    pub schema: Option<String>,
    #[serde(alias = "op", alias = "command")]
    pub operation: String,
    #[serde(default)]
    pub input: Option<PathBuf>,
    #[serde(default)]
    pub output: Option<PathBuf>,
    #[serde(default)]
    pub config: Option<PathBuf>,
    #[serde(default)]
    pub preset: Option<String>,
    #[serde(default)]
    pub options: RunOptions,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(skip)]
    pub ctx: RunContext,
}

/// In-process state threaded into a run that cannot travel through JSON.
#[derive(Clone, Default)]
pub struct RunContext {
    pub hash_cache: Option<std::sync::Arc<crate::util::HashCache>>,
    /// Conflict policy for writing operations when neither the request nor
    /// the config defaults set `on_conflict`; `None` means `error`. Lets a
    /// frontend carry its own default without forcing it onto every request.
    pub default_conflict: Option<crate::util::ConflictPolicy>,
    /// The archive listing and member pick a recursive walk already made for
    /// this request's input, so the child does not list the archive again.
    pub archive_selection: Option<crate::util::ArchiveSelection>,
    /// The `delete_source` state a recursive run shares with its children:
    /// what each may delete, what earlier children already deleted, and the
    /// folders to prune once the last child ran.
    pub(crate) release: Option<std::sync::Arc<super::release::ReleaseScope>>,
    /// Where a `delete_source` run's write leaves its output claim: the
    /// claim lives until the release decides whether the source went.
    pub(crate) output_claim:
        Option<std::sync::Arc<std::sync::Mutex<Option<super::release::OutputClaim>>>>,
    /// The listing of the folder a `delete_source` run of `ps5.compress`
    /// packs, taken before the pack: the release keeps a folder that gained
    /// or changed a file since.
    pub(crate) listed_folder: Option<std::sync::Arc<super::release::FolderListing>>,
    /// The path keys and seeds are looked up beside when `input` is a temp
    /// copy of it: the organize unit behind a staged member or patched ROM.
    pub(crate) key_basis: Option<PathBuf>,
    /// The key file a `ps3.decrypt` took its disc key from, so its
    /// `delete_source` release deletes only that sibling. Clones of the
    /// request share it, so the release reads what the handler wrote.
    pub(crate) ps3_key_file: std::sync::Arc<std::sync::Mutex<Option<PathBuf>>>,
    /// The warnings about an ignored `keys` file this run already gave, so
    /// a recursive run warns once for all its children.
    pub(crate) key_notes: std::sync::Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    /// The input of a `ctr.cdn_to_cia` run is one 3DS title folder that must
    /// stay untouched: the TMD and ticket come from its direct children, a
    /// missing ticket is forged into private scratch, and free space is
    /// checked first. Organize sets it; the standalone command searches the
    /// folder as before.
    pub(crate) cdn_title_folder: bool,
    /// The walked inputs and taken names a templated recursive run shares
    /// with its children, so no templated name replaces either.
    pub(crate) templated: Option<std::sync::Arc<super::ops::TemplatedBatch>>,
}

impl std::fmt::Debug for RunContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunContext")
            .field("hash_cache", &self.hash_cache.is_some())
            .field("default_conflict", &self.default_conflict)
            .field("archive_selection", &self.archive_selection.is_some())
            .field("release", &self.release.is_some())
            .field("output_claim", &self.output_claim.is_some())
            .field("listed_folder", &self.listed_folder.is_some())
            .field("key_basis", &self.key_basis)
            .field("ps3_key_file", &self.ps3_key_file)
            .field("key_notes", &self.key_notes)
            .field("cdn_title_folder", &self.cdn_title_folder)
            .field("templated", &self.templated.is_some())
            .finish()
    }
}

/// Per-operation options accepted in a [`RunRequest`], validated
/// per-operation by the handler that reads them.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct RunOptions {
    pub config: Option<PathBuf>,
    pub preset: Option<String>,
    pub on_conflict: Option<String>,
    pub recursive: Option<bool>,
    pub output_dir: Option<PathBuf>,
    pub output_template: Option<String>,
    pub max_depth: Option<usize>,
    pub report: Option<PathBuf>,
    pub format: Option<String>,
    pub compression: Option<String>,
    pub block_size: Option<u32>,
    pub hunk_size: Option<u32>,
    pub codecs: Option<Vec<String>>,
    pub mode: Option<String>,
    pub parent: Option<PathBuf>,
    pub full: Option<bool>,
    pub fix: Option<bool>,
    pub level: Option<i32>,
    pub chunk_size: Option<u32>,
    pub skip_verify: Option<bool>,
    /// Wii partitions `rvl.convert` leaves out: `update`, `channel`.
    pub remove_partitions: Option<Vec<String>>,
    pub deep: Option<bool>,
    pub deep_verify: Option<bool>,
    pub algo: Option<String>,
    pub allow_encrypted: Option<bool>,
    pub content_hashes: Option<bool>,
    pub trim: Option<bool>,
    pub compress: Option<bool>,
    pub cleanup: Option<bool>,
    pub ensure_ticket_exists: Option<bool>,
    pub decrypt: Option<bool>,
    pub output_dir_cia: Option<PathBuf>,
    pub keys: Option<PathBuf>,
    pub block_size_exp: Option<u32>,
    pub key: Option<PathBuf>,
    /// 3DS seed database read instead of searching for `seeddb.bin`; a seed
    /// it lacks is an error, with no CDN fetch.
    pub seeddb: Option<PathBuf>,
    pub extensions: Option<String>,
    pub playlist_mode: Option<String>,
    pub api_base: Option<String>,
    pub input_checksum_min: Option<String>,
    pub input_checksum_max: Option<String>,
    pub inputs: Option<Vec<WupTitleInputOption>>,
    pub platform: Option<String>,
    pub dat_id: Option<String>,
    pub dat_name: Option<String>,
    pub subset: Option<String>,
    pub skip_space_check: Option<bool>,
    pub verify_after: Option<bool>,
    pub quick: Option<bool>,
    pub skip_probe: Option<bool>,
    pub media_patch: Option<bool>,
    pub title: Option<String>,
    pub disc_id: Option<String>,
    pub splash: Option<PathBuf>,
    pub icon0: Option<PathBuf>,
    pub pic1: Option<PathBuf>,
    pub dat: Option<bool>,
    pub move_source: Option<bool>,
    /// Deletes each converted input with every file it consists of once its
    /// output was written (and, with `verify_after`, passed its check), then
    /// the folders that leaves empty. Only operations whose output replaces
    /// their input accept it.
    pub delete_source: Option<bool>,
    /// The folder a single `delete_source` run was queued from: folder pruning stops there.
    pub source_root: Option<PathBuf>,
    pub playlists: Option<bool>,
    pub bundle: Option<bool>,
    /// Organize copies an Xbox full disc image instead of converting it to
    /// XISO.
    pub no_trim: Option<bool>,
    /// Organize copies a CHD v1-4, GCZ, or WIA instead of migrating it.
    pub no_migrate: Option<bool>,
    /// Organize never decrypts: an encrypted 3DS image is compressed as it
    /// is, a 3DS CDN title becomes an encrypted CIA, an encrypted PS3 ISO or
    /// a Wii U disc image is copied, and a Wii U CDN title or split WUD set
    /// is skipped.
    pub no_decrypt: Option<bool>,
    /// Organize copies a file in its current format instead of compressing
    /// it, and a cue or gdi set with its tracks renamed to match the sheet;
    /// a file inside an archive is extracted and copied uncompressed. An
    /// encrypted 3DS or PS3 image is only decrypted, a 3DS CDN title becomes a
    /// decrypted CIA, and a Wii U CDN title or a split WUD set is skipped.
    pub no_compress: Option<bool>,
    pub input_exclude: Option<Vec<String>>,
    pub filter_regex: Option<Vec<String>>,
    pub filter_regex_exclude: Option<Vec<String>>,
    pub filter_language: Option<Vec<String>>,
    pub filter_region: Option<Vec<String>>,
    pub no_type: Option<Vec<String>>,
    pub only_type: Option<Vec<String>>,
    pub only_retail: Option<bool>,
    pub single: Option<bool>,
    pub prefer_game_regex: Option<Vec<String>>,
    pub prefer_verified: Option<bool>,
    pub prefer_good: Option<bool>,
    pub prefer_language: Option<Vec<String>>,
    pub prefer_region: Option<Vec<String>>,
    pub prefer_revision: Option<String>,
    pub prefer_retail: Option<bool>,
    pub prefer_parent: Option<bool>,
    pub prefer_filename_regex: Option<Vec<String>>,
    pub dir_letter: Option<bool>,
    pub dir_letter_count: Option<usize>,
    pub dir_letter_limit: Option<usize>,
    pub dir_letter_group: Option<bool>,
    pub multi_disc_dirs: Option<bool>,
    pub zip_format: Option<String>,
    pub archive_format: Option<String>,
    pub zip_exclude: Option<String>,
    pub link_mode: Option<String>,
    pub symlink_relative: Option<bool>,
    pub remove_headers: Option<Vec<String>>,
    pub trim_add_padding: Option<bool>,
    pub patch: Option<Vec<PathBuf>>,
    /// The single patch file `patch.apply` applies.
    pub patch_file: Option<PathBuf>,
    pub patch_only: Option<bool>,
    pub clean: Option<bool>,
    pub clean_exclude: Option<Vec<String>>,
    pub clean_backup: Option<PathBuf>,
    pub move_delete_dirs: Option<String>,
    /// `nx.extract` writes only the RomFS. Neither this nor `exefs` set writes both.
    pub romfs: Option<bool>,
    /// `nx.extract` writes only the ExeFS. Neither this nor `romfs` set writes both.
    pub exefs: Option<bool>,
    /// Save type `ctr.gba_to_cia` gives the game, such as `flash-1m`; unset
    /// detects it.
    pub save_type: Option<String>,
    /// Whether `ctr.gba_to_cia` gives the game a real-time clock; unset
    /// detects it.
    pub rtc: Option<bool>,
    /// Title ID `ctr.gba_to_cia` writes, 16 hex digits; unset derives it from
    /// the ROM content.
    pub title_id: Option<String>,
    /// PNG or JPEG `ctr.gba_to_cia` uses as the HOME Menu icon.
    pub icon: Option<PathBuf>,
    /// PNG or JPEG `ctr.gba_to_cia` uses as the HOME Menu banner.
    pub banner: Option<PathBuf>,
}

/// One Wii U title input: a bare path, or a path with an explicit format
/// and key.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub enum WupTitleInputOption {
    Path(PathBuf),
    Object {
        path: PathBuf,
        format: Option<String>,
        key: Option<PathBuf>,
        key_path: Option<PathBuf>,
    },
}
