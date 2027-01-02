//! The organize planning phase: one [`UnitPlan`] per scanned unit, built by
//! staging, detecting, classifying, and templating before any global pass
//! (DAT matching, selection, layout) or execution runs.

use super::cdn::Platform;
use super::dat_match::StagedDigests;
use super::detail::{UNRECOGNIZED, UNSUPPORTED};
use super::ext_of;
use super::headers;
use super::place::LinkMode;
use super::select::path_key;
use crate::dat::tags::GameTags;
use crate::dat::units::DatUnit;
use crate::disc::cd::MAX_TRACKS;
use crate::info::{DetectedConsole, InfoOptions, InfoResult, SUPPORTED_INFO_EXTENSIONS};
use crate::microsoft::xdvdfs::PartitionKind;
use crate::runner::is_cancelled_error;
use crate::runner::models::{RunOptions, RunRequest};
use crate::sony::ps3::{Ps3Error, Ps3KeySource, Ps3Result};
use crate::trim::{Restore, TRIM_EXTS, detect_restore};
use crate::util::hash::Reshape;
use crate::util::template::{base_title_id, ctr_display_version, retro_label_for_ext};
use crate::util::{
    CancelToken, Cancelled, ChecksumBounds, ProgressReporter, ResolvedInput, TemplateTokens,
    apply_template,
};
use anyhow::{Context, Result};
use globset::GlobSet;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

/// What organize plans to do with one unit.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Action {
    /// Hand the unit to a child conversion op writing `ext`. `ext` is owned
    /// because the 3DS target extension comes from the z3ds map at runtime.
    Convert {
        op: &'static str,
        ext: String,
        format: Option<&'static str>,
    },
    /// Zip the source as a single member (cartridge ROMs, DS).
    Zip,
    /// The file is already in its best shape; place a copy.
    Copy,
    /// Place a filesystem link to the source instead of a copy. `link_mode`
    /// turns a Copy into a Link at plan time, and a Zip whose source archive
    /// needs no repacking at placement.
    Link,
}

/// The row-facing verb for an action: the child op name or
/// "zip" | "copy" | "link".
pub(super) fn action_label(action: &Action) -> String {
    match action {
        Action::Convert { op, .. } => (*op).to_string(),
        Action::Zip => "zip".to_string(),
        Action::Copy => "copy".to_string(),
        Action::Link => "link".to_string(),
    }
}

/// The hash-verified Playmatch match behind a unit, when one exists.
#[derive(Debug)]
pub(super) struct GameRef {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub dat_name: Option<String>,
    pub platform: Option<String>,
    pub tags: GameTags,
}

/// Whether a planned unit stays in the run or is dropped with a reason.
/// Skipped plans still carry their tokens so their row can name a console.
#[derive(Debug, PartialEq)]
pub(super) enum Decision {
    Keep,
    Skip(String),
}

/// Member facts computed from an archive extraction while planning.
pub(super) struct MemberFacts {
    pub basis: PathBuf,
    pub digests: Option<StagedDigests>,
    pub crc: Option<u32>,
    /// A copied cue or gdi sheet's tracks in sheet order, resolved beside
    /// `basis` like a scanned set's; empty for any other member. Its outputs
    /// are handled long after the staging is gone.
    pub tracks: Vec<PathBuf>,
}

/// One unit's plan: its action, naming tokens, header/trim facts, and
/// (after the global passes) its desired output path.
pub(super) struct UnitPlan {
    /// Index of the unit this plan belongs to in the scanned `units` slice.
    pub index: usize,
    /// The unit's display path: the archive or plain file it came from.
    pub source: PathBuf,
    /// Lowercase extension of the detection source: the staged member for
    /// archives, else the file; empty for Skip plans.
    pub source_ext: String,
    /// Meaningless for Skip plans; [`Decision::Skip`] gates every dispatch.
    pub action: Action,
    /// Naming tokens; basename starts as the source stem and is replaced by
    /// the DAT stem via `apply_dat_naming`.
    pub tokens: TemplateTokens,
    /// The unit's directory relative to the scan root (`{input_dir}`).
    pub input_subdir: PathBuf,
    pub game: Option<GameRef>,
    pub header: Option<headers::RomHeader>,
    /// Bytes to skip when writing the source (console header strip).
    pub strip: u64,
    /// How to restore a trimmed cartridge ROM, detected whether or not the
    /// run restores it; `None` once a DAT verified the file as it is.
    pub trim: Option<Restore>,
    /// Bytes to leave off the end when writing (a restore footer); 0 = none.
    pub drop_tail: u64,
    /// Bytes to append when writing (trim padding); 0 = none.
    pub pad: u64,
    /// Fill byte for `pad` padding: the one `trim` names, or the one a DAT
    /// match verified the padded form against.
    pub pad_fill: u8,
    /// This plan is a patched variant of `units[index]`, built from this
    /// patch file.
    pub patch: Option<PathBuf>,
    /// Why staging failed, on the Skip plans a non-recognition staging
    /// failure produces; the execute loop turns these into Failed rows.
    pub staging_error: Option<String>,
    /// Why the output path could not be resolved (a template failure); the
    /// execute loop turns this into a Failed row.
    pub output_error: Option<String>,
    /// Why DAT matching degraded the unit to keep-name; clean suspends for
    /// the run so the unit's previous DAT-named output survives.
    pub match_error: Option<String>,
    /// Archive member facts. Present only for Keep plans of staged archives.
    pub member: Option<MemberFacts>,
    /// The desired output path; `None` until `resolve_paths` runs.
    pub desired: Option<PathBuf>,
    pub decision: Decision,
}

impl UnitPlan {
    /// The extension the written payload carries: the headerless extension
    /// when a console header is stripped, else the source's own.
    pub(super) fn payload_ext(&self) -> &str {
        if self.strip > 0 {
            self.header
                .as_ref()
                .and_then(|header| header.headerless_ext)
                .unwrap_or(&self.source_ext)
        } else {
            &self.source_ext
        }
    }

    /// What a zip or copy placement changes about the source's bytes.
    pub(super) fn reshape(&self) -> Reshape {
        Reshape {
            skip: self.strip,
            drop_tail: self.drop_tail,
            pad: self.pad,
            fill: self.pad_fill,
        }
    }

    /// Whether the written payload differs from the source, so the source can
    /// be neither linked, moved, nor passed through as it is.
    pub(super) fn rewrites_payload(&self) -> bool {
        self.strip > 0 || self.drop_tail > 0 || self.pad > 0
    }

    /// Whether the plan only decrypts a 3DS image to its own extension
    /// (`no_compress`), rather than decrypting and compressing it.
    pub(super) fn decrypts_only(&self) -> bool {
        matches!(
            &self.action,
            Action::Convert { op: "ctr.decrypt", ext, .. } if *ext == self.source_ext
        )
    }

    /// The compress op that also decrypts, when the plan decrypts a 3DS or
    /// PS3 image to a compressed format.
    pub(super) fn decrypting_compress_op(&self) -> Option<&'static str> {
        match &self.action {
            Action::Convert { ext, .. } if *ext == self.source_ext => None,
            Action::Convert {
                op: "ctr.decrypt", ..
            } => Some("ctr.compress"),
            Action::Convert {
                op: "ps3.decrypt", ..
            } => Some("chd.compress"),
            _ => None,
        }
    }

    /// Whether the plan converts a PS3 ISO to CHD, decrypting it or not.
    pub(super) fn converts_ps3_to_chd(&self) -> bool {
        self.tokens.console.as_deref() == Some("PS3")
            && matches!(&self.action, Action::Convert { ext, .. } if ext == "chd")
    }
}

/// Plans every unit and retains staged archive members for execution within
/// the [`RETAIN_CAP`] budget. DAT digests and patch CRCs are computed before
/// retention. Under `bundle`, each unit's 3DS title is read while its
/// staging lives, indexed like `units`. A dry run advances `progress` here,
/// since this is where it spends its time.
#[allow(clippy::too_many_arguments)]
pub(super) async fn plan_units(
    req: &RunRequest,
    units: &[DatUnit],
    root: &Path,
    link_mode: Option<LinkMode>,
    bounds: Option<&ChecksumBounds>,
    patch_index: &super::patch::PatchIndex,
    progress: &dyn ProgressReporter,
    file_progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<(
    Vec<UnitPlan>,
    Vec<Option<ResolvedInput>>,
    Vec<Option<super::bundle::CtrTitle>>,
)> {
    let budget = crate::util::available_space(&std::env::temp_dir())
        .unwrap_or(0)
        .saturating_div(4)
        .min(RETAIN_CAP);
    let mut retention = Retention {
        budget,
        used: 0,
        stopped: false,
    };
    let mut plans = Vec::with_capacity(units.len());
    let overwrite_invalid =
        super::conflict_policy(req)? == crate::util::ConflictPolicy::OverwriteInvalid;
    let mut stagings: Vec<Option<ResolvedInput>> =
        std::iter::repeat_with(|| None).take(units.len()).collect();
    let bundle = req.options.bundle == Some(true);
    let mut titles = Vec::with_capacity(units.len());
    let continuations = super::split_continuations(units);
    for (index, unit) in units.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        let primary = unit.display_path();
        let staged = if continuations.contains(&super::entry_location(primary)) {
            Ok(None)
        } else {
            stage_for_plan(primary, cancel, &mut retention, &mut stagings).await
        };
        let (plan, resolved) = plan_unit(
            req,
            index,
            unit,
            root,
            link_mode,
            &continuations,
            staged,
            bounds,
            patch_index,
            progress,
            file_progress,
            cancel,
        )
        .await?;
        titles.push(if bundle {
            super::bundle::probe_title(&plan, unit, resolved.as_ref(), progress, cancel).await?
        } else {
            None
        });
        if (!req.dry_run || dry_run_retains(&plan, overwrite_invalid, patch_index))
            && matches!(plan.decision, Decision::Keep)
            && let Some(resolved) = resolved
        {
            // Any staging that still fits is kept: one oversized archive
            // early in the run must not cost every later unit its staging.
            let staged_bytes = resolved.staged_bytes();
            if !retention.stopped
                && retention
                    .used
                    .checked_add(staged_bytes)
                    .is_some_and(|used| used <= retention.budget)
            {
                retention.used += staged_bytes;
                stagings[index] = Some(resolved);
            }
        }
        plans.push(plan);
        if req.dry_run {
            progress.batch_advance(unit.size_bytes());
            progress.inc(1);
        }
    }
    Ok((plans, stagings, titles))
}

/// Whether a dry run keeps this plan's staging for execution: only the
/// paths that read member bytes in a dry run need it (a migrate's legacy
/// format probe, the source digest overwrite-invalid compares an existing
/// output against, a patch application), mirroring `dry_run_needs_member`.
/// Output paths are not resolved yet, so every place action under
/// overwrite-invalid qualifies.
fn dry_run_retains(
    plan: &UnitPlan,
    overwrite_invalid: bool,
    patch_index: &super::patch::PatchIndex,
) -> bool {
    let action_reads = match &plan.action {
        Action::Convert { op, .. } => matches!(*op, "dol.migrate" | "rvl.migrate"),
        Action::Zip | Action::Copy | Action::Link => overwrite_invalid,
    };
    action_reads
        || plan
            .member
            .as_ref()
            .and_then(|member| member.crc)
            .is_some_and(|crc| patch_index.contains(crc))
}

/// Upper bound on extracted archive members kept from planning until their
/// unit executes, so a real run extracts each archive once. The budget is
/// this cap or a quarter of the temp volume's free space, whichever is
/// smaller: a RAM-backed /tmp and outputs written to the same volume both
/// keep their headroom. Units past the budget extract again at execution
/// (a plain copy then moves that extraction into place instead of copying).
const RETAIN_CAP: u64 = 16 * 1024 * 1024 * 1024;

/// Retention state for one run: every staging that fits the budget is
/// kept, in unit order. `stopped` is set once a temp-space shortfall forced
/// an eviction, and nothing is retained after it.
struct Retention {
    budget: u64,
    used: u64,
    stopped: bool,
}

/// Stages one unit for planning. Running out of temp space while earlier
/// stagings are retained evicts them all, stops retention, and retries
/// once, so retention never causes a staging error of its own. Any other
/// staging error (a corrupt archive) leaves retention alone.
async fn stage_for_plan(
    primary: &Path,
    cancel: &CancelToken,
    retention: &mut Retention,
    stagings: &mut [Option<ResolvedInput>],
) -> Result<Option<ResolvedInput>> {
    match stage_unit(primary, cancel).await {
        Ok(resolved) => Ok(resolved),
        Err(err)
            if err
                .chain()
                .any(|cause| cause.is::<crate::util::TempSpaceShortfall>())
                && stagings.iter().any(Option::is_some) =>
        {
            stagings.iter_mut().for_each(|staging| *staging = None);
            retention.used = 0;
            retention.stopped = true;
            stage_unit(primary, cancel).await
        }
        Err(err) => Err(err),
    }
}

/// Sets the console label and its frontend variant together, so frontend
/// folder tokens never trail the console fallback.
pub(super) fn set_console(tokens: &mut TemplateTokens, label: Option<&str>, ext: &str) {
    tokens.console = label.map(str::to_string);
    tokens.frontend_console =
        crate::util::template::frontend_console_label(tokens.console.as_deref(), ext);
}

