//! The organize placement writers: zip, copy, and link. Everything funnels
//! through `prepare_output` for conflict handling, then writes the payload.

#[cfg(test)]
use super::WriteGuards;
use super::cue_set::SheetSet;
use super::ext_of;
use super::plan::{Action, UnitPlan, action_label};
use super::skip_row;
use crate::dat::units::DatUnit;
use crate::runner::models::{OUTPUT_EXISTS, OrganizeRow, RunOptions, RunRequest, VerifyVerdict};
use crate::runner::ops::{conflict_policy, elapsed_ms, preflight_space};
use crate::runner::{invalid_arg, is_cancelled_error};
use crate::util::archive::kind_of;
use crate::util::archive_write::{sole_member, split_name};
use crate::util::fs::same_volume;
use crate::util::hash::Reshape;
use crate::util::{
    ArchiveFormat, CancelToken, Cancelled, ConflictPolicy, FileStatus, OutputExists, OutputVerify,
    PlanDecision, ProgressReporter, VerifyOutcome, ZipFormat, ZipMember, atomic_write,
    publish_temp, scratch_output_file, scratch_output_path, validate_torrentzip,
    verify_existing_output, write_archive,
};
use anyhow::{Context, Result};
use std::path::{Component, Path, PathBuf};
use std::time::Instant;

/// How `link_mode` places outputs whose bytes stay as they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LinkMode {
    Hard,
    Sym { relative: bool },
    Ref,
}

/// Parses the `link_mode` option; `symlink` cannot be combined with
/// `move_source` (the link would outlive its deleted target).
pub(super) fn link_mode(options: &RunOptions) -> Result<Option<LinkMode>> {
    let Some(mode) = options.link_mode.as_deref() else {
        return Ok(None);
    };
    let mode = match mode {
        "hardlink" => LinkMode::Hard,
        "symlink" => {
            if options.move_source == Some(true) {
                return Err(invalid_arg(
                    "link_mode \"symlink\" cannot be combined with move_source",
                ));
            }
            LinkMode::Sym {
                relative: options.symlink_relative == Some(true),
            }
        }
        "reflink" => LinkMode::Ref,
        other => {
            return Err(invalid_arg(format!(
                "invalid link_mode {other:?}; expected \"hardlink\", \"symlink\" or \"reflink\""
            )));
        }
    };
    Ok(Some(mode))
}

/// Parses the `archive_format` option, zip by default. `zip_format`
/// (TorrentZip by default) is validated whatever the archive format and
/// only picks the zip flavour.
pub(super) fn archive_format(options: &RunOptions) -> Result<ArchiveFormat> {
    let zip = match options.zip_format.as_deref() {
        None => ZipFormat::TorrentZip,
        Some(value) => ZipFormat::parse(value).ok_or_else(|| {
            invalid_arg(format!(
                "invalid zip_format {value:?}; expected \"torrentzip\" or \"rvzstd\""
            ))
        })?,
    };
    match options.archive_format.as_deref() {
        None | Some("zip") => Ok(ArchiveFormat::Zip(zip)),
        Some("7z") => Ok(ArchiveFormat::SevenZ),
        Some("tar") => Ok(ArchiveFormat::Tar),
        Some("tar.gz") => Ok(ArchiveFormat::TarGz),
        Some(other) => Err(invalid_arg(format!(
            "invalid archive_format {other:?}; expected \"zip\", \"7z\", \"tar\" or \"tar.gz\""
        ))),
    }
}

/// Places a unit by zipping, copying, or linking it, with the same conflict
/// and dry-run semantics as `prepare_output`. Source deletion is the
/// execute loop's job: it fires only once every plan of a unit succeeded.
/// `consume_source` marks `source` as an extraction only this plan reads, so
/// a plain copy moves it into place instead of copying its bytes.
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_place(
    req: &RunRequest,
    plan: &UnitPlan,
    unit: &DatUnit,
    own_sources: &[PathBuf],
    source: &Path,
    consume_source: bool,
    demote_reason: Option<&'static str>,
    archive_format: ArchiveFormat,
    link_mode: Option<LinkMode>,
    guards: &super::WriteGuards<'_>,
    progress: &dyn ProgressReporter,
    file_progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<OrganizeRow> {
    let unit_started = Instant::now();
    let dry_run = req.dry_run;
    let primary = unit.display_path().to_path_buf();
    let console = plan.tokens.console.clone();
    let input_bytes = unit.size_bytes();
    let policy = conflict_policy(req)?;

    // `zip_exclude` demotions already happened at
    // plan time in `resolve_paths`: `plan.action` and `plan.desired` carry
    // the final verb and output path.
    let desired = plan
        .desired
        .as_ref()
        .expect("Keep plan without a resolved output path");
    // A demoted link places as a copy: linked sources must be plain files.
    let action = if demote_reason.is_some() {
        &Action::Copy
    } else {
        &plan.action
    };
    let action_str = action_label(action);

    // The restore was sized for the file as it was scanned. On one replaced
    // since then, such as by its full original, it would cut off real data.
    if !dry_run
        && plan.rewrites_payload()
        && let Some(trim) = &plan.trim
        && std::fs::metadata(source).map(|meta| meta.len()).ok()
            != Some(trim.data_len + plan.drop_tail)
    {
        return Ok(super::failed_row(
            &primary,
            console,
            action_str,
            format!("{} changed since it was scanned", primary.display()),
            input_bytes,
            unit_started,
            dry_run,
        ));
    }

    // Dry runs need the digest for `overwrite-invalid` only when an existing
    // unreleased output will be compared; real runs keep the existing behavior.
    let verify_after = !dry_run && req.options.verify_after == Some(true);
    let conflict_digest = policy == ConflictPolicy::OverwriteInvalid
        && (!dry_run
            || (super::cue_set::output_exists(plan, unit, desired)
                && !guards.is_released(desired)));
    let needs_digest = match action {
        Action::Link => conflict_digest,
        _ => verify_after || conflict_digest,
    };
    // A cue or gdi set copies every track with its sheet. A dry run reads
    // an archive's set only to verify an existing output, the one case it
    // stages the archive for.
    let set = if dry_run && !needs_digest && plan.member.is_some() {
        Ok(None)
    } else {
        SheetSet::load(plan, unit, source).await
    };
    let set = match set {
        Ok(set) => set,
        Err(err) => {
            return Ok(super::failed_row(
                &primary,
                console,
                action_str,
                super::plan::error_detail(&err),
                input_bytes,
                unit_started,
                dry_run,
            ));
        }
    };
    // One digest per payload file: the source, or each track of a set.
    let mut digests = Vec::new();
    if needs_digest {
        let payload: Vec<&Path> = match &set {
            Some(set) => set.tracks.iter().map(PathBuf::as_path).collect(),
            None => vec![source],
        };
        for path in payload {
            match source_digest(path, plan.reshape(), cancel).await {
                Ok(digest) => digests.push(digest),
                Err(err) if is_cancelled_error(&err) => return Err(err),
                Err(err) => {
                    return Ok(super::failed_row(
                        &primary,
                        console,
                        action_str,
                        super::plan::error_detail(&err),
                        input_bytes,
                        unit_started,
                        dry_run,
                    ));
                }
            }
        }
    }
    let verify_target = match (&set, action, digests.first()) {
        (_, _, None) => OutputVerify::None,
        (Some(set), _, Some(_)) => set.verify_target(desired, &digests),
        (None, Action::Zip, Some(&(crc, size))) => match archive_format {
            ArchiveFormat::Zip(format) => OutputVerify::Zip {
                format,
                crc,
                size,
                member: zip_member_name(plan, desired),
            },
            format => OutputVerify::Archive {
                format,
                crc,
                size,
                member: zip_member_name(plan, desired),
            },
        },
        (None, _, Some(&(crc, size))) => OutputVerify::Raw { crc, size },
    };
    // Each written track's own guard check; a track already at its output
    // is its own source, in place, and never refused.
    let refuse_tracks = || {
        super::cue_set::written_tracks(plan, unit, desired)
            .iter()
            .find_map(|track| {
                guards.refuse_at(plan, track, &[], input_bytes, unit_started, dry_run)
            })
    };
    let output_bytes = |output: &Path| {
        let tracks = set.as_ref().map_or(Vec::new(), |set| set.outputs(output));
        std::iter::once(output)
            .chain(tracks.iter().map(PathBuf::as_path))
            .map(crate::util::fs::file_len)
            .sum::<u64>()
    };

    // `prepare_output` owns the conflict handling end to end: under
    // `overwrite-invalid` it verifies the existing output against this
    // payload and reports a kept valid output through the flag, so the row
    // below can name the verified output the way a dry run's plan does.
    let mut detail = demote_reason.map(str::to_string);
    let prepared = crate::runner::ops::prepare_output_quiet(
        progress,
        req,
        &primary,
        desired,
        &action_str,
        verify_target.clone(),
        cancel,
        guards.is_released(desired),
        &|sheet| super::cue_set::written_tracks(plan, unit, sheet),
    )
    .await;
    let prepared = match prepared {
        Ok(prepared) => prepared,
        Err(err) if is_cancelled_error(&err) => return Err(err),
        Err(err) if OutputExists::in_chain(&err) => {
            progress.warn(&err.to_string());
            return Ok(skip_row(
                &primary,
                console,
                OUTPUT_EXISTS,
                Some(desired.clone()),
                input_bytes,
                unit_started,
                dry_run,
            ));
        }
        Err(err) => {
            return Ok(super::failed_row(
                &primary,
                console,
                action_str,
                super::plan::error_detail(&err),
                input_bytes,
                unit_started,
                dry_run,
            ));
        }
    };
    // An archive already in the target form is placed as it is, linked when a
    // link mode is set. Reading it tells a dry run only whether it links.
    let writes = match &prepared.line {
        Some(line) => !matches!(line.decision, PlanDecision::Skip | PlanDecision::KeepValid),
        None => prepared.output.is_some(),
    };
    let passthrough = writes
        && *action == Action::Zip
        && (link_mode.is_some() || !dry_run)
        && archive_passthrough(plan, archive_format, &primary, desired, cancel).await;
    // A cancelled check reads as no match.
    if cancel.is_cancelled() {
        return Err(Cancelled.into());
    }
    let (action, action_str) = if passthrough && link_mode.is_some() {
        (&Action::Link, action_label(&Action::Link))
    } else {
        (action, action_str)
    };
    // `source` is the extracted member for an archive, which links itself.
    let link_target: &Path = if passthrough { &primary } else { source };
    let refusal = match (&prepared.output, link_mode) {
        (Some(output), Some(LinkMode::Sym { .. })) if writes && *action == Action::Link => {
            symlink_refusal(link_target, output)
        }
        _ => None,
    };
    if let Some(detail) = refusal {
        return Ok(super::failed_row(
            &primary,
            console,
            action_str,
            detail,
            input_bytes,
            unit_started,
            dry_run,
        ));
    }
    if let Some(mut line) = prepared.line {
        // A dry run shows the refusal the real run would make: a write the
        // guards would refuse (a corrupt foreign file under the input, a
        // path this run already realized, a set's track) previews as the
        // failure, never as a write.
        if matches!(
            line.decision,
            PlanDecision::RewriteInvalid | PlanDecision::New | PlanDecision::Overwrite
        ) && let Some(row) = guards
            .refuse(plan, own_sources, input_bytes, unit_started, dry_run)
            .or_else(refuse_tracks)
        {
            return Ok(row);
        }
        line.input = primary.clone();
        let (status, detail) = super::plan_outcome(&line.decision);
        return Ok(OrganizeRow {
            input: primary,
            output: Some(line.output),
            console,
            action: action_str,
            status,
            planned: dry_run,
            verify: None,
            detail,
            input_bytes,
            output_bytes: 0,
            elapsed_ms: elapsed_ms(unit_started),
            folder: None,
            missing_keys: None,
        });
    }
    if prepared.kept_valid {
        // The existing output verified valid: the row is a skip naming the
        // kept output, so playlists re-plan and clean keeps the file.
        return Ok(skip_row(
            &primary,
            console,
            super::VERIFIED_VALID,
            Some(desired.clone()),
            input_bytes,
            unit_started,
            dry_run,
        ));
    }
    let Some(output) = prepared.output else {
        return Ok(skip_row(
            &primary,
            console,
            OUTPUT_EXISTS,
            Some(desired.clone()),
            input_bytes,
            unit_started,
            dry_run,
        ));
    };
    // Under `overwrite-invalid` a valid existing output was kept above, so
    // a write this far down is a rewrite of an invalid or unrelated file:
    // the write guards still get the final say before it lands.
    if let Some(row) = guards
        .refuse(plan, own_sources, input_bytes, unit_started, dry_run)
        .or_else(refuse_tracks)
    {
        return Ok(row);
    }
    // The guards passed: announce the rewrite the quiet `prepare_output`
    // withheld, only when an existing output verified invalid.
    if prepared.rewrite_invalid {
        log::info!(
            "Rewriting, output failed verification: {}",
            desired.display()
        );
    }
    // Conversions and copies can inflate a file well past its input size;
    // refuse the write when the output volume lacks room, per unit, unless
    // the run skipped the check. The payload is what lands: the source's
    // size minus a stripped header or restore footer plus trim padding, or a
    // whole set. Links write nothing.
    if *action != Action::Link && req.options.skip_space_check != Some(true) {
        let payload_bytes = match &set {
            Some(set) => set.size(),
            None => {
                let source_len = std::fs::metadata(source)
                    .map(|meta| meta.len())
                    .unwrap_or(input_bytes);
                plan.reshape().payload_len(source_len).unwrap_or(source_len)
            }
        };
        if let Err(err) = preflight_space(output.parent().unwrap_or(&output), payload_bytes) {
            return Ok(super::failed_row(
                &primary,
                console,
                action_str,
                super::plan::error_detail(&err),
                input_bytes,
                unit_started,
                dry_run,
            ));
        }
    }
    let written = match action {
        Action::Zip if passthrough => copy_passthrough(&primary, &output, cancel).await,
        Action::Zip => {
            write_zip_output(
                plan,
                archive_format,
                source,
                desired,
                &output,
                file_progress,
                cancel,
            )
            .await
        }
        Action::Copy => match &set {
            Some(set) => copy_set(set, &output, cancel).await,
            None if consume_source && !plan.rewrites_payload() => {
                move_output(source, &output, cancel).await
            }
            None => copy_output(source, &output, plan.reshape(), cancel).await,
        },
        Action::Link => {
            let mode = link_mode.expect("Link plans imply a parsed link_mode");
            link_output(link_target, &output, mode).await
        }
        Action::Convert { .. } => unreachable!("conversions are dispatched to run_conversion"),
    };
    if let Err(err) = written {
        if is_cancelled_error(&err) {
            return Err(err);
        }
        return Ok(super::failed_row(
            &primary,
            console,
            action_str,
            super::plan::error_detail(&err),
            input_bytes,
            unit_started,
            dry_run,
        ));
    }
    if passthrough {
        detail = Some(match archive_format {
            ArchiveFormat::Zip(_) => "already torrentzip".to_string(),
            format => format!("already {}", format.ext()),
        });
    }
    // `verify_after` re-checks the freshly written output with the same
    // integrity check `overwrite-invalid` uses; a mismatch fails the row.
    // Links write nothing of their own, so there is nothing to verify. A
    // set's sheet and tracks are named after where it landed.
    if verify_after && !matches!(action, Action::Link) {
        let verify_target = match &set {
            Some(set) => set.verify_target(&output, &digests),
            None => verify_target,
        };
        match verify_existing_output(progress, &output, verify_target, cancel.clone()).await {
            Ok(VerifyOutcome::Valid) => {}
            Ok(VerifyOutcome::Invalid) => {
                return Ok(OrganizeRow {
                    input: primary,
                    output: Some(output.clone()),
                    console,
                    action: action_str,
                    status: FileStatus::Failed,
                    planned: dry_run,
                    verify: Some(VerifyVerdict::Failed),
                    detail: Some(format!(
                        "{}: written output does not match the source",
                        super::VERIFY_FAILED_PREFIX
                    )),
                    input_bytes,
                    output_bytes: output_bytes(&output),
                    elapsed_ms: elapsed_ms(unit_started),
                    folder: None,
                    missing_keys: None,
                });
            }
            // The check never produced a verdict: the freshly written
            // output could not be read back. The row fails so the source is
            // never released, and the detail names the cause.
            Ok(VerifyOutcome::Unverified(cause)) => {
                return Ok(OrganizeRow {
                    input: primary,
                    output: Some(output.clone()),
                    console,
                    action: action_str,
                    status: FileStatus::Failed,
                    planned: dry_run,
                    verify: Some(VerifyVerdict::Unverified),
                    detail: Some(format!("verify error: {cause}")),
                    input_bytes,
                    output_bytes: output_bytes(&output),
                    elapsed_ms: elapsed_ms(unit_started),
                    folder: None,
                    missing_keys: None,
                });
            }
            Err(err) if is_cancelled_error(&err) || cancel.is_cancelled() => return Err(err),
            Err(err) => {
                return Ok(OrganizeRow {
                    input: primary,
                    output: Some(output.clone()),
                    console,
                    action: action_str,
                    status: FileStatus::Failed,
                    planned: dry_run,
                    verify: Some(VerifyVerdict::Unverified),
                    // The verify could not run: a transient error, not a bad
                    // output, so the path keeps its clean protection.
                    detail: Some(format!("verify error: {err:#}")),
                    input_bytes,
                    output_bytes: output_bytes(&output),
                    elapsed_ms: elapsed_ms(unit_started),
                    folder: None,
                    missing_keys: None,
                });
            }
        }
    }
    // A stripped console header is worth naming on the row: the output's
    // payload differs from the source file by the skipped header bytes.
    if plan.strip > 0
        && let Some(header) = &plan.header
    {
        let note = format!("header stripped: {}", header.kind);
        detail = Some(match detail.take() {
            Some(existing) => format!("{existing}; {note}"),
            None => note,
        });
    }
    Ok(OrganizeRow {
        input: primary,
        output: Some(output.clone()),
        console,
        action: action_str,
        status: FileStatus::Ok,
        planned: dry_run,
        // A link writes nothing of its own, so verify_after checks nothing
        // for it; every other placement that passed above was verified.
        verify: (verify_after && !matches!(action, Action::Link))
            .then_some(VerifyVerdict::Verified),
        detail,
        input_bytes,
        output_bytes: output_bytes(&output),
        elapsed_ms: elapsed_ms(unit_started),
        folder: None,
        missing_keys: None,
    })
}

/// The member name a zip placement writes: the planned stem with the source's
/// extension, or the headerless target extension when a header is stripped.
fn zip_member_name(plan: &UnitPlan, desired: &Path) -> String {
    format!(
        "{}.{}",
        split_name(desired).0.unwrap_or("output"),
        plan.payload_ext()
    )
}

/// Byte sink counting every chunk it absorbs, so the size a digest pair
/// reports is the size that was actually streamed.
struct CountingSink<S> {
    inner: S,
    count: u64,
}

impl<S: crate::util::hash::PumpSink> crate::util::hash::PumpSink for CountingSink<S> {
    fn absorb(&mut self, chunk: &[u8]) -> std::io::Result<()> {
        self.inner.absorb(chunk)?;
        self.count += chunk.len() as u64;
        Ok(())
    }
}

/// Byte sink writing every chunk through to the output file.
struct WriterSink<'a>(&'a mut dyn std::io::Write);