/// Validates `remove_headers` up front: every entry must name a detected
/// header extension, or be `all` (strip any detected header) or `none`
/// (strip nothing). A typo would otherwise silently strip nothing.
pub(super) fn validate_remove_headers(list: &[String]) -> Result<()> {
    for entry in list {
        let entry = entry.to_ascii_lowercase();
        if entry == "all" || entry == "none" {
            continue;
        }
        if !headers::KNOWN_EXTS.contains(&entry.as_str()) {
            return Err(crate::runner::invalid_arg(format!(
                "invalid remove_headers entry {entry:?}; expected one of {:?}, \"all\" or \"none\"",
                headers::KNOWN_EXTS
            )));
        }
    }
    Ok(())
}

/// Plans one unit: stage → detect → info → classify → tokens. Archive
/// member facts are computed before its staging is retained or dropped.
#[allow(clippy::too_many_arguments)]
async fn plan_unit(
    req: &RunRequest,
    index: usize,
    unit: &DatUnit,
    root: &Path,
    link_mode: Option<LinkMode>,
    continuations: &HashSet<PathBuf>,
    staged: Result<Option<ResolvedInput>>,
    bounds: Option<&ChecksumBounds>,
    patch_index: &super::patch::PatchIndex,
    progress: &dyn ProgressReporter,
    file_progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<(UnitPlan, Option<ResolvedInput>)> {
    let primary = unit.display_path().to_path_buf();

    // A split WUD continuation a scanned game_part1.wud owns converts
    // together with it and never dispatches on its own: its bytes are a
    // slice of the part1 disc, and converting it would fail as a truncated
    // image. A numbered file no scanned set reads (a stray case twin, or a
    // part past a gap) is not skipped, so it plans and reports on its own.
    if continuations.contains(&super::entry_location(&primary)) {
        // Under `no_decrypt` or `no_compress` the set is skipped as a whole.
        let reason =
            if req.options.no_decrypt == Some(true) || req.options.no_compress == Some(true) {
                "skipped with game_part1.wud"
            } else {
                "converted together with game_part1.wud"
            };
        return Ok((
            skip_plan(index, unit, root, &primary, reason.to_string()),
            None,
        ));
    }

    if let Some(dir) = super::cdn::title_dir(unit) {
        let basename = dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let subdir = dir
            .parent()
            .and_then(|parent| parent.strip_prefix(root).ok())
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let tmd = primary.clone();
        let platform = tokio::task::spawn_blocking(move || super::cdn::tmd_platform(&tmd))
            .await
            .context("reading a CDN title's TMD")?;
        // Grouping read this header already, so only a TMD changed since
        // fails here.
        let plan = match platform {
            Ok(Some((platform, title_id, version))) => cdn_plan(
                index,
                unit,
                basename,
                subdir,
                platform,
                title_id,
                version,
                &req.options,
            ),
            Ok(None) => skip_plan(index, unit, root, &primary, UNRECOGNIZED.to_string()),
            Err(err) => {
                progress.warn(&format!("{}: {err:#}", primary.display()));
                skip_plan(index, unit, root, &primary, UNRECOGNIZED.to_string())
            }
        };
        return Ok((plan, None));
    }

    // Archive inputs are staged before detection; any staging failure keeps
    // today's skip/failed-row and clean-suspension behavior.
    let resolved = match staged {
        Ok(resolved) => resolved,
        Err(err) if is_cancelled_error(&err) => return Err(err),
        // A CDN title's files carry no extension to pick a member by, so an
        // archive without a convertible image may still hold one.
        Err(err) if err.chain().any(|e| e.is::<crate::util::NoMatchingMember>()) => {
            let path = primary.clone();
            let token = cancel.clone();
            let probed =
                tokio::task::spawn_blocking(move || super::cdn::probe_archive(&path, &token))
                    .await
                    .context("probing archive input")?;
            let plan = match probed {
                Ok(super::cdn::ArchiveProbe::One(title)) => {
                    let basename = crate::util::archive::strip_archive_ext(
                        primary.file_name().unwrap_or_default(),
                    );
                    cdn_plan(
                        index,
                        unit,
                        basename,
                        input_subdir(unit, root),
                        title.platform,
                        title.title_id,
                        title.version,
                        &req.options,
                    )
                }
                Ok(super::cdn::ArchiveProbe::Several) => skip_plan(
                    index,
                    unit,
                    root,
                    &primary,
                    "holds several CDN titles; an archive converts only one".to_string(),
                ),
                Ok(super::cdn::ArchiveProbe::NotCdn) => {
                    skip_plan(index, unit, root, &primary, UNRECOGNIZED.to_string())
                }
                Err(_) if cancel.is_cancelled() => return Err(Cancelled.into()),
                Err(err) => {
                    progress.warn(&format!("{}: {err:#}", primary.display()));
                    skip_plan(index, unit, root, &primary, UNRECOGNIZED.to_string())
                }
            };
            return Ok((plan, None));
        }
        Err(err) => {
            progress.warn(&err.to_string());
            let detail = error_detail(&err);
            let mut plan = skip_plan(index, unit, root, &primary, detail.clone());
            plan.staging_error = Some(detail);
            return Ok((plan, None));
        }
    };
    let source: &Path = resolved
        .as_ref()
        .map_or(primary.as_path(), ResolvedInput::path);
    let source_ext = ext_of(source).to_ascii_lowercase();

    // Detection opens a .zar, and info parsing (banner decode, PNG render
    // for Wii discs) is disk-heavy: both belong on the blocking pool like
    // every other read.
    let info_source = source.to_path_buf();
    let info_keys = req.options.keys.clone();
    let info_key = req.options.key.clone();
    let info_seeddb = req.options.seeddb.clone();
    let info_basis = primary.clone();
    let is_iso = source_ext == "iso";
    let (kind, info, ps3_iso) = tokio::task::spawn_blocking(move || {
        let kind = crate::info::detect_console(&info_source).ok();
        let ps3_iso = (is_iso && kind == Some(DetectedConsole::Ps3)).then(|| {
            let key = Ps3KeySource::new(&info_basis, &info_source, info_key.clone());
            crate::sony::ps3::check_decrypted(&info_source, &key)
        });
        let info = crate::info::read_info(
            &info_source,
            &InfoOptions {
                keys_path: info_keys,
                parent_path: None,
                key: info_key,
                basis: Some(info_basis),
                seeddb: info_seeddb,
            },
        );
        (kind, info.ok(), ps3_iso)
    })
    .await
    .unwrap_or_default();
    let Some(kind) = kind else {
        return Ok((
            skip_plan(index, unit, root, &primary, UNRECOGNIZED.to_string()),
            None,
        ));
    };
    let classified = match &ps3_iso {
        Some(decrypted) => Ok(classify_ps3_iso(decrypted, &req.options)),
        None => classify(kind, info.as_ref(), source, &req.options),
    };
    let action = match classified {
        Ok(action) => action,
        Err(reason) => {
            // The classify-skip row still carries the console column.
            let plan = skip_plan_with_tokens(index, unit, root, source, info.as_ref(), reason);
            return Ok((plan, None));
        }
    };
    // A copy would place only a split WUD set's first part, while `--move`
    // releases every part of it.
    if action == Action::Copy
        && kind == DetectedConsole::Wup
        && super::unit_source_files(unit).len() > 1
    {
        let plan = skip_plan_with_tokens(
            index,
            unit,
            root,
            source,
            info.as_ref(),
            "a split WUD set cannot be copied as it is; join its parts into one .wud first",
        );
        return Ok((plan, None));
    }
    // Only `no_compress` copies a sheet. One staged out of an archive is
    // copied as a set with the tracks staged beside it, read while the
    // staging lives.
    let tracks = match &resolved {
        Some(resolved)
            if action == Action::Copy && matches!(source_ext.as_str(), "cue" | "gdi") =>
        {
            match super::cue_set::staged_tracks(resolved.path(), resolved.output_basis()).await {
                Ok(tracks) => tracks,
                Err(err) => {
                    progress.warn(&format!("{}: {err:#}", primary.display()));
                    let detail = error_detail(&err);
                    let mut plan = skip_plan(index, unit, root, &primary, detail.clone());
                    plan.staging_error = Some(detail);
                    return Ok((plan, None));
                }
            }
        }
        _ => Vec::new(),
    };
    let set_tracks = match unit {
        DatUnit::CueSet { bins, .. } => bins.len(),
        _ => tracks.len(),
    };
    if action == Action::Copy && set_tracks > MAX_TRACKS {
        let plan = skip_plan_with_tokens(
            index,
            unit,
            root,
            source,
            info.as_ref(),
            &format!("a cue or gdi set with more than {MAX_TRACKS} tracks cannot be copied"),
        );
        return Ok((plan, None));
    }

    // `link_mode` turns a Copy into a Link at plan time.
    let action = if link_mode.is_some() && action == Action::Copy {
        Action::Link
    } else {
        action
    };
    // The naming tokens' extension: the convert target's, "zip" for a zip,
    // else the source's own.
    let tokens_ext = match &action {
        Action::Convert { ext, .. } => ext.clone(),
        Action::Zip => "zip".to_string(),
        Action::Copy | Action::Link => ext_of(source).to_string(),
    };

    // Console label fallbacks: the shared table first, then a cartridge
    // extension guess for Retro files whose header did not parse. The DAT
    // platform fallback (and the rename stem) is applied later by
    // `apply_dat_naming`, once matching has run.
    let mut tokens = TemplateTokens::new(info.as_ref(), source, &tokens_ext);
    if tokens.console.is_none() {
        set_console(&mut tokens, crate::info::console_label(kind), &source_ext);
    }
    if tokens.console.is_none() && kind == DetectedConsole::Retro {
        set_console(&mut tokens, retro_label_for_ext(&source_ext), &source_ext);
    }

    // Header stripping and trim padding are detected for cartridge-class
    // plain files; both are inert until the matching option is set.
    let mut header = None;
    let mut trim = None;
    let mut strip = 0u64;
    let mut drop_tail = 0u64;
    let mut pad = 0u64;
    if matches!(kind, DetectedConsole::Retro | DetectedConsole::Ntr)
        && matches!(unit, DatUnit::File(_))
    {
        let size = std::fs::metadata(source).map(|m| m.len()).unwrap_or(0);
        header = headers::detect_header(&source_ext, size, &read_head(source));
        if TRIM_EXTS.contains(&source_ext.as_str()) {
            // A ROM that cannot be restored is placed as it is.
            trim = std::fs::File::open(source)
                .ok()
                .and_then(|mut rom| detect_restore(&mut rom).ok().flatten());
        }
        if let Some(detected) = &header
            && let Some(list) = req.options.remove_headers.as_ref()
            // `all` strips any detected header; `none` names no header
            // extension, so it strips nothing. An actually empty list
            // strips every detected header.
            && (list.is_empty()
                || list
                    .iter()
                    .any(|e| e.eq_ignore_ascii_case("all") || e.eq_ignore_ascii_case(&source_ext)))
        {
            strip = detected.len;
        }
        // Data may be missing from an incomplete ROM, so only a DAT match
        // gets it padded.
        if req.options.trim_add_padding == Some(true)
            && let Some(restore) = &trim
            && !restore.is_incomplete()
        {
            drop_tail = size.saturating_sub(restore.data_len);
            pad = restore.restored_len - restore.data_len;
        }
    }

    // A split dump's fixed `game_part1` stem would send every set to the
    // same output name: name the unit after the folder it sits in.
    if matches!(kind, DetectedConsole::Wup)
        && crate::nintendo::wup::disc::sector_stream::split_part_number(&primary).is_some()
        && let Some(dir_name) = primary
            .parent()
            .and_then(|dir| dir.file_name())
            .and_then(|name| name.to_str())
    {
        tokens.basename = dir_name.to_string();
    }

    let member = if let Some(resolved) = resolved.as_ref() {
        let basis = resolved.output_basis().to_path_buf();
        let digests = if let Some(bounds) = bounds {
            Some(
                super::dat_match::digest_staged(
                    &primary,
                    resolved.path(),
                    &basis,
                    bounds,
                    header.as_ref().map(|header| header.len),
                    trim,
                    req.ctx
                        .hash_cache
                        .as_deref()
                        .filter(|_| resolved.sole_member()),
                    file_progress,
                    cancel,
                )
                .await?,
            )
        } else {
            None
        };
        let crc = if patch_index.is_empty() {
            None
        } else {
            let path = resolved.path().to_path_buf();
            let worker_cancel = cancel.clone();
            match tokio::task::spawn_blocking(move || {
                crate::util::hash::crc32_of_file(&path, &worker_cancel)
            })
            .await
            {
                Ok(Ok(crc)) => Some(crc),
                Ok(Err(err)) => {
                    let err = anyhow::Error::from(err);
                    if is_cancelled_error(&err) {
                        return Err(err);
                    }
                    progress.warn(&err.to_string());
                    None
                }
                Err(_err) if cancel.is_cancelled() => return Err(Cancelled.into()),
                Err(err) => {
                    progress.warn(&err.to_string());
                    None
                }
            }
        };
        Some(MemberFacts {
            basis,
            digests,
            crc,
            tracks,
        })
    } else {
        None
    };
    let plan = UnitPlan {
        index,
        source: primary,
        source_ext,
        action,
        tokens,
        input_subdir: input_subdir(unit, root),
        game: None,
        header,
        strip,
        trim,
        drop_tail,
        pad,
        pad_fill: trim.map_or(0xFF, |restore| restore.fill),
        patch: None,
        staging_error: None,
        output_error: None,
        match_error: None,
        member,
        desired: None,
        decision: Decision::Keep,
    };
    Ok((plan, resolved))
}

/// A Keep plan converting a CDN title of `platform`, a 3DS title to a
/// decrypted `.zcia`, a Wii U title to a `.wua`, and a Wii title to a
/// `.wad`, named `basename`: the title folder's name, or the archive's
/// without its extension. Its tokens carry the TMD's `title_id` and
/// `version`. Under `no_decrypt` a 3DS title becomes an encrypted `.cia`,
/// under `no_compress` a decrypted one, and under either a Wii U title is
/// skipped.
#[allow(clippy::too_many_arguments)]
fn cdn_plan(
    index: usize,
    unit: &DatUnit,
    basename: String,
    input_subdir: PathBuf,
    platform: Platform,
    title_id: u64,
    version: u16,
    options: &RunOptions,
) -> UnitPlan {
    let target = platform.target();
    let no_decrypt = options.no_decrypt == Some(true);
    let no_compress = options.no_compress == Some(true);
    let ext = if (no_decrypt || no_compress) && platform == Platform::Ctr {
        "cia"
    } else {
        target.ext
    };
    let mut tokens = TemplateTokens::new(None, unit.display_path(), ext);
    tokens.basename = basename;
    set_console(&mut tokens, crate::info::console_label(target.console), "");
    tokens.version = Some(version.to_string());
    let content_kind = match platform {
        Platform::Ctr => {
            tokens.display_version = Some(ctr_display_version(version));
            crate::nintendo::ctr::info::content_kind_from_title_id(&format!("{title_id:016X}"))
        }
        Platform::Wup => crate::nintendo::wup::info::content_kind_from_title_id(title_id),
        Platform::Rvl => None,
    };
    if platform != Platform::Rvl {
        tokens.title_id = Some(format!("{title_id:016X}"));
        tokens.base_title_id = Some(format!("{:016X}", base_title_id(title_id)));
        tokens.content_type = content_kind.map(|kind| kind.display_name().to_string());
    }
    UnitPlan {
        index,
        source: unit.display_path().to_path_buf(),
        source_ext: String::new(),
        action: Action::Convert {
            op: target.op,
            ext: ext.to_string(),
            format: None,
        },
        tokens,
        input_subdir,
        game: None,
        header: None,
        strip: 0,
        trim: None,
        drop_tail: 0,
        pad: 0,
        pad_fill: 0xFF,
        patch: None,
        staging_error: None,
        output_error: None,
        match_error: None,
        member: None,
        desired: None,
        decision: match platform {
            Platform::Wup if no_decrypt => Decision::Skip(
                "--no-decrypt cannot keep a Wii U CDN title encrypted; it only converts to WUA"
                    .to_string(),
            ),
            Platform::Wup if no_compress => Decision::Skip(
                "--no-compress cannot keep a Wii U CDN title uncompressed; it only converts to WUA"
                    .to_string(),
            ),
            _ => Decision::Keep,
        },
    }
}

/// A Skip plan for a unit that never became actionable: unrecognized
/// content, a staging failure (with `staging_error` set), or a split WUD
/// continuation. Tokens stay minimal (console `None`), matching the row
/// these plans produce.
fn skip_plan(
    index: usize,
    unit: &DatUnit,
    root: &Path,
    primary: &Path,
    reason: String,
) -> UnitPlan {
    let tokens = TemplateTokens::new(None, primary, "");
    UnitPlan {
        index,
        source: unit.display_path().to_path_buf(),
        source_ext: String::new(),
        action: Action::Copy,
        tokens,
        input_subdir: input_subdir(unit, root),
        game: None,
        header: None,
        strip: 0,
        trim: None,
        drop_tail: 0,
        pad: 0,
        pad_fill: 0x00,
        patch: None,
        staging_error: None,
        output_error: None,
        match_error: None,
        member: None,
        desired: None,
        decision: Decision::Skip(reason),
    }
}

/// A Skip plan for a unit classify declined; its tokens keep the console
/// fallbacks so the row's console column still names a system.
fn skip_plan_with_tokens(
    index: usize,
    unit: &DatUnit,
    root: &Path,
    source: &Path,
    info: Option<&InfoResult>,
    reason: &str,
) -> UnitPlan {
    let mut tokens = TemplateTokens::new(info, source, "");
    if tokens.console.is_none() {
        let ext_lower = ext_of(source).to_ascii_lowercase();
        set_console(&mut tokens, retro_label_for_ext(ext_of(source)), &ext_lower);
    }
    UnitPlan {
        index,
        source: unit.display_path().to_path_buf(),
        source_ext: String::new(),
        action: Action::Copy,
        tokens,
        input_subdir: input_subdir(unit, root),
        game: None,
        header: None,
        strip: 0,
        trim: None,
        drop_tail: 0,
        pad: 0,
        pad_fill: 0x00,
        patch: None,
        staging_error: None,
        output_error: None,
        match_error: None,
        member: None,
        desired: None,
        decision: Decision::Skip(reason.to_string()),
    }
}

/// The unit's directory relative to the scan root.
fn input_subdir(unit: &DatUnit, root: &Path) -> PathBuf {
    unit.display_path()
        .parent()
        .and_then(|dir| dir.strip_prefix(root).ok())
        .map(Path::to_path_buf)
        .unwrap_or_default()
}

/// The first 512 bytes of a file, for header detection; an empty vec when
/// the file cannot be read.
fn read_head(path: &Path) -> Vec<u8> {
    let mut buf = vec![0u8; 512];
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut filled = 0;
    while filled < buf.len() {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(_) => break,
        }
    }
    buf.truncate(filled);
    buf
}

/// Stages an archive input into a temp extraction, or `None` for a plain
/// file. Cancellation propagates; any other staging failure is returned
/// for the caller to record: an archive without a matching member skips
/// as unrecognized, anything else becomes a Failed row and suspends
/// clean.
pub(super) async fn stage_unit(
    primary: &Path,
    cancel: &CancelToken,
) -> Result<Option<ResolvedInput>> {
    if !crate::util::is_archive_path(primary) {
        return Ok(None);
    }
    let path = primary.to_path_buf();
    let token = cancel.clone();
    match tokio::task::spawn_blocking(move || {
        crate::util::resolve_input(&path, SUPPORTED_INFO_EXTENSIONS, &token)
    })
    .await
    .context("staging archive input")?
    {
        Ok(resolved) => Ok(Some(resolved)),
        Err(err) if Cancelled::in_chain(&err) || cancel.is_cancelled() => {
            Err(anyhow::Error::from(Cancelled))
        }
        Err(err) => Err(err),
    }
}

/// The action table: maps a detected console plus parsed info to the best
/// archival action for the unit's source extension, unless `options` keeps
/// the source format (`no_trim`, `no_migrate`, `no_compress`) or its
/// encryption (`no_decrypt`). `Err` carries the skip reason.
pub(super) fn classify(
    kind: DetectedConsole,
    info: Option<&InfoResult>,
    source: &Path,
    options: &RunOptions,
) -> Result<Action, &'static str> {
    let ext = ext_of(source).to_ascii_lowercase();
    let no_trim = options.no_trim == Some(true);
    let no_migrate = options.no_migrate == Some(true);
    let no_decrypt = options.no_decrypt == Some(true);
    let no_compress = options.no_compress == Some(true);
    match kind {
        DetectedConsole::Dol => match ext.as_str() {
            "iso" | "gcm" if no_compress => Ok(Action::Copy),
            "iso" | "gcm" => Ok(dol_rvl_convert("dol.compress")),
            "gcz" if no_migrate => Ok(Action::Copy),
            "gcz" => Ok(Action::Convert {
                op: "dol.migrate",
                ext: "rvz".to_string(),
                format: None,
            }),
            "rvz" => Ok(Action::Copy),
            _ => Err(UNRECOGNIZED),
        },
        DetectedConsole::Rvl => match ext.as_str() {
            "iso" | "wbfs" if no_compress => Ok(Action::Copy),
            "iso" | "wbfs" => Ok(dol_rvl_convert("rvl.compress")),
            "gcz" | "wia" if no_migrate => Ok(Action::Copy),
            "gcz" | "wia" => Ok(Action::Convert {
                op: "rvl.migrate",
                ext: "rvz".to_string(),
                format: None,
            }),
            "rvz" => Ok(Action::Copy),
            _ => Err(UNRECOGNIZED),
        },
        // A Wii CDN folder converts before detection; a `.wad` stays as it is.
        DetectedConsole::Wad => Err(UNRECOGNIZED),
        DetectedConsole::Ctr => match ext.as_str() {
            "cia" | "cci" | "3ds" | "cxi" | "3dsx" => {
                // AM6: the compressed extension comes from the z3ds map
                // (cia -> zcia, cci/3ds -> zcci, cxi -> zcxi, 3dsx -> z3dsx).
                // An encrypted CIA or cartridge image goes to a compress child
                // with decrypt on (`run_conversion`); under `no_decrypt` it is
                // compressed as it is. Under `no_compress` it is only
                // decrypted, to the source's own extension, and anything else
                // is copied. A CIA whose title key is missing cannot decrypt,
                // so it is compressed or copied as it is; a missing NCCH key
                // leaves the action alone.
                let encrypted = matches!(
                    info,
                    Some(InfoResult::Ctr(ctr))
                        if !ctr.content_unread
                            && (ctr.ncch_encrypted || ctr.cia_contents.iter().any(|c| c.encrypted))
                );
                let decrypt =
                    encrypted && !no_decrypt && matches!(ext.as_str(), "cia" | "cci" | "3ds");
                if no_compress {
                    return Ok(if decrypt {
                        Action::Convert {
                            op: "ctr.decrypt",
                            ext,
                            format: None,
                        }
                    } else {
                        Action::Copy
                    });
                }
                let op = if decrypt {
                    "ctr.decrypt"
                } else {
                    "ctr.compress"
                };
                let compressed = crate::nintendo::ctr::z3ds::derive_compressed_path(source);
                let ext = compressed
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("z3ds")
                    .to_string();
                Ok(Action::Convert {
                    op,
                    ext,
                    format: None,
                })
            }
            "zcia" | "zcci" | "zcxi" | "z3dsx" | "ncch" | "bcia" | "bcci" | "bcxi" => {
                Ok(Action::Copy)
            }
            _ => Err(UNRECOGNIZED),
        },
        DetectedConsole::Nx => match ext.as_str() {
            "nsp" | "xci" if no_compress => Ok(Action::Copy),
            "nsp" => Ok(Action::Convert {
                op: "nx.compress",
                ext: "nsz".to_string(),
                format: None,
            }),
            "xci" => Ok(Action::Convert {
                op: "nx.compress",
                ext: "xcz".to_string(),
                format: None,
            }),
            "nsz" | "xcz" | "nca" => Ok(Action::Copy),
            _ => Err(UNRECOGNIZED),
        },
        // Decrypted Switch archives are never recompressed or DAT-matched.
        DetectedConsole::Nup | DetectedConsole::Nxar => Err(UNSUPPORTED),
        DetectedConsole::NxRaw => Err(UNRECOGNIZED),
        DetectedConsole::Wup => match ext.as_str() {
            // A WUA is decrypted and compressed, so either flag keeps the
            // disc image.
            "wud" | "wux" if no_decrypt || no_compress => Ok(Action::Copy),
            "wud" | "wux" => Ok(Action::Convert {
                op: "wup.compress",
                ext: "wua".to_string(),
                format: None,
            }),
            "wua" => Ok(Action::Copy),
            _ => Err(UNRECOGNIZED),
        },
        DetectedConsole::Chd => match info {
            Some(InfoResult::Chd(chd)) if chd.version < 5 && !no_migrate => Ok(Action::Convert {
                op: "chd.migrate",
                ext: "chd".to_string(),
                format: None,
            }),
            _ => Ok(Action::Copy),
        },
        DetectedConsole::Cso => Ok(Action::Copy),
        DetectedConsole::Psx => match ext.as_str() {
            // A cue set copies as a set: every track with its sheet.
            "cue" | "iso" if no_compress => Ok(Action::Copy),
            "cue" | "iso" => Ok(Action::Convert {
                op: "chd.compress",
                ext: "chd".to_string(),
                format: None,
            }),
            _ => Err(UNRECOGNIZED),
        },
        // A generic cue keeps the CHD route it had as a PlayStation
        // fallback; a generic iso stays unrecognized.
        DetectedConsole::Disc => match ext.as_str() {
            "cue" if no_compress => Ok(Action::Copy),
            "cue" => Ok(Action::Convert {
                op: "chd.compress",
                ext: "chd".to_string(),
                format: None,
            }),
            _ => Err(UNRECOGNIZED),
        },
        DetectedConsole::Psp => match ext.as_str() {
            "iso" if no_compress => Ok(Action::Copy),
            "iso" => Ok(Action::Convert {
                op: "cso.compress",
                ext: "cso".to_string(),
                format: Some("cso"),
            }),
            _ => Err(UNRECOGNIZED),
        },
        DetectedConsole::Xbox => match ext.as_str() {
            "xiso" => Ok(Action::Copy),
            _ => match info {
                Some(InfoResult::Xbox(xiso)) if matches!(xiso.kind, PartitionKind::Trimmed) => {
                    Ok(Action::Copy)
                }
                _ if no_trim => Ok(Action::Copy),
                _ => Ok(Action::Convert {
                    op: "xbox.convert",
                    ext: "xiso".to_string(),
                    format: None,
                }),
            },
        },
        DetectedConsole::Xenon => match ext.as_str() {
            "zar" => Ok(Action::Copy),
            _ if no_compress => Ok(Action::Copy),
            _ => Ok(Action::Convert {
                op: "xenon.compress",
                ext: "zar".to_string(),
                format: None,
            }),
        },
        // An `.iso` goes through `classify_ps3_iso`; a `.zar` stays as it is.
        DetectedConsole::Ps3 => Ok(Action::Copy),
        DetectedConsole::LaserDisc => match ext.as_str() {
            "avi" if no_compress => Ok(Action::Copy),
            "avi" => Ok(Action::Convert {
                op: "chd.compress",
                ext: "chd".to_string(),
                format: None,
            }),
            _ => Err(UNRECOGNIZED),
        },
        DetectedConsole::Ntr => match ext.as_str() {
            "nds" | "dsi" if no_compress => Ok(Action::Copy),
            "nds" | "dsi" => Ok(Action::Zip),
            _ => Err(UNRECOGNIZED),
        },
        DetectedConsole::Retro => match ext.as_str() {
            // A .gdi sheet converts (or copies) together with its track
            // files, so it must stay ahead of the generic extension guard
            // below.
            "gdi" if no_compress => Ok(Action::Copy),
            "gdi" => Ok(Action::Convert {
                op: "chd.compress",
                ext: "chd".to_string(),
                format: None,
            }),
            // A headerless Lynx dump is only ever organize's own output.
            "lyx" => Err(UNRECOGNIZED),
            ext if crate::info::retro::RETRO_EXTENSIONS.contains(&ext) => Ok(if no_compress {
                Action::Copy
            } else {
                Action::Zip
            }),
            _ if no_compress => Ok(Action::Copy),
            // Sega disc images (Saturn, Sega CD, Dreamcast) compress to CHD.
            _ => Ok(Action::Convert {
                op: "chd.compress",
                ext: "chd".to_string(),
                format: None,
            }),
        },
        DetectedConsole::Pbp
        | DetectedConsole::Vpk
        | DetectedConsole::Pkg
        | DetectedConsole::Ps4Pkg
        | DetectedConsole::Ps5Pkg => Ok(Action::Copy),
        DetectedConsole::Playlist => Err(UNRECOGNIZED),
        DetectedConsole::XboxFolder | DetectedConsole::God | DetectedConsole::X1z => {
            Err(UNRECOGNIZED)
        }
    }
}