impl crate::util::hash::PumpSink for WriterSink<'_> {
    fn absorb(&mut self, chunk: &[u8]) -> std::io::Result<()> {
        self.0.write_all(chunk)
    }
}

/// Streams `source` through CRC-32 (ISO-HDLC) with the plan's `reshape`
/// applied (the payload a zip member or copy carries), returning the digest
/// and size an output must match. One pass, no cache.
async fn source_digest(
    source: &Path,
    reshape: Reshape,
    cancel: &CancelToken,
) -> Result<(u32, u64)> {
    let src = source.to_path_buf();
    let cancel = cancel.clone();
    tokio::task::spawn_blocking(move || {
        let mut input =
            std::fs::File::open(&src).with_context(|| format!("opening {}", src.display()))?;
        let mut sink = CountingSink {
            inner: crate::util::hash::CRC32.digest(),
            count: 0,
        };
        crate::util::hash::pump_skip_pad(
            &mut input,
            &mut sink,
            reshape,
            &crate::util::NoProgress,
            &cancel,
        )?;
        Ok((sink.inner.finalize(), sink.count))
    })
    .await
    .context("hashing source")?
}

/// True when the unit's own archive input can be placed byte-for-byte instead
/// of repacking: it is already in the chosen format (for zip, a structured
/// zip of the requested flavour), holds exactly the one member this plan
/// would write under its planned name, and needs no header strip or padding
/// restored. A patched plan never passes through: its output is a different
/// artifact than the input archive.
async fn archive_passthrough(
    plan: &UnitPlan,
    format: ArchiveFormat,
    primary: &Path,
    desired: &Path,
    cancel: &CancelToken,
) -> bool {
    if plan.patch.is_some() || plan.rewrites_payload() {
        return false;
    }
    let same_kind = match format {
        ArchiveFormat::Zip(_) => ext_of(primary).eq_ignore_ascii_case("zip"),
        format => kind_of(primary) == Some(format.kind()),
    };
    if !same_kind {
        return false;
    }
    let member_name = zip_member_name(plan, desired);
    let path = primary.to_path_buf();
    let cancel = cancel.clone();
    tokio::task::spawn_blocking(move || match format {
        ArchiveFormat::Zip(zip) => matches!(
            validate_torrentzip(&path),
            Ok(Some((fmt, entries)))
                if fmt == zip && entries.len() == 1 && entries[0].name == member_name
        ),
        format => matches!(
            sole_member(&path, format.kind(), &cancel),
            Ok(Some((name, _))) if name == member_name
        ),
    })
    .await
    .unwrap_or(false)
}

/// Places an input archive byte-for-byte with `atomic_write`, so a failed
/// copy leaves any existing output untouched.
async fn copy_passthrough(input: &Path, output: &Path, cancel: &CancelToken) -> Result<()> {
    if cancel.is_cancelled() {
        return Err(Cancelled.into());
    }
    let src = input.to_path_buf();
    let dst = output.to_path_buf();
    tokio::task::spawn_blocking(move || {
        atomic_write(&dst, true, |file| {
            let mut input = std::fs::File::open(&src)?;
            std::io::copy(&mut input, file)?;
            Ok::<(), anyhow::Error>(())
        })
    })
    .await
    .context("copying the input archive")?
    .context("copying the input archive")?;
    Ok(())
}

/// Writes `source` as the single member of a new archive at `output`.
/// The member keeps the planned stem (under the headerless extension when a
/// console header is stripped), even when a conflict renamed the output file.
async fn write_zip_output(
    plan: &UnitPlan,
    format: ArchiveFormat,
    source: &Path,
    desired: &Path,
    output: &Path,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<()> {
    let member = ZipMember {
        name: zip_member_name(plan, desired),
        path: source.to_path_buf(),
        reshape: plan.reshape(),
    };
    let dst = output.to_path_buf();
    let cancel = cancel.clone();
    crate::util::spawn_blocking_with_progress(progress, move |progress| {
        write_archive(&member, &dst, format, progress, &cancel)
    })
    .await
}

/// Copies `source` to `output` through a scratch sibling and rename, in
/// chunks so cancellation lands between them; the scratch file is removed on
/// any failure or cancellation. `reshape` strips a header and restores the
/// padding.
async fn copy_output(
    source: &Path,
    output: &Path,
    reshape: Reshape,
    cancel: &CancelToken,
) -> Result<()> {
    let src = source.to_path_buf();
    let dst = output.to_path_buf();
    let cancel = cancel.clone();
    tokio::task::spawn_blocking(move || {
        atomic_write(&dst, true, |file| {
            let mut input = std::fs::File::open(&src)?;
            let mut sink = WriterSink(file);
            crate::util::hash::pump_skip_pad(
                &mut input,
                &mut sink,
                reshape,
                &crate::util::NoProgress,
                &cancel,
            )?;
            Ok::<(), anyhow::Error>(())
        })
    })
    .await
    .context("copying output")??;
    Ok(())
}

/// Copies a cue or gdi set with its sheet landing at `output`. Every track
/// is staged into a scratch sibling of its output first, so a failure or
/// cancellation while copying leaves every existing output as it was. The
/// staged tracks are then published and the rewritten sheet written last;
/// a failure there removes only the published tracks that did not exist
/// before. A track already at its output is its own source, so it is
/// neither written nor removed.
async fn copy_set(set: &SheetSet<'_>, output: &Path, cancel: &CancelToken) -> Result<()> {
    let mut staged = Vec::new();
    for (source, track) in set.tracks.iter().zip(set.outputs(output)) {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        if super::same_location(source, &track) {
            continue;
        }
        let src = source.clone();
        let scratch = track.clone();
        let cancel = cancel.clone();
        let temp = tokio::task::spawn_blocking(move || {
            let (mut file, temp) = scratch_output_file(&scratch)?.into_parts();
            let mut input = std::fs::File::open(&src)?;
            crate::util::hash::pump_skip_pad(
                &mut input,
                &mut WriterSink(&mut file),
                Reshape::default(),
                &crate::util::NoProgress,
                &cancel,
            )?;
            Ok::<_, std::io::Error>(temp)
        })
        .await
        .context("copying a track")?
        .with_context(|| format!("copying {}", source.display()))?;
        staged.push((temp, track));
    }
    if cancel.is_cancelled() {
        return Err(Cancelled.into());
    }
    let sheet = set.rewrite(output);
    let dst = output.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut created = Vec::new();
        let placed = staged
            .into_iter()
            .try_for_each(|(temp, track)| {
                let existed = std::fs::symlink_metadata(&track).is_ok();
                publish_temp(temp, &track, true)?;
                if !existed {
                    created.push(track);
                }
                Ok(())
            })
            .and_then(|()| {
                atomic_write(&dst, true, |file| std::io::Write::write_all(file, &sheet))
            });
        if placed.is_err() {
            for track in &created {
                let _ = std::fs::remove_file(track);
            }
        }
        placed
    })
    .await
    .context("writing the set")?
    .context("writing the set")?;
    Ok(())
}

/// Moves a disposable `source` to `output`: a rename when both sit on one
/// volume, else a [`copy_output`].
async fn move_output(source: &Path, output: &Path, cancel: &CancelToken) -> Result<()> {
    if std::fs::rename(source, output).is_ok() {
        return Ok(());
    }
    copy_output(source, output, Reshape::default(), cancel).await
}

/// Places a filesystem link at `output` pointing at `source`. The link is
/// created under a scratch sibling name (the same naming `scratch_output_path`
/// uses for writers) and `rename`d over `output`, so an existing output is
/// never removed before the new link is known to succeed; a failed link
/// creation leaves it untouched.
async fn link_output(source: &Path, output: &Path, mode: LinkMode) -> Result<()> {
    let src = source.to_path_buf();
    let dst = output.to_path_buf();
    tokio::task::spawn_blocking(move || {
        // Scratch writers create the output's parent for themselves; links
        // bring their own.
        if let Some(parent) = dst.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        // `scratch_output_path` pre-creates an empty placeholder to reserve
        // the name; link syscalls refuse an existing destination, so it is
        // removed again right before the link takes its place.
        let scratch = scratch_output_path(&dst)?;
        std::fs::remove_file(&scratch)?;
        let created = match mode {
            LinkMode::Hard => {
                // The link must reference the file itself, not a symlink in
                // its place: the source is resolved to its target first, so
                // the output never dangles when the input link goes away.
                let target = std::fs::canonicalize(&src).unwrap_or_else(|_| src.clone());
                std::fs::hard_link(&target, &scratch).context("hard linking output")
            }
            LinkMode::Sym { relative } => {
                let target = if relative {
                    relative_target(&src, &dst)
                } else {
                    // `absolute` keeps the spelling lexical: canonicalizing
                    // would resolve intermediate symlinks the link should
                    // keep pointing through.
                    std::path::absolute(&src).unwrap_or_else(|_| src.clone())
                };
                #[cfg(unix)]
                {
                    std::os::unix::fs::symlink(&target, &scratch).context("symlinking output")
                }
                #[cfg(windows)]
                {
                    std::os::windows::fs::symlink_file(&target, &scratch)
                        .context("symlinking output")
                }
            }
            LinkMode::Ref => reflink_copy::reflink(&src, &scratch).context("reflinking output"),
        };
        if let Err(err) = created {
            let _ = std::fs::remove_file(&scratch);
            return Err(err);
        }
        std::fs::rename(&scratch, &dst).context("placing linked output")?;
        Ok(())
    })
    .await
    .context("linking output")??;
    Ok(())
}

/// Why a symlink to `source` must not replace `output`: a file on another
/// volume can be `source` itself. One file seen through two mounts, such as a
/// union folder and the disk behind it or a share under two names, shares no
/// reliable identity to tell. In a union folder a link that loops can hide
/// `source`, which the replacement would delete.
fn symlink_refusal(source: &Path, output: &Path) -> Option<String> {
    let absent = |err: &std::io::Error| err.kind() == std::io::ErrorKind::NotFound;
    let shown = output.display();
    let meta = match std::fs::symlink_metadata(output) {
        Ok(meta) => meta,
        Err(err) if absent(&err) => return None,
        Err(err) => return Some(format!("checking {shown}: {err}")),
    };
    if meta.is_symlink() {
        return match std::fs::metadata(output) {
            Err(err) if !absent(&err) => Some(format!(
                "{shown} is a symlink that cannot be resolved and could hide the source in a union folder, so it is not replaced: {err}"
            )),
            _ => None,
        };
    }
    if !meta.is_file() {
        return None;
    }
    match same_volume(source, output) {
        Ok(true) => None,
        Ok(false) => Some(format!(
            "{shown} is on another filesystem and could be the source itself, so no symlink replaces it; remove it only if it is a separate copy"
        )),
        Err(err) => Some(format!(
            "comparing {shown} with {}: {err}",
            source.display()
        )),
    }
}

/// A pathdiff-free relative path from the link's directory to `target`,
/// built from common-prefix stripping alone. Both paths are absolutized
/// first (an output dir spelled relatively would otherwise share no prefix
/// with an absolute source and produce a nonsense `../..` chain), and the
/// `..` chain is computed from the link directory's canonical form,
/// falling back to its absolute spelling when it does not exist yet, so a
/// link behind a symlinked output dir still resolves.
fn relative_target(target: &Path, link: &Path) -> PathBuf {
    let target = std::path::absolute(target).unwrap_or_else(|_| target.to_path_buf());
    let link = std::path::absolute(link).unwrap_or_else(|_| link.to_path_buf());
    let base = link.parent().unwrap_or(Path::new(".")).to_path_buf();
    // The chain must count the hops the kernel actually takes, so a
    // symlinked output dir is resolved here. The target's spelling stays
    // lexical: canonicalizing it would resolve intermediate symlinks the
    // link should keep pointing through. Both sides go through
    // `without_verbatim_prefix` so a canonical `\\?\C:\...` (or verbatim
    // UNC) base and a plain target compare in one prefix form.
    let base = without_verbatim_prefix(std::fs::canonicalize(&base).unwrap_or(base));
    let target = without_verbatim_prefix(target);
    let base: Vec<Component> = base.components().collect();
    let target_parts: Vec<Component> = target.components().collect();
    let common = base
        .iter()
        .zip(target_parts.iter())
        .take_while(|(b, t)| b == t)
        .count();
    if common == 0 {
        // Windows only: paths on different drives share no prefix at all,
        // and no `..` chain can cross a drive boundary, so the link keeps
        // the absolute target. Unix absolute paths always share the root.
        return target;
    }
    let mut relative = PathBuf::new();
    for _ in &base[common..] {
        relative.push("..");
    }
    for component in &target_parts[common..] {
        relative.push(component.as_os_str());
    }
    relative
}

/// Rewrites a verbatim path to its plain form so a canonical and a plain
/// spelling of one location share a path prefix: `\\?\C:\dir` (what
/// `canonicalize` returns on Windows) becomes `C:\dir`, and
/// `\\?\UNC\server\share\dir` becomes `\\server\share\dir`. A
/// mapped network drive canonicalizes to its UNC share while the target
/// keeps its drive letter, so such a link stays absolute. Any other path,
/// and every path off Windows, is returned unchanged.
#[cfg(windows)]
fn without_verbatim_prefix(path: PathBuf) -> PathBuf {
    let plain = {
        let text = path.to_string_lossy();
        text.strip_prefix(r"\\?\").and_then(|rest| {
            if let Some(unc) = rest.strip_prefix(r"UNC\") {
                Some(PathBuf::from(format!(r"\\{unc}")))
            } else if rest.as_bytes().get(1) == Some(&b':') {
                Some(PathBuf::from(rest))
            } else {
                None
            }
        })
    };
    plain.unwrap_or(path)
}

#[cfg(not(windows))]
fn without_verbatim_prefix(path: PathBuf) -> PathBuf {
    path
}

#[cfg(test)]
mod tests {
    use super::super::plan::Decision;
    use super::*;
    use crate::runner::RecordingProgress;
    use crate::runner::models::{RunData, RunResponse};
    use crate::util::write_torrentzip;
    use tempfile::TempDir;

    /// A 0xC0-byte GBA cartridge image: fixed 0x96 byte at 0xB2 and a title
    /// at 0xA0, enough for `nintendo::agb::parse` to succeed.
    fn gba_bytes() -> Vec<u8> {
        let mut data = vec![0u8; 0xC0];
        data[0xB2] = 0x96;
        data[0xA0..0xA8].copy_from_slice(b"TESTGAME");
        data
    }

    fn organize_request(input: &Path, output_dir: Option<&Path>, dry_run: bool) -> RunRequest {
        RunRequest {
            schema: None,
            operation: "organize".to_string(),
            input: Some(input.to_path_buf()),
            output: None,
            config: None,
            preset: None,
            options: RunOptions {
                output_dir: output_dir.map(Path::to_path_buf),
                ..RunOptions::default()
            },
            dry_run,
            ctx: crate::runner::models::RunContext::default(),
        }
    }

    fn rows_of(response: RunResponse) -> Vec<OrganizeRow> {
        match response.data {
            Some(RunData::Organize(data)) => data.rows,
            other => panic!("expected organize data, got {other:?}"),
        }
    }