/// The action for a PS3 `.iso`, from whether it is `decrypted`. An encrypted
/// one goes to a compress child with decrypt on (`run_conversion`); under
/// `no_compress` it is only decrypted, and under `no_decrypt` it is copied,
/// since `chd.compress` refuses to keep it encrypted. A partly decrypted one
/// is left to the compress child, whose error says what is wrong with it.
fn classify_ps3_iso(decrypted: &Ps3Result<()>, options: &RunOptions) -> Action {
    let no_decrypt = options.no_decrypt == Some(true);
    let no_compress = options.no_compress == Some(true);
    let encrypted = matches!(decrypted, Err(Ps3Error::StillEncrypted));
    let (op, ext) = match (no_decrypt, no_compress) {
        (false, false) if encrypted => ("ps3.decrypt", "chd"),
        (false, false) => ("chd.compress", "chd"),
        (false, true) if encrypted => ("ps3.decrypt", "iso"),
        (true, false) if decrypted.is_ok() => ("chd.compress", "chd"),
        _ => return Action::Copy,
    };
    Action::Convert {
        op,
        ext: ext.to_string(),
        format: None,
    }
}

/// A dol/rvl RVZ compression target.
fn dol_rvl_convert(op: &'static str) -> Action {
    Action::Convert {
        op,
        ext: "rvz".to_string(),
        format: None,
    }
}

/// Resolves every Keep plan's desired output path from its tokens; Skip
/// plans keep `desired: None`. A Zip plan is named with `archive_ext`, the
/// chosen archive format's extension, and a copy or link that strips a
/// console header with the headerless extension; a Zip plan whose output matches
/// `zip_exclude` demotes to a link (when `link_mode` is
/// configured) or copy of the raw payload under the source's extension. A
/// plan whose template resolves to an invalid path (for example a hostile
/// DAT token containing `..`) records the failure in `output_error` and
/// keeps no desired path: the execute loop turns it into a Failed row.
pub(super) fn resolve_paths(
    plans: &mut [UnitPlan],
    output_dir: &Path,
    template: &str,
    archive_ext: &str,
    zip_exclude: Option<&GlobSet>,
    link_mode: Option<LinkMode>,
) {
    for plan in plans.iter_mut() {
        if plan.decision != Decision::Keep {
            continue;
        }
        match plan.action {
            Action::Zip => plan.tokens.ext = archive_ext.to_string(),
            // DAT matching settles the strip, so the copy's name follows it
            // here, like a zip member's.
            Action::Copy | Action::Link if plan.strip > 0 => {
                plan.tokens.ext = plan.payload_ext().to_string();
            }
            _ => {}
        }
        plan.tokens.input_dir = (!plan.input_subdir.as_os_str().is_empty())
            .then(|| plan.input_subdir.display().to_string());
        // A template naming {dat} without a DAT match would silently drop
        // the segment and place the unit under a path the user did not
        // ask for: that is an unresolved output, recorded as a failure.
        let names_dat = template.contains("{dat}") || template.contains("{dat:lower}");
        if names_dat && plan.tokens.dat.is_none() {
            plan.output_error =
                Some("output template uses {dat} but the unit has no DAT match".to_string());
            continue;
        }
        let mut desired = match apply_template(template, &plan.tokens) {
            Ok(desired) => output_dir.join(desired),
            Err(err) => {
                plan.output_error = Some(err.to_string());
                continue;
            }
        };
        if let Some(globs) = zip_exclude
            && matches!(plan.action, Action::Zip)
            && super::clean::glob_matches(globs, output_dir, &desired)
        {
            // The raw payload is copied instead of re-zipped; a configured
            // link mode still applies, so the demotion lands as a link
            // there. A stripped source keeps the headerless extension: the
            // placement still strips the header on the way out.
            plan.action = if link_mode.is_some() {
                Action::Link
            } else {
                Action::Copy
            };
            plan.tokens.ext = plan.payload_ext().to_string();
            match apply_template(template, &plan.tokens) {
                Ok(redirected) => desired = output_dir.join(redirected),
                Err(err) => {
                    plan.output_error = Some(err.to_string());
                    continue;
                }
            }
        }
        plan.desired = Some(desired);
    }
}

/// Gives a Switch, 3DS or Wii U plan without a title of its own (an update
/// or DLC carries no NACP or SMDH) the title of a game or update of its
/// console that this run organizes and whose title id or base title id is
/// its base title id: the base game first, else the first such plan in
/// input order. Runs on the base plans, one per unit in order, so the
/// result holds, by unit index, the unit each borrowed title came from.
pub(super) fn borrow_base_titles(plans: &mut [UnitPlan]) -> Vec<Option<usize>> {
    let consoles = [
        DetectedConsole::Nx,
        DetectedConsole::Ctr,
        DetectedConsole::Wup,
    ]
    .map(crate::info::console_label);
    let dlc = Some(crate::info::ContentKind::Dlc.display_name());
    // Keyed by console and base title id: whether the donor is the game
    // itself, its title, and its unit.
    let mut donors: HashMap<(&str, &str), (bool, &str, usize)> = HashMap::new();
    for plan in plans.iter() {
        let tokens = &plan.tokens;
        let (Some(console), Some(title)) = (tokens.console.as_deref(), tokens.title.as_deref())
        else {
            continue;
        };
        if plan.decision != Decision::Keep
            || !consoles.contains(&Some(console))
            || tokens.content_type.as_deref() == dlc
        {
            continue;
        }
        for (id, is_game) in [(&tokens.title_id, true), (&tokens.base_title_id, false)] {
            let Some(id) = id.as_deref() else {
                continue;
            };
            let donor = donors
                .entry((console, id))
                .or_insert((is_game, title, plan.index));
            if is_game && !donor.0 {
                *donor = (true, title, plan.index);
            }
        }
    }
    let titles: Vec<Option<(String, usize)>> = plans
        .iter()
        .map(|plan| {
            let tokens = &plan.tokens;
            if tokens.title.is_some() {
                return None;
            }
            let key = (tokens.console.as_deref()?, tokens.base_title_id.as_deref()?);
            donors
                .get(&key)
                .map(|&(_, title, donor)| (title.to_string(), donor))
        })
        .collect();
    plans
        .iter_mut()
        .zip(titles)
        .map(|(plan, borrowed)| {
            borrowed.map(|(title, donor)| {
                plan.tokens.title = Some(title);
                donor
            })
        })
        .collect()
}

/// Drops each borrowed title (`donors` from [`borrow_base_titles`]) whose
/// resolved output path equals another plan's, so an update or DLC keeps
/// its own name instead of losing the output to the game it is named after,
/// and resolves that plan again with `resolve`. A title borrowed from a unit
/// this run does not organize is dropped too: that game's output from an
/// earlier run can sit at the borrowed path with nothing in this run to
/// claim it. A re-resolved name can land on another borrowed path, so this
/// repeats until none collides. Paths compare like `dedupe_by_path` groups
/// them under `fold_case`.
pub(super) fn drop_colliding_titles(
    plans: &mut [UnitPlan],
    donors: &[Option<usize>],
    fold_case: bool,
    resolve: &dyn Fn(&mut [UnitPlan]),
) {
    let organized: HashSet<usize> = plans
        .iter()
        .filter(|plan| plan.decision == Decision::Keep)
        .map(|plan| plan.index)
        .collect();
    let mut borrowed: Vec<Option<usize>> = plans.iter().map(|plan| donors[plan.index]).collect();
    // Two dumps of one title and version share a path on purpose and
    // `dedupe_by_path` picks between them, so only another title or version
    // at the path collides. A plan without a title id is a title of its own.
    let title = |at: usize, plan: &UnitPlan| {
        let tokens = &plan.tokens;
        match &tokens.title_id {
            Some(id) => (
                tokens.console.clone(),
                Some(id.clone()),
                tokens.version.clone(),
                0,
            ),
            None => (None, None, None, at),
        }
    };
    loop {
        let mut outputs: HashMap<String, HashSet<_>> = HashMap::new();
        for (at, plan) in plans.iter().enumerate() {
            if let Some(desired) = plan.desired.as_deref() {
                outputs
                    .entry(path_key(desired, fold_case))
                    .or_default()
                    .insert(title(at, plan));
            }
        }
        let mut dropped = false;
        for (plan, donor) in plans.iter_mut().zip(borrowed.iter_mut()) {
            let Some(from) = *donor else {
                continue;
            };
            let collides = plan
                .desired
                .as_deref()
                .is_some_and(|desired| outputs[&path_key(desired, fold_case)].len() > 1);
            // A title the template cannot place (`..` as a folder) fails the
            // borrower too, so it falls back to the file name as well.
            if collides || plan.output_error.is_some() || !organized.contains(&from) {
                *donor = None;
                plan.tokens.title = None;
                plan.desired = None;
                plan.output_error = None;
                resolve(std::slice::from_mut(plan));
                dropped = true;
            }
        }
        if !dropped {
            return;
        }
    }
}

/// Flattens an error's chain into one detail string.
pub(super) fn error_detail(err: &anyhow::Error) -> String {
    let mut detail = err.to_string();
    for cause in err.chain().skip(1) {
        detail.push_str(": ");
        detail.push_str(&cause.to_string());
    }
    detail
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cdn_plan_tokens_come_from_the_tmd() {
        let name = |platform, title_id, version| {
            let unit = DatUnit::CueSet {
                cue: PathBuf::from("lib/Title/tmd"),
                bins: Vec::new(),
            };
            let plan = cdn_plan(
                0,
                &unit,
                "Title".to_string(),
                PathBuf::new(),
                platform,
                title_id,
                version,
                &RunOptions::default(),
            );
            apply_template(
                "{titleId} {baseTitleId} {contentType} v{version} {displayVersion}.{ext}",
                &plan.tokens,
            )
            .unwrap()
        };
        assert_eq!(
            name(Platform::Ctr, 0x0004_000E_0003_0600, 0x0412),
            PathBuf::from("0004000E00030600 0004000000030600 Update v1042 1.1.2.zcia")
        );
        assert_eq!(
            name(Platform::Wup, 0x0005_000C_1010_1000, 32),
            PathBuf::from("0005000C10101000 0005000010101000 DLC v32 32.wua")
        );
        // A Wii title fills only its version; the ids fall back to the name.
        assert_eq!(
            name(Platform::Rvl, 0x0001_0001_5241_4241, 513),
            PathBuf::from("Title Title  v513 513.wad")
        );
    }

    /// Under `no_decrypt` a 3DS CDN title is written as a `.cia` and a Wii U
    /// one is skipped; a Wii title still becomes a `.wad`.
    #[test]
    fn cdn_plan_keeps_titles_encrypted_with_no_decrypt() {
        let unit = DatUnit::CueSet {
            cue: PathBuf::from("lib/Title/tmd"),
            bins: Vec::new(),
        };
        let options = RunOptions {
            no_decrypt: Some(true),
            ..Default::default()
        };
        let plan = |platform, title_id| {
            cdn_plan(
                0,
                &unit,
                "Title".to_string(),
                PathBuf::new(),
                platform,
                title_id,
                0,
                &options,
            )
        };
        let target = |plan: &UnitPlan| match &plan.action {
            Action::Convert { op, ext, .. } => (*op, ext.clone(), plan.tokens.ext.clone()),
            other => panic!("expected convert, got {other:?}"),
        };

        let ctr = plan(Platform::Ctr, 0x0004_0000_0003_0000);
        assert_eq!(ctr.decision, Decision::Keep);
        assert_eq!(
            target(&ctr),
            ("ctr.cdn_to_cia", "cia".to_string(), "cia".to_string())
        );
        let rvl = plan(Platform::Rvl, 0x0001_0001_5241_4241);
        assert_eq!(rvl.decision, Decision::Keep);
        assert_eq!(
            target(&rvl),
            ("rvl.cdn_to_wad", "wad".to_string(), "wad".to_string())
        );
        let wup = plan(Platform::Wup, 0x0005_0000_1010_1000);
        assert!(
            matches!(&wup.decision, Decision::Skip(reason) if reason.contains("--no-decrypt")),
            "{:?}",
            wup.decision
        );
    }

    /// Under `no_compress` a 3DS CDN title becomes a decrypted `.cia` (an
    /// encrypted one with `no_decrypt` too) and a Wii U one is skipped,
    /// naming the flag that skips it; a Wii title still becomes a `.wad`.
    #[test]
    fn cdn_plan_keeps_titles_uncompressed_with_no_compress() {
        let unit = DatUnit::CueSet {
            cue: PathBuf::from("lib/Title/tmd"),
            bins: Vec::new(),
        };
        for (no_decrypt, skip_flag) in [(None, "--no-compress"), (Some(true), "--no-decrypt")] {
            let options = RunOptions {
                no_compress: Some(true),
                no_decrypt,
                ..Default::default()
            };
            let plan = |platform, title_id| {
                cdn_plan(
                    0,
                    &unit,
                    "Title".to_string(),
                    PathBuf::new(),
                    platform,
                    title_id,
                    0,
                    &options,
                )
            };
            let target = |plan: &UnitPlan| match &plan.action {
                Action::Convert { op, ext, .. } => (*op, ext.clone(), plan.tokens.ext.clone()),
                other => panic!("expected convert, got {other:?}"),
            };

            let ctr = plan(Platform::Ctr, 0x0004_0000_0003_0000);
            assert_eq!(ctr.decision, Decision::Keep);
            assert_eq!(
                target(&ctr),
                ("ctr.cdn_to_cia", "cia".to_string(), "cia".to_string())
            );
            let rvl = plan(Platform::Rvl, 0x0001_0001_5241_4241);
            assert_eq!(rvl.decision, Decision::Keep);
            assert_eq!(
                target(&rvl),
                ("rvl.cdn_to_wad", "wad".to_string(), "wad".to_string())
            );
            let wup = plan(Platform::Wup, 0x0005_0000_1010_1000);
            assert!(
                matches!(&wup.decision, Decision::Skip(reason) if reason.contains(skip_flag)),
                "{:?}",
                wup.decision
            );
        }
    }

    #[test]
    fn classify_leaves_extracted_xbox_folders_unrecognized() {
        let folder = Path::new("/roms/game_files");
        assert_eq!(
            classify(
                DetectedConsole::XboxFolder,
                None,
                folder,
                &RunOptions::default()
            ),
            Err("unrecognized")
        );
    }

    #[test]
    fn classify_leaves_god_trees_and_headers_unrecognized() {
        for source in ["/roms/4D5307E6", "/roms/4D5307E6/00007000/11223344"] {
            assert_eq!(
                classify(
                    DetectedConsole::God,
                    None,
                    Path::new(source),
                    &RunOptions::default()
                ),
                Err("unrecognized"),
                "{source}"
            );
        }
    }

    #[test]
    fn classify_leaves_x1z_files_and_dump_folders_unrecognized() {
        for source in ["/roms/game.x1z", "/roms/Contoso.Racer_1.0.0.20_x64__abc"] {
            assert_eq!(
                classify(
                    DetectedConsole::X1z,
                    None,
                    Path::new(source),
                    &RunOptions::default()
                ),
                Err("unrecognized"),
                "{source}"
            );
        }
    }

    #[test]
    fn classify_leaves_headerless_lynx_dumps_unrecognized() {
        let opts = RunOptions::default();
        assert_eq!(
            classify(DetectedConsole::Retro, None, Path::new("game.lyx"), &opts),
            Err("unrecognized")
        );
        for ext in ["nes", "a78", "lnx"] {
            assert_eq!(
                classify(
                    DetectedConsole::Retro,
                    None,
                    Path::new(&format!("game.{ext}")),
                    &opts
                ),
                Ok(Action::Zip),
                "{ext}"
            );
        }
    }

    #[test]
    fn classify_maps_every_console_to_its_best_format() {
        let convert =
            |action: Result<Action, &'static str>| -> (&'static str, String, Option<&'static str>) {
                match action.expect("expected convert") {
                    Action::Convert { op, ext, format } => (op, ext.clone(), format),
                    other => panic!("expected convert, got {other:?}"),
                }
            };
        let copy = |action: Result<Action, &'static str>| matches!(action, Ok(Action::Copy));
        let path = |ext: &str| PathBuf::from(format!("game.{ext}"));
        let opts = RunOptions::default();
        assert_eq!(
            convert(classify(DetectedConsole::Dol, None, &path("iso"), &opts)),
            ("dol.compress", "rvz".to_string(), None)
        );
        assert_eq!(
            convert(classify(DetectedConsole::Dol, None, &path("gcm"), &opts)),
            ("dol.compress", "rvz".to_string(), None)
        );
        assert_eq!(
            convert(classify(DetectedConsole::Dol, None, &path("gcz"), &opts)),
            ("dol.migrate", "rvz".to_string(), None)
        );
        assert!(copy(classify(
            DetectedConsole::Dol,
            None,
            &path("rvz"),
            &opts
        )));
        assert_eq!(
            convert(classify(DetectedConsole::Rvl, None, &path("wia"), &opts)),
            ("rvl.migrate", "rvz".to_string(), None)
        );
        assert_eq!(
            convert(classify(DetectedConsole::Ctr, None, &path("3ds"), &opts)),
            ("ctr.compress", "zcci".to_string(), None)
        );
        assert_eq!(
            convert(classify(DetectedConsole::Ctr, None, &path("cia"), &opts)),
            ("ctr.compress", "zcia".to_string(), None)
        );
        assert!(copy(classify(
            DetectedConsole::Ctr,
            None,
            &path("zcci"),
            &opts
        )));
        assert!(copy(classify(
            DetectedConsole::Ctr,
            None,
            &path("bcci"),
            &opts
        )));
        assert!(copy(classify(
            DetectedConsole::Ctr,
            None,
            &path("bcia"),
            &opts
        )));
        assert_eq!(
            convert(classify(DetectedConsole::Nx, None, &path("xci"), &opts)),
            ("nx.compress", "xcz".to_string(), None)
        );
        assert_eq!(
            convert(classify(DetectedConsole::Nx, None, &path("nsp"), &opts)),
            ("nx.compress", "nsz".to_string(), None)
        );
        assert!(copy(classify(
            DetectedConsole::Nx,
            None,
            &path("nsz"),
            &opts
        )));
        assert_eq!(
            classify(DetectedConsole::Nup, None, &path("nup"), &opts),
            Err("unsupported")
        );
        assert_eq!(
            classify(DetectedConsole::Nxar, None, &path("nx"), &opts),
            Err("unsupported")
        );
        assert_eq!(
            classify(DetectedConsole::Playlist, None, &path("m3u"), &opts),
            Err("unrecognized")
        );
        assert_eq!(
            classify(DetectedConsole::NxRaw, None, Path::new("dump"), &opts),
            Err("unrecognized")
        );
        assert_eq!(
            classify(DetectedConsole::Ntr, None, &path("nds"), &opts),
            Ok(Action::Zip)
        );
        assert_eq!(
            classify(DetectedConsole::Retro, None, &path("gba"), &opts),
            Ok(Action::Zip)
        );
        assert_eq!(
            convert(classify(DetectedConsole::Retro, None, &path("gdi"), &opts)),
            ("chd.compress", "chd".to_string(), None)
        );
        assert!(copy(classify(
            DetectedConsole::Chd,
            Some(&InfoResult::Chd(crate::disc::chd::info::ChdInfo {
                version: 5,
                ..Default::default()
            })),
            &path("chd"),
            &opts
        )));
        assert_eq!(
            convert(classify(
                DetectedConsole::Chd,
                Some(&InfoResult::Chd(crate::disc::chd::info::ChdInfo {
                    version: 4,
                    ..Default::default()
                })),
                &path("chd"),
                &opts
            )),
            ("chd.migrate", "chd".to_string(), None)
        );
        assert_eq!(
            convert(classify(DetectedConsole::Psx, None, &path("cue"), &opts)),
            ("chd.compress", "chd".to_string(), None)
        );
        assert_eq!(
            convert(classify(DetectedConsole::Psp, None, &path("iso"), &opts)),
            ("cso.compress", "cso".to_string(), Some("cso"))
        );
        assert!(copy(classify(
            DetectedConsole::Xbox,
            None,
            &path("xiso"),
            &opts
        )));
        assert_eq!(
            convert(classify(DetectedConsole::Xenon, None, &path("iso"), &opts)),
            ("xenon.compress", "zar".to_string(), None)
        );
        assert!(copy(classify(
            DetectedConsole::Ps3,
            None,
            &path("zar"),
            &opts
        )));
        assert_eq!(
            convert(classify(
                DetectedConsole::LaserDisc,
                None,
                &path("avi"),
                &opts
            )),
            ("chd.compress", "chd".to_string(), None)
        );
        assert!(copy(classify(
            DetectedConsole::Pbp,
            None,
            &path("pbp"),
            &opts
        )));
        // A standalone .bin never gets a console kind, so the detect-failure
        // path decides its skip before classify is reached.
        assert!(classify(DetectedConsole::Psx, None, &path("bin"), &opts).is_err());
    }

    /// Organize never read a `.wad`, so it stays unrecognized.
    #[test]
    fn classify_leaves_a_wad_unrecognized() {
        assert_eq!(
            classify(
                DetectedConsole::Wad,
                None,
                &PathBuf::from("channel.wad"),
                &RunOptions::default()
            ),
            Err("unrecognized")
        );
    }

    #[test]
    fn classify_leaves_a_split_wbfs_part_unrecognized() {
        assert_eq!(
            classify(
                DetectedConsole::Rvl,
                None,
                &PathBuf::from("game.wbf1"),
                &RunOptions::default()
            ),
            Err("unrecognized")
        );
    }

    /// `no_trim` copies an Xbox full disc image and `no_migrate` copies a
    /// CHD v1-4, GameCube GCZ, and Wii GCZ or WIA; each flag leaves the
    /// other's rows converting.
    #[test]
    fn classify_copies_with_no_trim_and_no_migrate() {
        let path = |ext: &str| PathBuf::from(format!("game.{ext}"));
        let chd_v4 = InfoResult::Chd(crate::disc::chd::info::ChdInfo {
            version: 4,
            ..Default::default()
        });
        let off = RunOptions {
            no_trim: Some(false),
            no_migrate: Some(false),
            ..Default::default()
        };
        let no_trim = RunOptions {
            no_trim: Some(true),
            ..Default::default()
        };
        let no_migrate = RunOptions {
            no_migrate: Some(true),
            ..Default::default()
        };
        let trim_rows = [(DetectedConsole::Xbox, None, "iso")];
        let migrate_rows = [
            (DetectedConsole::Chd, Some(&chd_v4), "chd"),
            (DetectedConsole::Dol, None, "gcz"),
            (DetectedConsole::Rvl, None, "gcz"),
            (DetectedConsole::Rvl, None, "wia"),
        ];
        for (rows, keeps, other) in [
            (&trim_rows[..], &no_trim, &no_migrate),
            (&migrate_rows[..], &no_migrate, &no_trim),
        ] {
            for &(kind, info, ext) in rows {
                let source = path(ext);
                let converts = |options| {
                    matches!(
                        classify(kind, info, &source, options),
                        Ok(Action::Convert { .. })
                    )
                };
                assert!(converts(&off) && converts(other), "{kind:?} {ext}");
                assert_eq!(
                    classify(kind, info, &source, keeps),
                    Ok(Action::Copy),
                    "{kind:?} {ext}"
                );
            }
        }
        assert_eq!(
            classify(DetectedConsole::Dol, None, &path("iso"), &no_migrate),
            Ok(dol_rvl_convert("dol.compress"))
        );
    }

    /// A PS3 `.iso` ends up as a decrypted CHD. `no_compress` only decrypts
    /// it, `no_decrypt` keeps an encrypted one, and a partly decrypted one is
    /// never decrypted.
    #[test]
    fn classify_ps3_iso_follows_no_decrypt_and_no_compress() {
        let images = [
            Ok(()),
            Err(Ps3Error::StillEncrypted),
            Err(Ps3Error::PartlyDecrypted),
        ];
        let rows = [
            (
                (false, false),
                ["chd.compress chd", "ps3.decrypt chd", "chd.compress chd"],
            ),
            ((true, false), ["chd.compress chd", "copy", "copy"]),
            ((false, true), ["copy", "ps3.decrypt iso", "copy"]),
            ((true, true), ["copy", "copy", "copy"]),
        ];
        for ((no_decrypt, no_compress), expected) in rows {
            let options = RunOptions {
                no_decrypt: Some(no_decrypt),
                no_compress: Some(no_compress),
                ..Default::default()
            };
            for (image, expected) in images.iter().zip(expected) {
                let action = match classify_ps3_iso(image, &options) {
                    Action::Convert { op, ext, .. } => format!("{op} {ext}"),
                    action => action_label(&action),
                };
                assert_eq!(action, expected, "{image:?} {no_decrypt} {no_compress}");
            }
        }
    }

    /// `no_decrypt` copies a Wii U disc image, and compresses an encrypted
    /// 3DS image as it is; off, they decrypt.
    #[test]
    fn classify_never_decrypts_with_no_decrypt() {
        let path = |ext: &str| PathBuf::from(format!("game.{ext}"));
        let ctr = InfoResult::Ctr(crate::nintendo::ctr::info::CtrInfo {
            ncch_encrypted: true,
            ..Default::default()
        });
        let off = RunOptions {
            no_decrypt: Some(false),
            ..Default::default()
        };
        let on = RunOptions {
            no_decrypt: Some(true),
            ..Default::default()
        };
        let op = |kind, info, ext, options| match classify(kind, info, &path(ext), options) {
            Ok(Action::Convert { op, .. }) => op,
            Ok(Action::Copy) => "copy",
            other => panic!("{kind:?} {ext}: {other:?}"),
        };
        use DetectedConsole::{Ctr, Rvl, Wup};
        let rows = [
            (Ctr, Some(&ctr), "cia", "ctr.decrypt", "ctr.compress"),
            (Ctr, Some(&ctr), "cci", "ctr.decrypt", "ctr.compress"),
            (Ctr, Some(&ctr), "3ds", "ctr.decrypt", "ctr.compress"),
            (Ctr, Some(&ctr), "cxi", "ctr.compress", "ctr.compress"),
            (Wup, None, "wud", "wup.compress", "copy"),
            (Wup, None, "wux", "wup.compress", "copy"),
            (Rvl, None, "wbfs", "rvl.compress", "rvl.compress"),
        ];
        for (kind, info, ext, decrypting, kept) in rows {
            assert_eq!(op(kind, info, ext, &off), decrypting, "{kind:?} {ext}");
            assert_eq!(op(kind, info, ext, &on), kept, "{kind:?} {ext}");
        }
    }

    /// An encrypted CIA whose common key is missing reads through info but
    /// cannot decrypt, so it keeps the action it had when its info read
    /// failed: compressed as it is, or copied under `no_compress`.
    #[test]
    fn classify_never_decrypts_a_cia_with_a_missing_key() {
        use crate::nintendo::ctr::info::{CtrContentEntry, CtrInfo};

        let path = PathBuf::from("game.cia");
        let keyless = InfoResult::Ctr(CtrInfo {
            missing_key: Some("common1".to_string()),
            content_unread: true,
            cia_contents: vec![CtrContentEntry {
                index: 0,
                content_id: "00000000".to_string(),
                size: 0x200,
                encrypted: true,
            }],
            ..Default::default()
        });
        let op = |info, no_compress| match classify(
            DetectedConsole::Ctr,
            info,
            &path,
            &RunOptions {
                no_compress: Some(no_compress),
                ..Default::default()
            },
        ) {
            Ok(Action::Convert { op, .. }) => op,
            Ok(Action::Copy) => "copy",
            other => panic!("{other:?}"),
        };
        for no_compress in [false, true] {
            assert_eq!(op(Some(&keyless), no_compress), op(None, no_compress));
        }
        assert_eq!(op(Some(&keyless), false), "ctr.compress");
        assert_eq!(op(Some(&keyless), true), "copy");
    }

    /// A missing NCCH key named from the ExeFS icon read leaves the decrypt
    /// a CIA without a meta block or a cartridge image always had.
    #[test]
    fn classify_decrypts_an_image_whose_ncch_key_is_missing() {
        use crate::nintendo::ctr::info::CtrInfo;

        for name in ["game.cia", "game.cci"] {
            let path = PathBuf::from(name);
            let info = |missing_key: Option<&str>| {
                InfoResult::Ctr(CtrInfo {
                    ncch_encrypted: true,
                    missing_key: missing_key.map(str::to_string),
                    ..Default::default()
                })
            };
            let op = |info, no_compress| match classify(
                DetectedConsole::Ctr,
                Some(&info),
                &path,
                &RunOptions {
                    no_compress: Some(no_compress),
                    ..Default::default()
                },
            ) {
                Ok(Action::Convert { op, .. }) => op,
                other => panic!("{other:?}"),
            };
            for no_compress in [false, true] {
                for key in ["slot0x2CKeyX", "3ds_fixed_system_key"] {
                    assert_eq!(
                        op(info(Some(key)), no_compress),
                        "ctr.decrypt",
                        "{name} {key}"
                    );
                }
                assert_eq!(op(info(None), no_compress), "ctr.decrypt", "{name}");
            }
        }
    }

    /// `no_compress` copies every file or cue or gdi set a row would
    /// compress or zip, and only decrypts an encrypted 3DS image, to its own
    /// extension. The migrate, trim, and decrypt rows still convert.
    /// A generic cue keeps the action it had as a PlayStation fallback,
    /// its read info included, and a generic iso stays unrecognized.
    #[test]
    fn classify_keeps_the_old_actions_for_generic_discs() {
        let path = |ext: &str| PathBuf::from(format!("game.{ext}"));
        let disc = InfoResult::Disc(crate::disc::info::DiscImageInfo::default());
        let no_compress = RunOptions {
            no_compress: Some(true),
            ..Default::default()
        };
        for (options, info) in [
            (RunOptions::default(), None),
            (RunOptions::default(), Some(&disc)),
            (no_compress.clone(), Some(&disc)),
        ] {
            assert_eq!(
                classify(DetectedConsole::Disc, info, &path("cue"), &options),
                classify(DetectedConsole::Psx, None, &path("cue"), &options)
            );
        }
        assert_eq!(
            classify(
                DetectedConsole::Disc,
                Some(&disc),
                &path("iso"),
                &RunOptions::default()
            ),
            Err("unrecognized")
        );
        assert_eq!(
            classify(DetectedConsole::Disc, None, &path("iso"), &no_compress),
            Err("unrecognized")
        );
    }

    #[test]
    fn classify_copies_with_no_compress() {
        let path = |ext: &str| PathBuf::from(format!("game.{ext}"));
        let ctr = InfoResult::Ctr(crate::nintendo::ctr::info::CtrInfo {
            ncch_encrypted: true,
            ..Default::default()
        });
        let chd_v4 = InfoResult::Chd(crate::disc::chd::info::ChdInfo {
            version: 4,
            ..Default::default()
        });
        let off = RunOptions {
            no_compress: Some(false),
            ..Default::default()
        };
        let on = RunOptions {
            no_compress: Some(true),
            ..Default::default()
        };
        let target = |kind, info, ext, options| match classify(kind, info, &path(ext), options) {
            Ok(Action::Convert { op, ext, .. }) => format!("{op} {ext}"),
            Ok(action) => action_label(&action),
            Err(reason) => panic!("{kind:?} {ext}: {reason}"),
        };
        use DetectedConsole::{
            Chd, Ctr, Dol, LaserDisc, Ntr, Nx, Psp, Psx, Retro, Rvl, Wup, Xbox, Xenon,
        };
        let rows = [
            (Dol, None, "iso", "dol.compress rvz", "copy"),
            (Dol, None, "gcm", "dol.compress rvz", "copy"),
            (Rvl, None, "iso", "rvl.compress rvz", "copy"),
            (Rvl, None, "wbfs", "rvl.compress rvz", "copy"),
            (Ctr, None, "cia", "ctr.compress zcia", "copy"),
            (Ctr, None, "cci", "ctr.compress zcci", "copy"),
            (Ctr, None, "3ds", "ctr.compress zcci", "copy"),
            (Ctr, None, "cxi", "ctr.compress zcxi", "copy"),
            (Ctr, None, "3dsx", "ctr.compress z3dsx", "copy"),
            (
                Ctr,
                Some(&ctr),
                "cia",
                "ctr.decrypt zcia",
                "ctr.decrypt cia",
            ),
            (
                Ctr,
                Some(&ctr),
                "cci",
                "ctr.decrypt zcci",
                "ctr.decrypt cci",
            ),
            (
                Ctr,
                Some(&ctr),
                "3ds",
                "ctr.decrypt zcci",
                "ctr.decrypt 3ds",
            ),
            (Ctr, Some(&ctr), "cxi", "ctr.compress zcxi", "copy"),
            (Ctr, Some(&ctr), "3dsx", "ctr.compress z3dsx", "copy"),
            (Nx, None, "nsp", "nx.compress nsz", "copy"),
            (Nx, None, "xci", "nx.compress xcz", "copy"),
            (Wup, None, "wud", "wup.compress wua", "copy"),
            (Wup, None, "wux", "wup.compress wua", "copy"),
            (Psx, None, "iso", "chd.compress chd", "copy"),
            (Psp, None, "iso", "cso.compress cso", "copy"),
            (Xenon, None, "iso", "xenon.compress zar", "copy"),
            (LaserDisc, None, "avi", "chd.compress chd", "copy"),
            (Retro, None, "iso", "chd.compress chd", "copy"),
            (Ntr, None, "nds", "zip", "copy"),
            (Ntr, None, "dsi", "zip", "copy"),
            (Retro, None, "gba", "zip", "copy"),
            (Retro, None, "smc", "zip", "copy"),
            (Psx, None, "cue", "chd.compress chd", "copy"),
            (Retro, None, "cue", "chd.compress chd", "copy"),
            (Retro, None, "gdi", "chd.compress chd", "copy"),
            (Dol, None, "gcz", "dol.migrate rvz", "dol.migrate rvz"),
            (Rvl, None, "wia", "rvl.migrate rvz", "rvl.migrate rvz"),
            (
                Chd,
                Some(&chd_v4),
                "chd",
                "chd.migrate chd",
                "chd.migrate chd",
            ),
            (Xbox, None, "iso", "xbox.convert xiso", "xbox.convert xiso"),
        ];
        for (kind, info, ext, converts, kept) in rows {
            assert_eq!(target(kind, info, ext, &off), converts, "{kind:?} {ext}");
            assert_eq!(target(kind, info, ext, &on), kept, "{kind:?} {ext}");
        }

        // With `no_decrypt` too, nothing is decrypted or compressed.
        let both = RunOptions {
            no_compress: Some(true),
            no_decrypt: Some(true),
            ..Default::default()
        };
        for (kind, info, ext) in [
            (Ctr, Some(&ctr), "cia"),
            (Ctr, Some(&ctr), "cci"),
            (Ctr, Some(&ctr), "3ds"),
            (Wup, None, "wud"),
        ] {
            assert_eq!(target(kind, info, ext, &both), "copy", "{kind:?} {ext}");
        }
    }

    /// A copy or link that strips a console header is named with the
    /// headerless extension, like the zip member it would otherwise be; one
    /// that strips nothing keeps the source's.
    #[test]
    fn a_stripped_copy_takes_the_headerless_extension() {
        let out = tempfile::tempdir().unwrap();
        for action in [Action::Copy, Action::Link] {
            for (strip, name) in [(512, "Game.sfc"), (0, "Game.smc")] {
                let mut tokens = TemplateTokens::new(None, Path::new("Game.smc"), "smc");
                tokens.console = Some("Super Nintendo".to_string());
                let mut plan = UnitPlan {
                    source: PathBuf::from("Game.smc"),
                    source_ext: "smc".to_string(),
                    action: action.clone(),
                    tokens,
                    header: Some(headers::RomHeader {
                        kind: "SMC",
                        len: 512,
                        headerless_ext: Some("sfc"),
                    }),
                    strip,
                    ..plan_with_stem(0)
                };
                resolve_paths(
                    std::slice::from_mut(&mut plan),
                    out.path(),
                    "{console}/{basename}.{ext}",
                    "zip",
                    None,
                    None,
                );
                assert_eq!(
                    plan.desired.unwrap().file_name().and_then(|n| n.to_str()),
                    Some(name),
                    "{action:?} strip {strip}"
                );
            }
        }
    }

    /// `zip_exclude` demotes a stripped zip to a copy under the headerless
    /// extension: the copy still strips the header, so naming the output
    /// `.smc` would keep the header in the name.
    #[test]
    fn zip_exclude_demotion_keeps_the_headerless_extension() {
        let mut tokens = TemplateTokens::new(None, Path::new("Game.smc"), "zip");
        tokens.console = Some("Super Nintendo".to_string());
        let mut plan = UnitPlan {
            index: 0,
            source: PathBuf::from("Game.smc"),
            source_ext: "smc".to_string(),
            action: Action::Zip,
            tokens,
            input_subdir: PathBuf::new(),
            game: None,
            header: Some(headers::RomHeader {
                kind: "SMC",
                len: 512,
                headerless_ext: Some("sfc"),
            }),
            strip: 512,
            trim: None,
            drop_tail: 0,
            pad: 0,
            pad_fill: 0x00,
            patch: None,
            staging_error: None,
            output_error: None,
            match_error: None,
            member: None,
            desired: None,
            decision: Decision::Keep,
        };
        let out = tempfile::tempdir().unwrap();
        let globs =
            super::super::clean::compile_globs(&["**/*.zip".to_string()], "zip_exclude").unwrap();

        resolve_paths(
            std::slice::from_mut(&mut plan),
            out.path(),
            "{console}/{basename}.{ext}",
            "zip",
            Some(&globs),
            None,
        );

        let desired = plan.desired.as_ref().unwrap();
        assert_eq!(
            desired.file_name().and_then(|name| name.to_str()),
            Some("Game.sfc")
        );
        assert_eq!(plan.tokens.ext, "sfc");
        assert_eq!(plan.action, Action::Copy);

        // A configured link mode survives the demotion: the raw payload is
        // placed as a link instead of a copy, still under the headerless
        // extension.
        plan.action = Action::Zip;
        plan.tokens.ext = "zip".to_string();
        resolve_paths(
            std::slice::from_mut(&mut plan),
            out.path(),
            "{console}/{basename}.{ext}",
            "zip",
            Some(&globs),
            Some(LinkMode::Hard),
        );
        assert_eq!(plan.action, Action::Link);
        assert_eq!(
            plan.desired
                .unwrap()
                .file_name()
                .and_then(|name| name.to_str()),
            Some("Game.sfc")
        );
    }

    /// A plan whose template resolves to an invalid path (a token value
    /// containing `..`) records the failure in `output_error` (the execute
    /// loop turns it into a Failed row) and resolves no output path; its
    /// neighbours resolve normally.
    #[test]
    fn invalid_template_output_fails_only_its_plan() {
        let mut good = plan_with_stem(0);
        good.tokens.dat = Some("No-Intro Gameboy".to_string());
        let mut hostile = plan_with_stem(1);
        hostile.tokens.dat = Some("..".to_string());
        let mut plans = vec![good, hostile];
        let out = tempfile::tempdir().unwrap();

        resolve_paths(
            &mut plans,
            out.path(),
            "{dat}/{basename}.{ext}",
            "zip",
            None,
            None,
        );

        assert_eq!(
            plans[0].decision,
            Decision::Keep,
            "the healthy plan keeps its resolved path"
        );
        assert!(plans[0].desired.is_some());
        assert_eq!(plans[1].decision, Decision::Keep);
        assert!(plans[1].desired.is_none());
        let error = plans[1].output_error.as_deref().expect("recorded error");
        assert!(error.contains("output template"), "{error}");
    }

    /// A lowercased `{dat}` names the match's folder in lowercase, and fails
    /// a plan without a match like the plain token does.
    #[test]
    fn a_lowercased_dat_token_still_needs_a_match() {
        let mut matched = plan_with_stem(0);
        matched.tokens.dat = Some("No-Intro Gameboy".to_string());
        let mut plans = vec![matched, plan_with_stem(1)];
        let out = tempfile::tempdir().unwrap();

        resolve_paths(
            &mut plans,
            out.path(),
            "{dat:lower}/{basename}.{ext}",
            "zip",
            None,
            None,
        );

        let desired = plans[0].desired.as_deref().expect("resolved path");
        assert!(desired.starts_with(out.path().join("no-intro gameboy")));
        assert!(plans[1].desired.is_none());
        let error = plans[1].output_error.as_deref().expect("recorded error");
        assert!(error.contains("no DAT match"), "{error}");
    }

    /// The written payload's extension: the headerless extension under a
    /// strip, else the source's own.
    #[test]
    fn payload_ext_follows_the_header() {
        let mut plan = plan_with_stem(0);
        assert_eq!(plan.payload_ext(), "gb");

        plan.strip = 512;
        assert_eq!(plan.payload_ext(), "gb", "no header: the source ext");
        plan.header = Some(headers::RomHeader {
            kind: "SMC",
            len: 512,
            headerless_ext: Some("sfc"),
        });
        assert_eq!(plan.payload_ext(), "sfc");
    }

    /// An unparseable cartridge still names its console and frontend
    /// folder from the extension fallback, so frontend tokens resolve
    /// instead of coming out empty.
    #[tokio::test]
    async fn unparseable_cartridge_still_resolves_the_frontend_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Game.3ds"), b"garbage").unwrap();
        std::fs::write(dir.path().join("Past Game.gbc"), b"garbage").unwrap();
        let req = crate::runner::models::RunRequest {
            schema: None,
            operation: "organize".to_string(),
            input: Some(dir.path().to_path_buf()),
            output: None,
            config: None,
            preset: None,
            options: crate::runner::models::RunOptions::default(),
            dry_run: false,
            ctx: Default::default(),
        };

        let ctr = DatUnit::File(dir.path().join("Game.3ds"));
        let (plan, _) = plan_unit(
            &req,
            0,
            &ctr,
            dir.path(),
            None,
            &HashSet::new(),
            Ok(None),
            None,
            &super::super::patch::PatchIndex::default(),
            &crate::util::NoProgress,
            &crate::util::NoProgress,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(plan.tokens.console.as_deref(), Some("3DS"));
        assert_eq!(plan.tokens.frontend_console.as_deref(), Some("3DS"));

        let gbc = DatUnit::File(dir.path().join("Past Game.gbc"));
        let (plan, _) = plan_unit(
            &req,
            1,
            &gbc,
            dir.path(),
            None,
            &HashSet::new(),
            Ok(None),
            None,
            &super::super::patch::PatchIndex::default(),
            &crate::util::NoProgress,
            &crate::util::NoProgress,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(plan.tokens.console.as_deref(), Some("Game Boy"));
        assert_eq!(
            plan.tokens.frontend_console.as_deref(),
            Some("Game Boy Color")
        );
    }

    /// A split WUD set plans as one unit: a `game_part2.wud` next to its
    /// `game_part1.wud` is a Skip ("converted together with
    /// game_part1.wud") and never dispatches, while part1 lists the
    /// discovered continuation parts among its sources.
    #[tokio::test]
    async fn split_wud_continuations_fold_into_part1() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["game_part1.wud", "game_part2.wud", "game_part3.wud"] {
            std::fs::write(dir.path().join(name), vec![0u8; 64]).unwrap();
        }
        let req = crate::runner::models::RunRequest {
            schema: None,
            operation: "organize".to_string(),
            input: Some(dir.path().to_path_buf()),
            output: None,
            config: None,
            preset: None,
            options: crate::runner::models::RunOptions::default(),
            dry_run: false,
            ctx: Default::default(),
        };

        let part1 = DatUnit::File(dir.path().join("game_part1.wud"));
        let part2 = DatUnit::File(dir.path().join("game_part2.wud"));
        let continuations = super::super::split_continuations(&[part1.clone(), part2.clone()]);
        let (plan, _) = plan_unit(
            &req,
            1,
            &part2,
            dir.path(),
            None,
            &continuations,
            Ok(None),
            None,
            &super::super::patch::PatchIndex::default(),
            &crate::util::NoProgress,
            &crate::util::NoProgress,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(
            plan.decision,
            Decision::Skip("converted together with game_part1.wud".to_string())
        );

        let (plan, _) = plan_unit(
            &req,
            0,
            &part1,
            dir.path(),
            None,
            &continuations,
            Ok(None),
            None,
            &super::super::patch::PatchIndex::default(),
            &crate::util::NoProgress,
            &crate::util::NoProgress,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(plan.decision, Decision::Keep, "{:?}", plan.decision);
        // The fixed game_part1 stem would collide across dumps: the unit
        // names itself after its folder instead.
        assert_eq!(
            plan.tokens.basename,
            dir.path().file_name().unwrap().to_string_lossy()
        );
    }

    /// `remove_headers` entries are validated up front: known extensions
    /// plus `all` and `none`; a typo is an invalid argument instead of a
    /// silent no-op.
    #[test]
    fn remove_headers_entries_are_validated() {
        assert!(
            validate_remove_headers(&[
                "all".to_string(),
                "none".to_string(),
                "NES".to_string(),
                "sfc".to_string()
            ])
            .is_ok()
        );
        let err = validate_remove_headers(&["nse".to_string()]).unwrap_err();
        assert!(err.to_string().contains("remove_headers"), "{err}");
    }

    /// `all` strips a detected header like the bare flag does; `none`
    /// strips nothing.
    #[tokio::test]
    async fn remove_headers_all_strips_and_none_keeps() {
        let dir = tempfile::tempdir().unwrap();
        let mut rom = vec![0u8; 16];
        rom[..4].copy_from_slice(b"NES\x1a");
        rom.extend_from_slice(b"nes-body");
        std::fs::write(dir.path().join("Game.nes"), &rom).unwrap();
        let unit = DatUnit::File(dir.path().join("Game.nes"));

        for (entries, expected_strip) in
            [(vec!["all".to_string()], 16), (vec!["none".to_string()], 0)]
        {
            let req = crate::runner::models::RunRequest {
                schema: None,
                operation: "organize".to_string(),
                input: Some(dir.path().to_path_buf()),
                output: None,
                config: None,
                preset: None,
                options: crate::runner::models::RunOptions {
                    remove_headers: Some(entries),
                    ..crate::runner::models::RunOptions::default()
                },
                dry_run: false,
                ctx: Default::default(),
            };
            let (plan, _) = plan_unit(
                &req,
                0,
                &unit,
                dir.path(),
                None,
                &HashSet::new(),
                Ok(None),
                None,
                &super::super::patch::PatchIndex::default(),
                &crate::util::NoProgress,
                &crate::util::NoProgress,
                &CancelToken::new(),
            )
            .await
            .unwrap();
            assert_eq!(plan.strip, expected_strip);
        }
    }

    /// A Keep copy plan of `console` read from `name`, with the given title
    /// and raw title and base title ids.
    fn titled_plan(
        index: usize,
        console: DetectedConsole,
        name: &str,
        title: Option<&str>,
        title_id: &str,
        base_title_id: &str,
    ) -> UnitPlan {
        let mut plan = plan_with_stem(index);
        plan.source = PathBuf::from(name);
        plan.action = Action::Copy;
        plan.tokens = TemplateTokens::new(None, Path::new(name), "nsz");
        set_console(&mut plan.tokens, crate::info::console_label(console), "");
        plan.tokens.title = title.map(str::to_string);
        plan.tokens.title_id = Some(title_id.to_string());
        plan.tokens.base_title_id = Some(base_title_id.to_string());
        plan
    }

    const GAME: &str = "0100000000010000";

    /// Borrows the base titles, resolves `template` and drops the borrowed
    /// titles that collide, the way `organize` runs these passes.
    fn borrow_and_resolve(plans: &mut [UnitPlan], template: &str) -> Vec<Option<usize>> {
        let resolve = |plans: &mut [UnitPlan]| {
            resolve_paths(plans, Path::new("out"), template, "zip", None, None)
        };
        let borrowed = borrow_base_titles(plans);
        resolve(plans);
        drop_colliding_titles(plans, &borrowed, false, &resolve);
        borrowed
    }

    fn desired(plan: &UnitPlan) -> &Path {
        plan.desired.as_deref().expect("resolved output path")
    }

    #[test]
    fn dlc_borrows_the_base_game_title() {
        let mut plans = vec![
            titled_plan(0, DetectedConsole::Nx, "game.nsp", Some("Game"), GAME, GAME),
            titled_plan(
                1,
                DetectedConsole::Nx,
                "dlc.nsp",
                None,
                "0100000000011001",
                GAME,
            ),
        ];
        let borrowed = borrow_and_resolve(&mut plans, "{title} [{titleId}].{ext}");
        assert_eq!(borrowed, [None, Some(0)]);
        assert_eq!(
            desired(&plans[1]),
            Path::new("out/Game [0100000000011001].nsz")
        );
    }

    /// An update-only WUA reads its title ID, version and content type, so
    /// it borrows the base game's title like any update. It is still copied.
    #[tokio::test]
    async fn update_only_wua_borrows_the_base_game_title_and_is_copied() {
        let dir = tempfile::tempdir().unwrap();
        let wuas = [
            (
                "game.wua",
                0x0005_0000_1010_2000u64,
                0u16,
                Some("<menu><longname_en>Game</longname_en></menu>"),
            ),
            ("update.wua", 0x0005_000E_1010_2000, 32, None),
        ];
        for (name, title_id, version, meta) in wuas {
            let file = std::fs::File::create(dir.path().join(name)).unwrap();
            let mut writer = crate::zar::ZarWriter::new(file, 1).unwrap();
            let folder = format!("{title_id:016x}_v{version}");
            let app = format!(
                "<app><title_id>{title_id:016X}</title_id><title_version>{version:04X}</title_version></app>"
            );
            writer
                .start_file(&format!("{folder}/code/app.xml"))
                .unwrap();
            writer.append_data(app.as_bytes()).unwrap();
            if let Some(meta) = meta {
                writer
                    .start_file(&format!("{folder}/meta/meta.xml"))
                    .unwrap();
                writer.append_data(meta.as_bytes()).unwrap();
            }
            writer.finish().unwrap();
        }
        let req = crate::runner::models::RunRequest {
            schema: None,
            operation: "organize".to_string(),
            input: Some(dir.path().to_path_buf()),
            output: None,
            config: None,
            preset: None,
            options: crate::runner::models::RunOptions::default(),
            dry_run: false,
            ctx: Default::default(),
        };
        let mut plans = Vec::new();
        for (index, (name, ..)) in wuas.into_iter().enumerate() {
            let (plan, _) = plan_unit(
                &req,
                index,
                &DatUnit::File(dir.path().join(name)),
                dir.path(),
                None,
                &HashSet::new(),
                Ok(None),
                None,
                &super::super::patch::PatchIndex::default(),
                &crate::util::NoProgress,
                &crate::util::NoProgress,
                &CancelToken::new(),
            )
            .await
            .unwrap();
            plans.push(plan);
        }

        let update = &plans[1];
        assert_eq!(update.decision, Decision::Keep, "{:?}", update.decision);
        assert_eq!(update.action, Action::Copy);
        assert_eq!(update.tokens.title, None);
        assert_eq!(update.tokens.title_id.as_deref(), Some("0005000E10102000"));
        assert_eq!(
            update.tokens.base_title_id.as_deref(),
            Some("0005000010102000")
        );
        assert_eq!(update.tokens.version.as_deref(), Some("32"));
        assert_eq!(update.tokens.content_type.as_deref(), Some("Update"));
        borrow_and_resolve(&mut plans, "{title} [{titleId}].{ext}");
        assert_eq!(
            desired(&plans[1]),
            Path::new("out/Game [0005000E10102000].wua")
        );
    }

    #[test]
    fn dlc_borrows_an_update_title_without_a_base_game() {
        let mut plans = vec![
            titled_plan(
                0,
                DetectedConsole::Nx,
                "update.nsp",
                Some("Game"),
                "0100000000010800",
                GAME,
            ),
            titled_plan(
                1,
                DetectedConsole::Nx,
                "dlc.nsp",
                None,
                "0100000000011001",
                GAME,
            ),
        ];
        borrow_and_resolve(&mut plans, "{title} [{titleId}].{ext}");
        assert_eq!(plans[1].tokens.title.as_deref(), Some("Game"));
    }

    /// The base game donates before an update that comes first in input
    /// order.
    #[test]
    fn base_game_title_wins_over_an_update_title() {
        let mut plans = vec![
            titled_plan(
                0,
                DetectedConsole::Nx,
                "update.nsp",
                Some("Update"),
                "0100000000010800",
                GAME,
            ),
            titled_plan(1, DetectedConsole::Nx, "game.nsp", Some("Game"), GAME, GAME),
            titled_plan(
                2,
                DetectedConsole::Nx,
                "dlc.nsp",
                None,
                "0100000000011001",
                GAME,
            ),
        ];
        borrow_and_resolve(&mut plans, "{title} [{titleId}].{ext}");
        assert_eq!(plans[2].tokens.title.as_deref(), Some("Game"));
    }

    /// Without a donor of the same console and base title id the DLC keeps
    /// its file name.
    #[test]
    fn dlc_without_a_donor_keeps_its_file_name() {
        let mut plans = vec![
            titled_plan(
                0,
                DetectedConsole::Wup,
                "game.wua",
                Some("Wii U Game"),
                GAME,
                GAME,
            ),
            titled_plan(
                1,
                DetectedConsole::Nx,
                "other.nsp",
                Some("Other"),
                "0100000000020000",
                "0100000000020000",
            ),
            titled_plan(
                2,
                DetectedConsole::Nx,
                "dlc.nsp",
                None,
                "0100000000011001",
                GAME,
            ),
        ];
        let borrowed = borrow_and_resolve(&mut plans, "{title}.{ext}");
        assert_eq!(borrowed, [None, None, None]);
        assert_eq!(desired(&plans[2]), Path::new("out/dlc.nsz"));
    }

    /// A borrowed title that would put two DLC on the base game's output
    /// falls back to the file name, so all three outputs stay and the base
    /// game keeps its own.
    #[test]
    fn colliding_borrowed_titles_fall_back_to_the_file_name() {
        let mut plans = vec![
            titled_plan(0, DetectedConsole::Nx, "game.nsp", Some("Game"), GAME, GAME),
            titled_plan(
                1,
                DetectedConsole::Nx,
                "dlc1.nsp",
                None,
                "0100000000011001",
                GAME,
            ),
            titled_plan(
                2,
                DetectedConsole::Nx,
                "dlc2.nsp",
                None,
                "0100000000011002",
                GAME,
            ),
        ];
        borrow_and_resolve(&mut plans, "{console}/{title}.{ext}");
        let preferences =
            super::super::select::Preferences::from_options(&Default::default()).unwrap();
        super::super::select::dedupe_by_path(&mut plans, &preferences, false, &|_| None);
        let outputs: Vec<&Path> = plans.iter().map(desired).collect();
        assert_eq!(
            outputs,
            [
                Path::new("out/Switch/Game.nsz"),
                Path::new("out/Switch/dlc1.nsz"),
                Path::new("out/Switch/dlc2.nsz"),
            ]
        );
        assert!(plans.iter().all(|plan| plan.decision == Decision::Keep));
    }

    /// A 3DS CDN DLC, which has no SMDH, takes the title of its base CIA.
    #[test]
    fn cdn_dlc_borrows_the_base_cia_title() {
        let unit = DatUnit::CueSet {
            cue: PathBuf::from("lib/dlc/tmd"),
            bins: Vec::new(),
        };
        let mut plans = vec![
            titled_plan(
                0,
                DetectedConsole::Ctr,
                "game.cia",
                Some("Game"),
                "0004000000030600",
                "0004000000030600",
            ),
            cdn_plan(
                1,
                &unit,
                "dlc".to_string(),
                PathBuf::new(),
                Platform::Ctr,
                0x0004_008C_0003_0600,
                0,
                &RunOptions::default(),
            ),
        ];
        borrow_and_resolve(&mut plans, "{title} [{contentType}].{ext}");
        assert_eq!(desired(&plans[1]), Path::new("out/Game [DLC].zcia"));
    }

    /// A DLC with a title of its own never names another DLC, and a game
    /// that is skipped in this run names nothing.
    #[test]
    fn only_an_organized_game_or_update_donates() {
        let mut titled_dlc = titled_plan(
            0,
            DetectedConsole::Nx,
            "dlc1.nsp",
            Some("Dlc One"),
            "0100000000011001",
            GAME,
        );
        titled_dlc.tokens.content_type = Some("DLC".to_string());
        let mut plans = vec![
            titled_dlc,
            titled_plan(
                1,
                DetectedConsole::Nx,
                "dlc2.nsp",
                None,
                "0100000000011002",
                GAME,
            ),
        ];
        let borrowed = borrow_and_resolve(&mut plans, "{title}.{ext}");
        assert_eq!(borrowed, [None, None]);
        assert_eq!(desired(&plans[1]), Path::new("out/dlc2.nsz"));

        let mut game = titled_plan(0, DetectedConsole::Nx, "game.nsp", Some("Game"), GAME, GAME);
        game.decision = Decision::Skip("filtered".to_string());
        let mut plans = vec![
            game,
            titled_plan(
                1,
                DetectedConsole::Nx,
                "dlc.nsp",
                None,
                "0100000000011001",
                GAME,
            ),
        ];
        borrow_and_resolve(&mut plans, "{title}.{ext}");
        assert_eq!(plans[1].tokens.title, None);
        assert_eq!(desired(&plans[1]), Path::new("out/dlc.nsz"));

        // An organized update donates in place of a skipped base game.
        let mut game = titled_plan(0, DetectedConsole::Nx, "game.nsp", Some("Game"), GAME, GAME);
        game.decision = Decision::Skip("filtered".to_string());
        let mut plans = vec![
            game,
            titled_plan(
                1,
                DetectedConsole::Nx,
                "update.nsp",
                Some("Game Update"),
                "0100000000010800",
                GAME,
            ),
            titled_plan(
                2,
                DetectedConsole::Nx,
                "dlc.nsp",
                None,
                "0100000000011001",
                GAME,
            ),
        ];
        let borrowed = borrow_and_resolve(&mut plans, "{title} [{titleId}].{ext}");
        assert_eq!(borrowed, [None, None, Some(1)]);
        assert_eq!(
            desired(&plans[2]),
            Path::new("out/Game Update [0100000000011001].nsz")
        );
    }

    /// A borrowed title the template cannot place falls back to the file
    /// name instead of failing the add-on.
    #[test]
    fn a_borrowed_title_the_template_rejects_falls_back() {
        let mut plans = vec![
            titled_plan(0, DetectedConsole::Nx, "game.nsp", Some(".."), GAME, GAME),
            titled_plan(
                1,
                DetectedConsole::Nx,
                "dlc.nsp",
                None,
                "0100000000011001",
                GAME,
            ),
        ];
        borrow_and_resolve(&mut plans, "{title}/{basename}.{ext}");
        assert!(plans[0].output_error.is_some());
        assert_eq!(plans[1].output_error, None);
        assert_eq!(desired(&plans[1]), Path::new("out/dlc/dlc.nsz"));
    }

    /// Two dumps of one DLC share the borrowed name and are left to
    /// `dedupe_by_path`.
    #[test]
    fn dumps_of_one_dlc_keep_the_borrowed_title() {
        let mut game = titled_plan(0, DetectedConsole::Nx, "game.xci", Some("Game"), GAME, GAME);
        game.tokens.ext = "xcz".to_string();
        let dlc = |index, name| {
            titled_plan(
                index,
                DetectedConsole::Nx,
                name,
                None,
                "0100000000011001",
                GAME,
            )
        };
        let mut plans = vec![game, dlc(1, "dlc a.nsp"), dlc(2, "dlc b.nsp")];
        borrow_and_resolve(&mut plans, "{title} [{titleId}].{ext}");
        for plan in &plans[1..] {
            assert_eq!(desired(plan), Path::new("out/Game [0100000000011001].nsz"));
        }
    }

    /// A DLC that falls back to its file name can land on another DLC's
    /// borrowed name, which then falls back too.
    #[test]
    fn a_fallback_name_that_collides_drops_the_next_borrowed_title() {
        const OTHER: &str = "0100000000020000";
        let mut other = titled_plan(1, DetectedConsole::Nx, "b.xci", Some("B"), OTHER, OTHER);
        other.tokens.ext = "xcz".to_string();
        let mut plans = vec![
            titled_plan(0, DetectedConsole::Nx, "a.nsp", Some("A"), GAME, GAME),
            other,
            titled_plan(
                2,
                DetectedConsole::Nx,
                "B.nsp",
                None,
                "0100000000011001",
                GAME,
            ),
            titled_plan(
                3,
                DetectedConsole::Nx,
                "x.nsp",
                None,
                "0100000000021001",
                OTHER,
            ),
        ];
        borrow_and_resolve(&mut plans, "{title}.{ext}");
        let outputs: Vec<&Path> = plans.iter().map(desired).collect();
        assert_eq!(
            outputs,
            [
                Path::new("out/A.nsz"),
                Path::new("out/B.xcz"),
                Path::new("out/B.nsz"),
                Path::new("out/x.nsz"),
            ]
        );
    }

    fn plan_with_stem(index: usize) -> UnitPlan {
        let mut tokens = TemplateTokens::new(None, Path::new("Game.gb"), "zip");
        tokens.console = Some("Game Boy".to_string());
        UnitPlan {
            index,
            source: PathBuf::from("Game.gb"),
            source_ext: "gb".to_string(),
            action: Action::Zip,
            tokens,
            input_subdir: PathBuf::new(),
            game: None,
            header: None,
            strip: 0,
            trim: None,
            drop_tail: 0,
            pad: 0,
            pad_fill: 0x00,
            patch: None,
            staging_error: None,
            output_error: None,
            match_error: None,
            member: None,
            desired: None,
            decision: Decision::Keep,
        }
    }
}