    fn row_for<'a>(rows: &'a [OrganizeRow], name: &str) -> &'a OrganizeRow {
        rows.iter()
            .find(|row| {
                row.input
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy() == name)
            })
            .unwrap_or_else(|| panic!("no row for {name}"))
    }

    /// An input zip that is already a torrentzip of exactly the planned member
    /// is placed byte-for-byte instead of re-zipped.
    #[tokio::test]
    async fn torrentzip_passthrough_copies_bytes_identically() {
        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        // The zip's source payload is built outside the library so its plain
        // .gba never competes with the zip for the same output path.
        let scratch = TempDir::new().unwrap();
        let raw = scratch.path().join("Test Game.gba");
        std::fs::write(&raw, gba_bytes()).unwrap();
        let zip_path = lib.path().join("Test Game.zip");
        write_torrentzip(
            &ZipMember {
                name: "Test Game.gba".to_string(),
                path: raw,
                reshape: Reshape::default(),
            },
            &zip_path,
            ZipFormat::TorrentZip,
            &crate::util::NoProgress,
            &CancelToken::new(),
        )
        .unwrap();
        let input = std::fs::read(&zip_path).unwrap();

        let response = super::super::organize(
            organize_request(lib.path(), Some(out.path()), false),
            &RecordingProgress::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();
        let rows = rows_of(response);
        let row = row_for(&rows, "Test Game.zip");
        assert_eq!(row.status, FileStatus::Ok, "{:?}", row.detail);
        assert_eq!(row.action, "zip");
        assert_eq!(row.detail.as_deref(), Some("already torrentzip"));
        let output = row.output.clone().unwrap();
        assert_eq!(std::fs::read(&output).unwrap(), input);
    }

    /// The free-space check never refuses a linked archive, which writes
    /// nothing; the same archive placed as a copy is refused.
    #[tokio::test]
    async fn a_linked_archive_skips_the_free_space_check() {
        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        let archive = lib.path().join("Test Game.zip");
        let raw = out.path().join("payload");
        std::fs::write(&raw, gba_bytes()).unwrap();
        write_torrentzip(
            &ZipMember {
                name: "Test Game.gba".to_string(),
                path: raw,
                reshape: Reshape::default(),
            },
            &archive,
            ZipFormat::TorrentZip,
            &crate::util::NoProgress,
            &CancelToken::new(),
        )
        .unwrap();
        // Sparse, and larger than any volume the tests run on has free.
        let member = out.path().join("Test Game.gba");
        std::fs::File::create(&member)
            .unwrap()
            .set_len(8 << 40)
            .unwrap();
        let mut plan = place_plan(0);
        plan.desired = Some(out.path().join("Test Game.zip"));
        let req = organize_request(lib.path(), Some(out.path()), false);
        let guards = WriteGuards::never(lib.path().to_path_buf());
        let progress = RecordingProgress::default();
        for (link_mode, status) in [
            (None, FileStatus::Failed),
            (Some(LinkMode::Hard), FileStatus::Ok),
        ] {
            let row = run_place(
                &req,
                &plan,
                &DatUnit::File(archive.clone()),
                std::slice::from_ref(&archive),
                &member,
                false,
                None,
                ArchiveFormat::Zip(ZipFormat::TorrentZip),
                link_mode,
                &guards,
                &progress,
                &progress,
                &CancelToken::new(),
            )
            .await
            .unwrap();
            assert_eq!(row.status, status, "{link_mode:?}: {row:?}");
            let refused = row
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("Not enough free space"));
            assert_eq!(refused, link_mode.is_none(), "{link_mode:?}: {row:?}");
        }
    }

    /// A cancel during the archive check cancels the dry run instead of
    /// planning a repack the check never decided on.
    #[tokio::test]
    async fn a_cancelled_archive_check_plans_nothing() {
        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        let archive = lib.path().join("Test Game.tar");
        write_foreign_archive(&archive, ArchiveFormat::Tar, "Test Game.gba", &gba_bytes());
        let mut plan = place_plan(0);
        plan.desired = Some(out.path().join("Test Game.tar"));
        let progress = RecordingProgress::default();
        let cancel = CancelToken::new();
        cancel.cancel();
        let err = run_place(
            &organize_request(lib.path(), Some(out.path()), true),
            &plan,
            &DatUnit::File(archive.clone()),
            std::slice::from_ref(&archive),
            &archive,
            false,
            None,
            ArchiveFormat::Tar,
            Some(LinkMode::Hard),
            &WriteGuards::never(lib.path().to_path_buf()),
            &progress,
            &progress,
            &cancel,
        )
        .await
        .unwrap_err();
        assert!(is_cancelled_error(&err), "{err:#}");
    }

    /// Writes a one-member 7z, tar or tar.gz with settings the archive
    /// writer never uses (stored 7z data, a tar mtime, fast gzip), so a
    /// repack could never reproduce its bytes.
    fn write_foreign_archive(path: &Path, format: ArchiveFormat, name: &str, data: &[u8]) {
        if format == ArchiveFormat::SevenZ {
            let mut writer = sevenz_rust2::ArchiveWriter::create(path).unwrap();
            writer.set_content_methods(vec![sevenz_rust2::EncoderMethod::COPY.into()]);
            writer
                .push_archive_entry(sevenz_rust2::ArchiveEntry::new_file(name), Some(data))
                .unwrap();
            writer.finish().unwrap();
            return;
        }
        let file = std::fs::File::create(path).unwrap();
        let out: Box<dyn std::io::Write> = if format == ArchiveFormat::TarGz {
            Box::new(flate2::write::GzEncoder::new(
                file,
                flate2::Compression::fast(),
            ))
        } else {
            Box::new(file)
        };
        let mut builder = tar::Builder::new(out);
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o600);
        header.set_mtime(1_700_000_000);
        builder.append_data(&mut header, name, data).unwrap();
        builder.into_inner().unwrap();
    }

    /// An input already in the chosen format, holding only the planned
    /// member, is placed byte-for-byte; a `.tgz` counts as tar.gz.
    #[tokio::test]
    async fn same_format_archive_inputs_are_copied_through() {
        for (format, value, input_name, output_name) in [
            (ArchiveFormat::Tar, "tar", "Test Game.tar", "Test Game.tar"),
            (
                ArchiveFormat::TarGz,
                "tar.gz",
                "Test Game.tar.gz",
                "Test Game.tar.gz",
            ),
            (
                ArchiveFormat::TarGz,
                "tar.gz",
                "Test Game.tgz",
                "Test Game.tar.gz",
            ),
            (ArchiveFormat::SevenZ, "7z", "Test Game.7z", "Test Game.7z"),
        ] {
            let lib = TempDir::new().unwrap();
            let out = TempDir::new().unwrap();
            let archive = lib.path().join(input_name);
            write_foreign_archive(&archive, format, "Test Game.gba", &gba_bytes());
            let input = std::fs::read(&archive).unwrap();

            let mut req = organize_request(lib.path(), Some(out.path()), false);
            req.options.archive_format = Some(value.to_string());
            let response =
                super::super::organize(req, &RecordingProgress::default(), CancelToken::new())
                    .await
                    .unwrap();
            let rows = rows_of(response);
            let row = row_for(&rows, input_name);
            assert_eq!(row.status, FileStatus::Ok, "{input_name}: {:?}", row.detail);
            assert_eq!(row.action, "zip");
            let detail = format!("already {value}");
            assert_eq!(row.detail.as_deref(), Some(detail.as_str()), "{input_name}");
            let output = row.output.clone().unwrap();
            assert_eq!(
                output.file_name().and_then(|name| name.to_str()),
                Some(output_name)
            );
            assert_eq!(std::fs::read(&output).unwrap(), input, "{input_name}");
        }
    }

    /// A same-format input whose member loses its console header is no
    /// copy-through: the output holds the headerless payload under the
    /// headerless extension.
    #[tokio::test]
    async fn a_same_format_input_with_a_stripped_header_is_repacked() {
        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        // The copier header is only detected when the total size is a
        // multiple of 1024 plus 512.
        let mut rom = vec![0u8; 512];
        rom.extend_from_slice(&[0xEEu8; 1024]);
        write_foreign_archive(
            &lib.path().join("Copied Game.7z"),
            ArchiveFormat::SevenZ,
            "Copied Game.smc",
            &rom,
        );

        let mut req = organize_request(lib.path(), Some(out.path()), false);
        req.options.archive_format = Some("7z".to_string());
        req.options.remove_headers = Some(vec!["smc".to_string()]);
        let response =
            super::super::organize(req, &RecordingProgress::default(), CancelToken::new())
                .await
                .unwrap();
        let rows = rows_of(response);
        let row = row_for(&rows, "Copied Game.7z");
        assert_eq!(row.status, FileStatus::Ok, "{:?}", row.detail);
        assert_eq!(row.detail.as_deref(), Some("header stripped: SMC"));
        let output = row.output.clone().unwrap();
        assert_eq!(
            sole_member(&output, ArchiveFormat::SevenZ.kind(), &CancelToken::new()).unwrap(),
            Some(("Copied Game.sfc".to_string(), 1024))
        );
    }

    /// `overwrite-invalid` rewrites an existing zip output whose member CRC no
    /// longer matches the source payload.
    #[tokio::test]
    async fn overwrite_invalid_rewrites_a_stale_zip() {
        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        std::fs::write(lib.path().join("Test Game.gba"), gba_bytes()).unwrap();

        let response = super::super::organize(
            organize_request(lib.path(), Some(out.path()), false),
            &RecordingProgress::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();
        let zip_path = row_for(&rows_of(response), "Test Game.gba")
            .output
            .clone()
            .unwrap();

        // Replace the output with a structured zip of different content.
        let stale = out.path().join("stale.gba");
        std::fs::write(&stale, b"stale payload").unwrap();
        write_torrentzip(
            &ZipMember {
                name: "Test Game.gba".to_string(),
                path: stale,
                reshape: Reshape::default(),
            },
            &zip_path,
            ZipFormat::TorrentZip,
            &crate::util::NoProgress,
            &CancelToken::new(),
        )
        .unwrap();

        let mut req = organize_request(lib.path(), Some(out.path()), false);
        req.options.on_conflict = Some("overwrite-invalid".to_string());
        let response =
            super::super::organize(req, &RecordingProgress::default(), CancelToken::new())
                .await
                .unwrap();
        let rows = rows_of(response);
        let row = row_for(&rows, "Test Game.gba");
        assert_eq!(row.status, FileStatus::Ok, "{:?}", row.detail);

        // The rewritten output's member matches the source payload again.
        let (_, entries) = validate_torrentzip(&zip_path)
            .unwrap()
            .expect("structured zip");
        let expected = crate::util::hash::CRC32.checksum(&gba_bytes());
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].crc, expected);
        assert_eq!(entries[0].size, 0xC0);
    }

    /// `overwrite-invalid` with `move_source` replaces an unrelated file
    /// sitting at the output path with the link, and only then removes the
    /// source: the placement, not the deletion, decides.
    #[cfg(unix)]
    #[tokio::test]
    async fn overwrite_invalid_relinks_an_unrelated_output_and_then_moves() {
        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        let bytes = gba_bytes();
        std::fs::write(lib.path().join("Game.xiso"), &bytes).unwrap();
        // A discovery run names the output path, which is then clobbered
        // with an unrelated file.
        let response = super::super::organize(
            organize_request(lib.path(), Some(out.path()), false),
            &RecordingProgress::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();
        let output = row_for(&rows_of(response), "Game.xiso")
            .output
            .clone()
            .unwrap();
        std::fs::write(&output, b"unrelated").unwrap();

        let mut req = organize_request(lib.path(), Some(out.path()), false);
        req.options.link_mode = Some("hardlink".to_string());
        req.options.move_source = Some(true);
        req.options.on_conflict = Some("overwrite-invalid".to_string());
        let response =
            super::super::organize(req, &RecordingProgress::default(), CancelToken::new())
                .await
                .unwrap();
        let rows = rows_of(response);
        let row = row_for(&rows, "Game.xiso");
        assert_eq!(row.status, FileStatus::Ok, "{:?}", row.detail);
        assert_eq!(row.action, "link");
        let output = row.output.clone().unwrap();
        assert_eq!(
            std::fs::read(&output).unwrap(),
            bytes,
            "the unrelated file must be replaced by the link"
        );
        // The output carries the source's payload while the source itself is
        // gone: the link was placed first, the removal came after.
        assert!(
            !lib.path().join("Game.xiso").exists(),
            "the source moved out once the link took its place"
        );
        assert!(std::fs::read_link(&output).is_err(), "a hardlink is a file");
    }

    /// A plain skip policy keeps both the unrelated output and the source.
    #[cfg(unix)]
    #[tokio::test]
    async fn skip_policy_keeps_the_source_when_the_output_is_unrelated() {
        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        std::fs::write(lib.path().join("Game.xiso"), gba_bytes()).unwrap();
        let response = super::super::organize(
            organize_request(lib.path(), Some(out.path()), false),
            &RecordingProgress::default(),
            CancelToken::new(),
        )
        .await
        .unwrap();
        let output = row_for(&rows_of(response), "Game.xiso")
            .output
            .clone()
            .unwrap();
        std::fs::write(&output, b"unrelated").unwrap();

        let mut req = organize_request(lib.path(), Some(out.path()), false);
        req.options.link_mode = Some("hardlink".to_string());
        req.options.move_source = Some(true);
        req.options.on_conflict = Some("skip".to_string());
        let response =
            super::super::organize(req, &RecordingProgress::default(), CancelToken::new())
                .await
                .unwrap();
        let rows = rows_of(response);
        let row = row_for(&rows, "Game.xiso");
        assert_eq!(row.status, FileStatus::Skipped, "{:?}", row.detail);
        assert_eq!(row.detail.as_deref(), Some("output exists"));
        assert_eq!(std::fs::read(&output).unwrap(), b"unrelated");
        assert!(
            lib.path().join("Game.xiso").exists(),
            "a skip-policy skip keeps the input"
        );
    }

    /// `verify_after` re-verifies a freshly written zip and copy without a
    /// false failure; links write nothing and stay unverified.
    #[cfg(unix)]
    #[tokio::test]
    async fn verify_after_passes_fresh_writes_and_skips_links() {
        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        std::fs::write(lib.path().join("Test Game.gba"), gba_bytes()).unwrap();
        std::fs::write(lib.path().join("Game.xiso"), b"not a real xiso").unwrap();

        let mut req = organize_request(lib.path(), Some(out.path()), false);
        req.options.verify_after = Some(true);
        req.options.link_mode = Some("hardlink".to_string());
        let response =
            super::super::organize(req, &RecordingProgress::default(), CancelToken::new())
                .await
                .unwrap();
        let rows = rows_of(response);
        let zip_row = row_for(&rows, "Test Game.gba");
        assert_eq!(zip_row.status, FileStatus::Ok, "{:?}", zip_row.detail);
        assert_eq!(zip_row.action, "zip");
        assert_eq!(zip_row.detail.as_deref(), None);
        let link_row = row_for(&rows, "Game.xiso");
        assert_eq!(link_row.status, FileStatus::Ok, "{:?}", link_row.detail);
        assert_eq!(link_row.action, "link");
    }

    /// A freshly written output the verify cannot read back fails the row
    /// with the cause: an unverified check must never pass a placement, or
    /// a bad write would release its source.
    #[cfg(unix)]
    #[tokio::test]
    async fn verify_after_fails_an_unreadable_fresh_output() {
        use std::os::unix::fs::PermissionsExt;

        /// Strips read permission from the output the moment the writer's
        /// progress events are relayed back: the writer's own handle keeps
        /// the write working, and the events land before `verify_after`
        /// opens the published file.
        struct Blindfold(PathBuf);
        impl Blindfold {
            fn blind(&self) {
                let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o000));
            }
        }
        impl ProgressReporter for Blindfold {
            fn start(&self, _: u64, _: &str) {
                self.blind();
            }
            fn inc(&self, _: u64) {
                self.blind();
            }
            fn finish(&self) {
                self.blind();
            }
        }

        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        let source = lib.path().join("Test Game.gba");
        std::fs::write(&source, gba_bytes()).unwrap();
        let desired = out.path().join("Test Game.zip");

        let plan = UnitPlan {
            index: 0,
            source: source.clone(),
            source_ext: "gba".to_string(),
            action: Action::Zip,
            tokens: crate::util::template::TemplateTokens::new(None, &source, "zip"),
            input_subdir: PathBuf::new(),
            game: None,
            header: None,
            strip: 0,
            trim: None,
            drop_tail: 0,
            pad: 0,
            pad_fill: 0,
            patch: None,
            desired: Some(desired.clone()),
            decision: Decision::Keep,
            staging_error: None,
            output_error: None,
            match_error: None,
            member: None,
        };
        let mut req = organize_request(lib.path(), Some(out.path()), false);
        req.options.verify_after = Some(true);

        let progress = RecordingProgress::default();
        let guards = WriteGuards::never(out.path().to_path_buf());
        let row = run_place(
            &req,
            &plan,
            &DatUnit::File(source.clone()),
            std::slice::from_ref(&source),
            &source,
            false,
            None,
            ArchiveFormat::Zip(ZipFormat::TorrentZip),
            None,
            &guards,
            &progress,
            &Blindfold(desired.clone()),
            &CancelToken::new(),
        )
        .await
        .unwrap();

        assert_eq!(row.status, FileStatus::Failed, "{row:?}");
        let detail = row.detail.expect("the row names the cause");
        assert!(
            detail.starts_with("verify error: "),
            "the detail names the verify cause: {detail}"
        );
        assert_eq!(row.output.as_deref(), Some(desired.as_path()));
        // The unreadable output stays on disk; releasing the source is the
        // execute loop's job and a failed row never triggers it.
        assert!(desired.exists());
    }

    /// `zip_exclude` demotes the zip to a copy that keeps the source's
    /// extension and raw payload.
    #[tokio::test]
    async fn zip_exclude_places_a_copy_instead_of_a_zip() {
        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        let bytes = gba_bytes();
        std::fs::write(lib.path().join("Test Game.gba"), &bytes).unwrap();

        let mut req = organize_request(lib.path(), Some(out.path()), false);
        req.options.zip_exclude = Some("**/*.zip".to_string());
        let response =
            super::super::organize(req, &RecordingProgress::default(), CancelToken::new())
                .await
                .unwrap();
        let rows = rows_of(response);
        let row = row_for(&rows, "Test Game.gba");
        assert_eq!(row.status, FileStatus::Ok, "{:?}", row.detail);
        assert_eq!(row.action, "copy");
        let output = row.output.clone().unwrap();
        assert_eq!(output.extension().and_then(|e| e.to_str()), Some("gba"));
        assert_eq!(std::fs::read(&output).unwrap(), bytes);
    }

    /// A failed link creation (here, a source that no longer exists)
    /// leaves whatever already sat at the output path completely untouched:
    /// the scratch sibling is cleaned up and the destination is never
    /// cleared before the link is known to succeed.
    #[tokio::test]
    async fn link_output_leaves_the_existing_file_untouched_on_failure() {
        let dir = TempDir::new().unwrap();
        let missing_source = dir.path().join("does-not-exist.rom");
        let output = dir.path().join("game.rom");
        std::fs::write(&output, b"existing output").unwrap();

        let err = link_output(&missing_source, &output, LinkMode::Hard)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("hard linking output"), "{err}");
        assert_eq!(std::fs::read(&output).unwrap(), b"existing output");
        // No scratch sibling leaks into the output directory.
        let entries: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsString::from("game.rom")]);
    }

    /// `relative_target` absolutizes both paths first: a link dir spelled
    /// relative to the working directory shares no literal prefix with an
    /// absolute target, and stripping without absolutizing would emit a
    /// nonsense `../..` chain to the filesystem root.
    #[test]
    fn relative_target_absolutizes_both_paths_first() {
        let cwd = std::env::current_dir().unwrap();
        let target = cwd.join("lib").join("Game.gba");
        let relative = relative_target(&target, Path::new("out/sub/link"));
        assert_eq!(relative, PathBuf::from("../../lib/Game.gba"));
    }

    /// The `..` chain starts at the link directory's canonical form, so a
    /// link reached through a symlinked output dir still resolves to the
    /// target.
    #[cfg(unix)]
    #[test]
    fn relative_target_resolves_behind_a_symlinked_output_dir() {
        let lib = TempDir::new().unwrap();
        let real_out = TempDir::new().unwrap();
        let target = lib.path().join("Game.gba");
        std::fs::write(&target, gba_bytes()).unwrap();
        std::fs::create_dir_all(real_out.path().join("sub")).unwrap();
        let out_link = lib.path().join("out");
        std::os::unix::fs::symlink(real_out.path(), &out_link).unwrap();

        let relative = relative_target(&target, &out_link.join("sub").join("Game.gba"));
        assert!(relative.is_relative(), "the chain stays relative");
        // The link's parent resolves to the real output dir, so joining the
        // chain onto it must land on the target.
        let base = std::fs::canonicalize(out_link.join("sub")).unwrap();
        assert_eq!(
            std::fs::canonicalize(base.join(&relative)).unwrap(),
            std::fs::canonicalize(&target).unwrap()
        );
    }

    /// Paths on different drives share no prefix at all: no `..` chain can
    /// cross a drive boundary, so the link keeps the absolute target.
    #[cfg(windows)]
    #[test]
    fn relative_target_falls_back_to_absolute_across_drives() {
        let relative = relative_target(Path::new(r"D:\lib\Game.gba"), Path::new(r"C:\out\link"));
        assert_eq!(relative, PathBuf::from(r"D:\lib\Game.gba"));
    }

    /// An existing link dir canonicalizes to a verbatim (`\\?\C:\...`)
    /// path on Windows while the target keeps its plain spelling: both
    /// sides share the drive, so the link is still relative rather than
    /// falling back to the absolute target.
    #[cfg(windows)]
    #[test]
    fn relative_target_stays_relative_for_an_existing_same_drive_link_dir() {
        let dir = TempDir::new().unwrap();
        let root = without_verbatim_prefix(std::fs::canonicalize(dir.path()).unwrap());
        std::fs::create_dir_all(root.join("out")).unwrap();
        let relative = relative_target(
            &root.join("lib").join("Game.gba"),
            &root.join("out").join("link"),
        );
        assert_eq!(relative, Path::new("..").join("lib").join("Game.gba"));
    }

    /// A patched plan never passes its input zip through byte-for-byte: the
    /// patched ROM is a different artifact than the archived source. Neither
    /// does a plan that only drops a restore footer.
    #[tokio::test]
    async fn torrentzip_passthrough_rejects_changed_payloads() {
        let lib = TempDir::new().unwrap();
        let scratch = TempDir::new().unwrap();
        let raw = scratch.path().join("Test Game.gba");
        std::fs::write(&raw, gba_bytes()).unwrap();
        let zip_path = lib.path().join("Test Game.zip");
        write_torrentzip(
            &ZipMember {
                name: "Test Game.gba".to_string(),
                path: raw.clone(),
                reshape: Reshape::default(),
            },
            &zip_path,
            ZipFormat::TorrentZip,
            &crate::util::NoProgress,
            &CancelToken::new(),
        )
        .unwrap();

        let desired = lib.path().join("Test Game.zip");
        let mut unpatched = place_plan(0);
        unpatched.patch = None;
        assert!(
            archive_passthrough(
                &unpatched,
                ArchiveFormat::Zip(ZipFormat::TorrentZip),
                &zip_path,
                &desired,
                &CancelToken::new()
            )
            .await
        );

        let mut patched = place_plan(0);
        patched.patch = Some(zip_path.clone());
        let mut footered = place_plan(0);
        footered.drop_tail = 12;
        for plan in [patched, footered] {
            assert!(
                !archive_passthrough(
                    &plan,
                    ArchiveFormat::Zip(ZipFormat::TorrentZip),
                    &zip_path,
                    &desired,
                    &CancelToken::new()
                )
                .await
            );
        }
    }

    /// A padded placement writes exactly the padding bytes the plan names:
    /// 0xFF filler lands as 0xFF in a copy, in the zip member, and in the
    /// payload `verify_after` checks.
    #[tokio::test]
    async fn padded_placements_write_the_planned_fill_byte() {
        let lib = TempDir::new().unwrap();
        let source = lib.path().join("Test Game.gba");
        std::fs::write(&source, gba_bytes()).unwrap();

        // A copy: the tail is 0xFF and verify_after passes against it.
        let out = TempDir::new().unwrap();
        let desired = out.path().join("Test Game.gba");
        let mut plan = place_plan(0);
        plan.action = Action::Copy;
        plan.pad = 16;
        plan.pad_fill = 0xFF;
        plan.desired = Some(desired.clone());
        let mut req = organize_request(lib.path(), Some(out.path()), false);
        req.options.verify_after = Some(true);
        let progress = RecordingProgress::default();
        let guards = WriteGuards::never(out.path().to_path_buf());
        let row = run_place(
            &req,
            &plan,
            &DatUnit::File(source.clone()),
            std::slice::from_ref(&source),
            &source,
            false,
            None,
            ArchiveFormat::Zip(ZipFormat::TorrentZip),
            None,
            &guards,
            &progress,
            &progress,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(row.status, FileStatus::Ok, "{row:?}");
        assert_eq!(row.verify, Some(VerifyVerdict::Verified));
        let written = std::fs::read(&desired).unwrap();
        assert_eq!(written.len(), gba_bytes().len() + 16);
        assert!(
            written[gba_bytes().len()..]
                .iter()
                .all(|byte| *byte == 0xFF)
        );

        // A zip member carries the same padded payload, and the archive
        // verifies against it.
        let out = TempDir::new().unwrap();
        let desired = out.path().join("Test Game.zip");
        let mut plan = place_plan(0);
        plan.pad = 16;
        plan.pad_fill = 0xFF;
        plan.desired = Some(desired.clone());
        let mut req = organize_request(lib.path(), Some(out.path()), false);
        req.options.verify_after = Some(true);
        let progress = RecordingProgress::default();
        let guards = WriteGuards::never(out.path().to_path_buf());
        let row = run_place(
            &req,
            &plan,
            &DatUnit::File(source.clone()),
            std::slice::from_ref(&source),
            &source,
            false,
            None,
            ArchiveFormat::Zip(ZipFormat::TorrentZip),
            None,
            &guards,
            &progress,
            &progress,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(row.status, FileStatus::Ok, "{row:?}");
        assert_eq!(row.verify, Some(VerifyVerdict::Verified));
        let mut archive = zip::ZipArchive::new(std::fs::File::open(&desired).unwrap()).unwrap();
        let mut member = archive.by_name("Test Game.gba").unwrap();
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut member, &mut bytes).unwrap();
        assert_eq!(bytes.len(), gba_bytes().len() + 16);
        assert!(bytes[gba_bytes().len()..].iter().all(|byte| *byte == 0xFF));
    }

    /// `trim_add_padding` restores a DS ROM without a footer to its chip size
    /// and a ROM with a footer to its exact original, whichever way it is
    /// placed.
    #[tokio::test]
    async fn trimmed_roms_are_restored_in_every_placement() {
        use crate::trim::test_fixtures::{ds_rom, gba_rom};

        let lib = TempDir::new().unwrap();
        // A 4 MiB chip trimmed to under 2 MiB.
        let ds = ds_rom(4 << 20, 1_500_000, 0xFF, 0x1000, 5);
        std::fs::write(lib.path().join("Chip.nds"), &ds[..1_500_000]).unwrap();
        // Neither the size nor the fill of this one could be guessed.
        let gba = gba_rom(5000, 3000, 0x00);
        let scratch = TempDir::new().unwrap();
        let original = scratch.path().join("Footer.gba");
        std::fs::write(&original, &gba).unwrap();
        crate::trim::trim_rom(
            &crate::util::NoProgress,
            original,
            lib.path().join("Footer.gba"),
            false,
            CancelToken::new(),
        )
        .await
        .unwrap();

        for (archive_format, zip_exclude, action) in [
            (None, None, "zip"),
            (Some("7z"), None, "zip"),
            (Some("tar"), None, "zip"),
            (None, Some("**/*.zip"), "copy"),
        ] {
            let out = TempDir::new().unwrap();
            let mut req = organize_request(lib.path(), Some(out.path()), false);
            req.options.trim_add_padding = Some(true);
            req.options.verify_after = Some(true);
            req.options.archive_format = archive_format.map(str::to_string);
            req.options.zip_exclude = zip_exclude.map(str::to_string);
            let response =
                super::super::organize(req, &RecordingProgress::default(), CancelToken::new())
                    .await
                    .unwrap();
            let rows = rows_of(response);
            for (name, expected) in [("Chip.nds", &ds), ("Footer.gba", &gba)] {
                let row = row_for(&rows, name);
                assert_eq!(row.status, FileStatus::Ok, "{row:?}");
                assert_eq!(row.action, action);
                assert_eq!(row.verify, Some(VerifyVerdict::Verified));
                let output = crate::util::resolve_input(
                    row.output.as_deref().unwrap(),
                    crate::trim::TRIM_EXTS,
                    &CancelToken::new(),
                )
                .unwrap();
                let written = std::fs::read(output.path()).unwrap();
                assert!(written == *expected, "{name} {archive_format:?} {action}");
            }
        }
    }

    /// Without `trim_add_padding` a trimmed ROM keeps its bytes.
    #[tokio::test]
    async fn a_trimmed_rom_is_placed_as_it_is_without_the_option() {
        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        let rom = crate::trim::test_fixtures::ds_rom(5000, 5000, 0xFF, 0x1000, 5);
        std::fs::write(lib.path().join("Chip.nds"), &rom).unwrap();

        let mut req = organize_request(lib.path(), Some(out.path()), false);
        req.options.no_compress = Some(true);
        let response =
            super::super::organize(req, &RecordingProgress::default(), CancelToken::new())
                .await
                .unwrap();
        let rows = rows_of(response);
        let row = row_for(&rows, "Chip.nds");
        assert_eq!(row.status, FileStatus::Ok, "{row:?}");
        assert_eq!(std::fs::read(row.output.as_ref().unwrap()).unwrap(), rom);
    }

    /// With `trim_add_padding`, a footer that asks for more than a cartridge
    /// holds and a ROM that ends before its header's data change nothing.
    #[tokio::test]
    async fn a_rom_that_cannot_be_restored_is_placed_as_it_is() {
        use crate::trim::test_fixtures::{ds_rom, footered, gba_rom};

        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        let roms = [
            (
                "Huge.gba",
                footered(&gba_rom(1000, 1000, 0xFF), 0xFF, 512 << 20),
            ),
            ("Short.nds", ds_rom(5000, 5000, 0xFF, 6000, 5)),
        ];
        for (name, rom) in &roms {
            std::fs::write(lib.path().join(name), rom).unwrap();
        }

        let mut req = organize_request(lib.path(), Some(out.path()), false);
        req.options.trim_add_padding = Some(true);
        req.options.no_compress = Some(true);
        let response =
            super::super::organize(req, &RecordingProgress::default(), CancelToken::new())
                .await
                .unwrap();
        let rows = rows_of(response);
        for (name, rom) in &roms {
            let row = row_for(&rows, name);
            assert_eq!(row.status, FileStatus::Ok, "{row:?}");
            let written = std::fs::read(row.output.as_ref().unwrap()).unwrap();
            assert!(written == *rom, "{name}");
        }
    }

    /// A restore that only drops a footer still rewrites the ROM, so the
    /// source is neither linked nor moved as it is.
    #[tokio::test]
    async fn dropping_only_a_footer_writes_a_copy() {
        use crate::trim::test_fixtures::{footered, gba_rom};

        let rom = gba_rom(5000, 5000, 0xFF);
        let with_footer = footered(&rom, 0xFF, 0);
        for (link_mode, move_source, action) in
            [(Some("hardlink"), None, "copy"), (None, Some(true), "move")]
        {
            let lib = TempDir::new().unwrap();
            let out = TempDir::new().unwrap();
            let source = lib.path().join("Full.gba");
            std::fs::write(&source, &with_footer).unwrap();

            let mut req = organize_request(lib.path(), Some(out.path()), false);
            req.options.trim_add_padding = Some(true);
            req.options.no_compress = Some(true);
            req.options.link_mode = link_mode.map(str::to_string);
            req.options.move_source = move_source;
            let response =
                super::super::organize(req, &RecordingProgress::default(), CancelToken::new())
                    .await
                    .unwrap();
            let rows = rows_of(response);
            let row = row_for(&rows, "Full.gba");
            assert_eq!(row.status, FileStatus::Ok, "{row:?}");
            assert_eq!(row.action, action);
            assert!(std::fs::read(row.output.as_ref().unwrap()).unwrap() == rom);
            if move_source.is_some() {
                assert!(!source.exists());
            } else {
                assert!(std::fs::read(&source).unwrap() == with_footer);
            }
        }
    }

    /// A trimmed ROM that its full original replaced after the scan fails
    /// instead of losing the bytes the footer took up.
    #[tokio::test]
    async fn a_rom_replaced_since_the_scan_is_not_restored() {
        use crate::trim::test_fixtures::{footered, gba_rom};

        let lib = TempDir::new().unwrap();
        let out = TempDir::new().unwrap();
        let source = lib.path().join("Test Game.gba");
        let desired = out.path().join("Test Game.gba");
        let original = gba_rom(8000, 5000, 0xFF);
        let trimmed = footered(&original[..5000], 0xFF, 3000);

        let mut plan = place_plan(0);
        plan.action = Action::Copy;
        plan.trim = crate::trim::detect_restore(&mut std::io::Cursor::new(&trimmed)).unwrap();
        plan.drop_tail = 12;
        plan.pad = 3000;
        plan.pad_fill = 0xFF;
        plan.desired = Some(desired.clone());
        let req = organize_request(lib.path(), Some(out.path()), false);
        let progress = RecordingProgress::default();
        let guards = WriteGuards::never(out.path().to_path_buf());
        for (on_disk, status) in [(&original, FileStatus::Failed), (&trimmed, FileStatus::Ok)] {
            std::fs::write(&source, on_disk).unwrap();
            let row = run_place(
                &req,
                &plan,
                &DatUnit::File(source.clone()),
                std::slice::from_ref(&source),
                &source,
                false,
                None,
                ArchiveFormat::Zip(ZipFormat::TorrentZip),
                None,
                &guards,
                &progress,
                &progress,
                &CancelToken::new(),
            )
            .await
            .unwrap();
            assert_eq!(row.status, status, "{row:?}");
            assert_eq!(desired.exists(), status == FileStatus::Ok);
        }
        assert!(std::fs::read(&desired).unwrap() == original);
    }

    /// A minimal zip-action plan for a plain `.gba` source.
    fn place_plan(index: usize) -> UnitPlan {
        UnitPlan {
            index,
            source: PathBuf::from("Test Game.gba"),
            source_ext: "gba".to_string(),
            action: Action::Zip,
            tokens: crate::util::TemplateTokens::new(None, Path::new("Test Game.gba"), "zip"),
            input_subdir: PathBuf::new(),
            game: None,
            header: None,
            strip: 0,
            trim: None,
            drop_tail: 0,
            pad: 0,
            pad_fill: 0,
            patch: None,
            desired: None,
            decision: Decision::Keep,
            staging_error: None,
            output_error: None,
            match_error: None,
            member: None,
        }
    }
    /// A dry run under overwrite-invalid previews the refusal the real run
    /// makes for a path this run already wrote (a brand-new path, so the
    /// dry run's own decision is `New`): the row fails with the guard's
    /// reason instead of planning a second write.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_dry_run_placement_refuses_a_path_this_run_already_wrote() {
        let lib = TempDir::new().unwrap();
        let source = lib.path().join("Test Game.gba");
        std::fs::write(&source, gba_bytes()).unwrap();
        let out = TempDir::new().unwrap();
        std::fs::create_dir_all(out.path().join("real")).unwrap();
        std::os::unix::fs::symlink(out.path().join("real"), out.path().join("link")).unwrap();

        let mut plan = place_plan(0);
        plan.desired = Some(out.path().join("link").join("Test Game.zip"));
        let mut req = organize_request(lib.path(), Some(out.path()), true);
        req.options.on_conflict = Some("overwrite-invalid".to_string());
        let mut guards = WriteGuards::never(lib.path().to_path_buf());
        guards.policy = ConflictPolicy::OverwriteInvalid;
        guards.realized(&out.path().join("real").join("Test Game.zip"));
        let progress = RecordingProgress::default();
        let row = run_place(
            &req,
            &plan,
            &DatUnit::File(source.clone()),
            std::slice::from_ref(&source),
            &source,
            false,
            None,
            ArchiveFormat::Zip(ZipFormat::TorrentZip),
            None,
            &guards,
            &progress,
            &progress,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(row.status, FileStatus::Failed, "{row:?}");
        assert!(
            row.detail
                .as_deref()
                .is_some_and(|detail| detail.contains("this run already wrote it")),
            "{row:?}"
        );
    }
}
