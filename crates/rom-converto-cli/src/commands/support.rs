//! Helpers shared by the per-family command runners: output-path derivation,
//! single-file summaries and reports, dry-run planning, and artwork export.

use crate::batch::hash_cached;
use crate::util::{IndicatifProgress, TotalProgress, ensure_input_exists, ok_str};
use crate::{config, info_print};
use anyhow::{Context, Result};
use rom_converto_lib::disc::chd::{ChdCodec, DiscMode};
use rom_converto_lib::info::{ChdInfo, CsoInfo, DiscContent, InfoResult};
use rom_converto_lib::nintendo::disc::legacy::{
    LegacyFormat, detect_legacy_format, ensure_format_allowed_for,
};
use rom_converto_lib::nintendo::disc::rvz::RvzCompressOptions;
use rom_converto_lib::util::{
    CancelToken, Cancelled, FileDigests, HashAlgo, ResolvedInput, Tally, hash_file,
};
use serde::ser::{SerializeSeq, Serializer};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

// Union of image extensions the per-console `info` commands recognize, used
// to pick the first inspectable member when one is handed an archive.
pub(crate) const ALL_IMAGE_EXTS: &[&str] = &[
    "iso", "gcm", "wbfs", "rvz", "gcz", "wia", "nkit", "chd", "cso", "zso", "dax", "cue", "gdi",
    "cia", "3ds", "cci", "cxi", "3dsx", "zcia", "zcci", "zcxi", "z3dsx", "bcia", "bcci", "bcxi",
    "nsp", "xci", "nca", "nsz", "xcz", "ncz", "dnsp", "dxci", "nup", "nx", "wud", "wux", "xiso",
    "zar", "x1z",
];

pub(crate) fn hash_single(
    progress: &dyn rom_converto_lib::util::ProgressReporter,
    display: &Path,
    source: &Path,
    algos: &[HashAlgo],
    report: Option<&Path>,
    cache: Option<&rom_converto_lib::util::HashCache>,
    cancel: &CancelToken,
) -> Result<()> {
    use rom_converto_lib::util::{
        FileStatus, HashReportRecord, ReportFormat, ReportTotals, write_hash_report,
    };

    let started = Instant::now();
    let mut tally = Tally::new();
    let result = match cache {
        Some(cache) => hash_cached(source, algos, progress, cache, cancel),
        None => hash_file(source, algos, progress, cancel),
    };
    let elapsed_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;

    let (record, outcome) = match result {
        Ok(d) => {
            print_hash_row(display, &d, algos);
            tally.record_ok(d.size_bytes, 0, started.elapsed());
            let record = HashReportRecord {
                path: display.display().to_string(),
                crc32: d.crc32.clone(),
                sha1: d.sha1.clone(),
                md5: d.md5.clone(),
                sha256: d.sha256.clone(),
                size_bytes: d.size_bytes,
                status: FileStatus::Ok,
                elapsed_ms,
                error: None,
            };
            (record, Ok(d.size_bytes))
        }
        Err(e) => {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            log::warn!("Failed to hash {}: {e}", display.display());
            tally.record_failed();
            let record = HashReportRecord {
                path: display.display().to_string(),
                crc32: None,
                sha1: None,
                md5: None,
                sha256: None,
                size_bytes: 0,
                status: FileStatus::Failed,
                elapsed_ms,
                error: Some(e.to_string()),
            };
            (record, Err(e))
        }
    };

    if let Some(path) = report {
        let totals = ReportTotals {
            total_files: 1,
            ok: outcome.is_ok() as usize,
            failed: outcome.is_err() as usize,
            total_input_bytes: *outcome.as_ref().unwrap_or(&0),
            elapsed_ms,
            ..ReportTotals::default()
        };
        write_hash_report(
            path,
            &[record],
            &totals,
            ReportFormat::from_path(path),
            &CancelToken::new(),
        )?;
    }

    match outcome {
        Ok(_) => {
            log_count_summary(tally.count(), tally);
            Ok(())
        }
        Err(_) => anyhow::bail!("failed to hash {}", display.display()),
    }
}

pub(crate) fn log_count_summary(count: usize, tally: Tally) {
    log::info!("{}", Tally::count_summary(count, tally.elapsed()));
}

/// Resolves a read input off the async runtime: staging an archive member
/// lists and reads the whole container.
pub(crate) async fn resolve_input_off_runtime(
    path: PathBuf,
    exts: &'static [&'static str],
    cancel: &CancelToken,
) -> Result<ResolvedInput> {
    let cancel = cancel.clone();
    tokio::task::spawn_blocking(move || rom_converto_lib::util::resolve_input(&path, exts, &cancel))
        .await?
}

pub(crate) fn print_hash_row(path: &Path, d: &FileDigests, algos: &[HashAlgo]) {
    let cells: Vec<String> = algos
        .iter()
        .map(|a| format!("{}={}", a.label(), d.value(*a).unwrap_or("")))
        .collect();
    log::info!("{}  {}", path.display(), cells.join("  "));
}

/// Reject a legacy container the verify console gate does not accept, pointing
/// at `rvl verify`. A non-legacy input passes through to the normal magic check.
pub(crate) fn verify_gate(input: &Path, allowed: &[LegacyFormat]) -> Result<()> {
    if let Some(fmt) = detect_legacy_format(input)? {
        ensure_format_allowed_for(fmt, allowed, "rvl verify")?;
    }
    Ok(())
}

/// Resolve the compression knobs migrate exposes with the compress precedence:
/// flag over preset/config over built-in default.
pub(crate) fn resolve_migrate_opts(
    level: Option<i32>,
    chunk_size: Option<u32>,
    eff: &rom_converto_lib::config::DiscDefaults,
) -> RvzCompressOptions {
    RvzCompressOptions {
        compression_level: level
            .or(eff.level)
            .unwrap_or(RvzCompressOptions::default().compression_level),
        chunk_size: chunk_size
            .or(eff.chunk_size)
            .unwrap_or(RvzCompressOptions::default().chunk_size),
        ..RvzCompressOptions::default()
    }
}

/// Best-effort media label for a CHD dry-run plan line. ISO inputs read a
/// header to predict the disc kind; a cue implies a CD and a gdi a GD-ROM
/// with no header probe.
pub(crate) fn chd_media_label(input: &Path) -> Option<String> {
    let ext = input
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("cue") => Some("CD".to_string()),
        Some("gdi") => Some("GD-ROM".to_string()),
        Some("avi") => Some("LaserDisc".to_string()),
        Some("iso") => rom_converto_lib::util::iso9660::detect_disc_kind(input)
            .ok()
            .map(|k| k.label().to_string()),
        _ => None,
    }
}

/// Resolves whether `chd compress`'s DVD-codec tip applies to a single input:
/// an explicit --dvd/--cd flag settles it outright, otherwise falls back to
/// the same best-effort probe the dry-run plan line uses.
pub(crate) fn resolved_dvd_mode(mode: Option<DiscMode>, input: &Path) -> bool {
    match mode {
        Some(DiscMode::Dvd) => true,
        Some(DiscMode::Cd) | Some(DiscMode::Ld) => false,
        None => chd_media_label(input).as_deref() == Some("DVD"),
    }
}

/// Emits the zstd-for-DVD codec tip once per run, when the resolved CHD
/// flavor is DVD and the user did not pass an explicit --codecs list.
pub(crate) fn maybe_log_dvd_codec_tip(dvd: bool, codecs_set: bool) {
    if dvd && !codecs_set {
        log::info!(
            "tip: zstd usually compresses DVD images better than the default codecs; \
             enable it with --codecs zstd,lzma,zlib,flac (note: some emulators' older \
             libchdr builds (e.g. AetherSX2/NetherSX2) reject zstd CHDs)"
        );
    }
}

/// Resolves the codec list to hand `ChdOptions`: an explicit CLI value wins,
/// otherwise the preset/config codec names are parsed, otherwise `None`
/// (letting the lib apply its per-mode default, which follows the reference
/// implementation).
pub(crate) fn resolve_chd_codecs(
    cli: Option<Vec<ChdCodec>>,
    preset: &Option<Vec<String>>,
) -> Result<Option<Vec<ChdCodec>>> {
    if let Some(codecs) = cli {
        return Ok(Some(codecs));
    }
    preset
        .as_ref()
        .map(|names| {
            names
                .iter()
                .map(|name| name.parse::<ChdCodec>().map_err(anyhow::Error::from))
                .collect::<Result<Vec<_>>>()
        })
        .transpose()
}

pub(crate) struct DispatchCtx<'a> {
    pub(crate) progress: IndicatifProgress,
    pub(crate) total_progress: TotalProgress,
    pub(crate) effective: &'a config::Effective,
    /// `--config` and `--preset`, forwarded verbatim so the runner resolves
    /// the same config file the CLI did instead of re-searching the default
    /// locations.
    pub(crate) config: Option<std::path::PathBuf>,
    pub(crate) preset: Option<String>,
    pub(crate) dry_run: bool,
    pub(crate) skip_space_check: bool,
    pub(crate) cancel: rom_converto_lib::util::CancelToken,
    pub(crate) cache: &'a std::sync::Arc<rom_converto_lib::util::HashCache>,
}

/// A recursive run needs a directory; a single run just needs the input to
/// exist.
pub(crate) fn require_input(input: &Path, recursive: bool) -> Result<()> {
    if recursive {
        require_dir(input)
    } else {
        ensure_input_exists(input)
    }
}

/// The runner's `mode` option value for a resolved disc mode.
pub(crate) fn disc_mode_name(mode: DiscMode) -> &'static str {
    match mode {
        DiscMode::Cd => "cd",
        DiscMode::Dvd => "dvd",
        DiscMode::Ld => "ld",
    }
}

pub(crate) fn require_dir(input: &std::path::Path) -> Result<()> {
    if !input.is_dir() {
        anyhow::bail!("expected a directory: {}", input.display());
    }
    Ok(())
}

/// Unwraps a per-console `info` subcommand's INPUT; these subcommands don't
/// support `--paths-file`, so INPUT is always required.
pub(crate) fn require_info_input(input: &Option<std::path::PathBuf>) -> Result<&Path> {
    input
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("INPUT is required"))
}

/// Reads one input path per line from `path`; blank lines and `#` comments
/// are skipped.
pub(crate) fn read_info_paths_file(path: &Path) -> Result<Vec<std::path::PathBuf>> {
    let content = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read paths file: {}", path.display()))?;
    Ok(content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(std::path::PathBuf::from)
        .collect())
}

/// Recursively collects what `info --batch` reads under `dir`, sorted for a
/// deterministic batch order: every file whose lowercase extension is in
/// [`rom_converto_lib::info::SUPPORTED_INFO_EXTENSIONS`] and every archive
/// holding such a member, plus each title folder
/// [`rom_converto_lib::info::detect_dir`] recognizes, each Switch firmware
/// folder holding none of those files and each firmware zip as one entry.
/// The walk never descends into a title or firmware folder and never
/// follows a link.
pub(crate) fn collect_info_batch_files(
    dir: &Path,
    cancel: &CancelToken,
) -> Result<Vec<std::path::PathBuf>> {
    use rom_converto_lib::info::detect_dir;
    use rom_converto_lib::nintendo::nx::{is_firmware_dir, is_firmware_zip};
    use rom_converto_lib::util::fs::is_os_junk_dir;

    // One level at a time, so a folder read as a whole is never walked.
    let scan = rom_converto_lib::util::InputScan {
        exts: rom_converto_lib::info::SUPPORTED_INFO_EXTENSIONS,
        member_exts: None,
        max_depth: Some(1),
        skip_unpacked_twins: false,
    };
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let files = rom_converto_lib::util::collect_inputs(&current, &scan, cancel)?;
        let listed: std::collections::HashSet<&Path> = files.iter().map(PathBuf::as_path).collect();
        let mut found = Vec::new();
        for entry in std::fs::read_dir(&current)? {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            let entry = entry?;
            let path = entry.path();
            // `file_type` does not follow links, so a linked folder is no dir.
            let kind = entry.file_type()?;
            if kind.is_dir() {
                if entry.file_name().to_str().is_some_and(is_os_junk_dir) {
                    continue;
                }
                // A folder of games beside a stray NCA is walked, not read as firmware.
                let firmware = || -> Result<bool> {
                    Ok(is_firmware_dir(&path)
                        && rom_converto_lib::util::collect_inputs(&path, &scan, cancel)?.is_empty())
                };
                if detect_dir(&path).is_some() || firmware()? {
                    found.push(path);
                } else {
                    stack.push(path);
                }
            } else if kind.is_file() && !listed.contains(path.as_path()) && is_firmware_zip(&path) {
                found.push(path);
            }
        }
        out.extend(files);
        out.extend(found);
    }
    out.sort();
    Ok(out)
}

/// One result row of a batch `info` run, serialized as either
/// `{"path","ok":true,"info"}` or `{"path","ok":false,"error"}`.
#[derive(serde::Serialize)]
pub(crate) struct InfoBatchEntry {
    path: String,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    info: Option<rom_converto_lib::info::InfoOutput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// Reads one `info` input, with the archive member it was read from.
pub(crate) fn info_for_batch_entry(
    path: &Path,
    opts: &rom_converto_lib::info::InfoOptions,
    save_icon: Option<&Path>,
    cancel: &CancelToken,
) -> Result<(
    rom_converto_lib::info::InfoResult,
    Option<rom_converto_lib::info::ArchiveMemberInfo>,
)> {
    let (info, member) = rom_converto_lib::info::read_input_info_with_member(path, opts, cancel)?;
    if let Some(dir) = save_icon {
        save_info_icon(&info, dir)?;
    }
    Ok((info, member))
}

/// Runs `info` over every path, printing a single JSON array with `--json`
/// or a separated pretty section per file otherwise. Per-file failures are
/// reported inline and never affect the process exit code. Cancellation
/// between entries stops the batch (in `--json` mode the array is left
/// unclosed, so a cut-short run never parses as a complete one) and returns
/// [`Cancelled`], so the process exits with the cancelled code.
pub(crate) fn run_info_batch(
    paths: &[std::path::PathBuf],
    opts: &rom_converto_lib::info::InfoOptions,
    json: bool,
    save_icon: Option<&Path>,
    cancel: &CancelToken,
) -> Result<()> {
    if json {
        // Rows are written as they are read, so a large batch holds one
        // file's artwork in memory at a time.
        let mut out = serde_json::Serializer::pretty(std::io::stdout());
        let mut rows = out.serialize_seq(None)?;
        for path in paths {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            let path_str = path.display().to_string();
            let entry = match info_for_batch_entry(path, opts, save_icon, cancel) {
                Err(_) if cancel.is_cancelled() => return Err(Cancelled.into()),
                Ok((info, member)) => InfoBatchEntry {
                    path: path_str,
                    ok: true,
                    info: Some(rom_converto_lib::info::InfoOutput {
                        archive_member: member.map(Box::new),
                        ..info.into()
                    }),
                    error: None,
                },
                Err(e) => InfoBatchEntry {
                    path: path_str,
                    ok: false,
                    info: None,
                    error: Some(e.to_string()),
                },
            };
            rows.serialize_element(&entry)?;
        }
        rows.end()?;
        writeln!(out.into_inner())?;
    } else {
        for path in paths {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            println!("==> {}", path.display());
            match info_for_batch_entry(path, opts, save_icon, cancel) {
                Err(_) if cancel.is_cancelled() => return Err(Cancelled.into()),
                Ok((info, member)) => {
                    if let Err(e) = info_print::print_input(&info, member.as_ref(), false) {
                        log::warn!("{}: {}", path.display(), e);
                    }
                }
                Err(e) => log::warn!("{}: {}", path.display(), e),
            }
        }
    }
    Ok(())
}

/// The partition-table hash line. `None` means the table was not read: the
/// container declares no partitions, or an earlier stored hash already
/// failed.
fn part_hash_line(part_hash_ok: Option<bool>, n_part: u32) -> String {
    match part_hash_ok {
        Some(v) => format!("RVZ partition table hash: {}", ok_str(v)),
        None if n_part == 0 => "RVZ partition table hash: n/a (no partitions)".to_string(),
        None => "RVZ partition table hash: not checked".to_string(),
    }
}

pub(crate) fn print_rvz_structure(
    s: Option<&rom_converto_lib::nintendo::disc::rvz::RvzStructuralVerify>,
) {
    let Some(s) = s else {
        return;
    };
    log::info!("RVZ file header hash: {}", ok_str(s.file_head_hash_ok));
    log::info!("RVZ disc struct hash: {}", ok_str(s.disc_hash_ok));
    log::info!("{}", part_hash_line(s.part_hash_ok, s.n_part));
}

pub(crate) fn save_dol_banner(info: &rom_converto_lib::info::DolInfo, dir: &Path) -> Result<()> {
    let Some(img) = &info.banner_image else {
        log::warn!("No GameCube banner decoded; nothing to save");
        return Ok(());
    };
    save_png(&img.png_bytes, &info.game_id, "gamecube-banner", dir)
}

/// Writes the icon of the result's display block, named like the
/// per-console `--save-icon` savers name it.
pub(crate) fn save_info_icon(info: &InfoResult, dir: &Path) -> Result<()> {
    let Some((id, fallback_stem)) = icon_file_name(info) else {
        anyhow::bail!("--save-icon is not supported for this format: no embedded artwork")
    };
    let Some(img) = info.display().icon else {
        log::warn!("No icon decoded; nothing to save");
        return Ok(());
    };
    save_png(&img.png_bytes, &id, fallback_stem, dir)
}

/// The id and fallback stem an icon is saved under, `None` for formats
/// that carry no artwork.
fn icon_file_name(info: &InfoResult) -> Option<(String, &'static str)> {
    let name = match info {
        InfoResult::Ctr(i) => (i.title_id.clone(), "ctr-icon"),
        InfoResult::Dol(i) => (i.game_id.clone(), "gamecube-banner"),
        InfoResult::Rvl(i) => (i.game_id.clone(), "wii-banner"),
        InfoResult::Wad(i) => (i.title_id.clone(), "wii-icon"),
        InfoResult::Wup(i) => (i.title_id_hex.clone(), "wup-icon"),
        InfoResult::Nx(i) => (
            i.full
                .as_ref()
                .map(|full| format!("{:016X}", full.application_title_id))
                .unwrap_or_default(),
            "nx-icon",
        ),
        InfoResult::Nup(i) => (
            i.packages
                .iter()
                .find_map(|p| p.program_id.as_deref().or(p.addon_id.as_deref()))
                .unwrap_or_default()
                .to_string(),
            "nup-icon",
        ),
        InfoResult::Nxar(i) => (
            i.apps.first().map(|a| a.id.clone()).unwrap_or_default(),
            "nx-icon",
        ),
        InfoResult::NxRaw(i) => (
            i.packages
                .iter()
                .find_map(|p| p.program_id.as_deref().or(p.addon_id.as_deref()))
                .unwrap_or_default()
                .to_string(),
            "nx-icon",
        ),
        InfoResult::Xbox(i) => xbox_icon_name(i.xbe.as_ref(), i.xex.as_ref()),
        InfoResult::Xenon(i) => xbox_icon_name(i.xbe.as_ref(), i.xex.as_ref()),
        InfoResult::XboxFolder(i) => xbox_icon_name(i.xbe.as_ref(), i.xex.as_ref()),
        InfoResult::God(i) => (format!("{:08X}", i.title_id), "god-icon"),
        InfoResult::X1z(i) => (i.title_id.clone().unwrap_or_default(), "x1z-icon"),
        InfoResult::Psp(i) => (i.title_id.clone().unwrap_or_default(), "psp-icon"),
        InfoResult::Ps3(i) => (i.title_id.clone().unwrap_or_default(), "ps3-icon"),
        InfoResult::Ntr(i) => (i.game_code.clone(), "ntr-icon"),
        InfoResult::Pbp(i) => (i.disc_id.clone().unwrap_or_default(), "pbp-icon"),
        InfoResult::Vpk(i) => (i.title_id.clone().unwrap_or_default(), "vpk-icon"),
        InfoResult::Pkg(i) => (i.title_id.clone().unwrap_or_default(), "pkg-icon"),
        InfoResult::Ps4Pkg(i) => (i.title_id.clone().unwrap_or_default(), "ps4-pkg-icon"),
        InfoResult::Ps5Pkg(i) => (i.title_id.clone().unwrap_or_default(), "ps5-pkg-icon"),
        // The display block takes its icon from the first entry that read.
        InfoResult::Playlist(p) => {
            return p
                .entries
                .iter()
                .find_map(|e| e.info.as_deref())
                .and_then(icon_file_name);
        }
        InfoResult::Chd(ChdInfo { content, .. }) | InfoResult::Cso(CsoInfo { content, .. }) => {
            match content {
                Some(DiscContent::Psp(i)) => (i.title_id.clone().unwrap_or_default(), "psp-icon"),
                Some(DiscContent::Ps3(i)) => (i.title_id.clone().unwrap_or_default(), "ps3-icon"),
                Some(DiscContent::Psx(_) | DiscContent::Retro(_) | DiscContent::Volume(_))
                | None => return None,
            }
        }
        InfoResult::NxFirmware(_)
        | InfoResult::Psx(_)
        | InfoResult::Retro(_)
        | InfoResult::LaserDisc(_)
        | InfoResult::Disc(_) => return None,
    };
    Some(name)
}

/// The XBE's id when its icon is the one shown, else the XEX's.
fn xbox_icon_name(
    xbe: Option<&rom_converto_lib::microsoft::xbox::XbeInfo>,
    xex: Option<&rom_converto_lib::microsoft::xex::XexInfo>,
) -> (String, &'static str) {
    match xbe {
        Some(xbe) if xbe.icon.is_some() => (xbe.title_id_hex.clone(), "xbox-icon"),
        _ => (
            xex.map(|x| x.title_id_hex.clone()).unwrap_or_default(),
            "xex-icon",
        ),
    }
}

/// Writes one decoded artwork PNG into `dir`, named after the title id with
/// `fallback_stem` standing in when the id is missing or sanitizes to nothing.
pub(crate) fn save_png(png_bytes: &[u8], id: &str, fallback_stem: &str, dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let stem = rom_converto_lib::util::template::sanitize_file_stem(id);
    let stem = if stem.is_empty() {
        fallback_stem
    } else {
        &stem
    };
    let path = dir.join(format!("{stem}.png"));
    std::fs::write(&path, png_bytes)?;
    log::info!("Wrote {}", path.display());
    Ok(())
}

pub(crate) fn save_ctr_icon(info: &rom_converto_lib::info::CtrInfo, dir: &Path) -> Result<()> {
    let Some(img) = &info.icon else {
        log::warn!("No SMDH icon decoded; nothing to save");
        return Ok(());
    };
    save_png(&img.png_bytes, &info.title_id, "ctr-icon", dir)
}

pub(crate) fn save_xex_icon(
    xex: Option<&rom_converto_lib::microsoft::xex::XexInfo>,
    dir: &Path,
) -> Result<()> {
    let Some(xex) = xex else {
        log::warn!("No default.xex found; nothing to save");
        return Ok(());
    };
    let Some(img) = &xex.icon else {
        log::warn!("No XEX icon decoded; nothing to save");
        return Ok(());
    };
    save_png(&img.png_bytes, &xex.title_id_hex, "xex-icon", dir)
}

/// Prefers the OG Xbox XBE title image, falling back to the Xbox 360 XEX
/// icon when the disc or archive only carries a `default.xex`, as the
/// display block does.
pub(crate) fn save_xbox_icon(
    xbe: Option<&rom_converto_lib::microsoft::xbox::XbeInfo>,
    xex: Option<&rom_converto_lib::microsoft::xex::XexInfo>,
    dir: &Path,
) -> Result<()> {
    if let Some(xbe) = xbe
        && let Some(img) = &xbe.icon
    {
        return save_png(&img.png_bytes, &xbe.title_id_hex, "xbox-icon", dir);
    }
    save_xex_icon(xex, dir)
}

pub(crate) fn save_ps3_icon(info: &rom_converto_lib::info::Ps3Info, dir: &Path) -> Result<()> {
    let Some(img) = &info.icon else {
        log::warn!("No PS3_GAME/ICON0.PNG decoded; nothing to save");
        return Ok(());
    };
    save_png(
        &img.png_bytes,
        info.title_id.as_deref().unwrap_or_default(),
        "ps3-icon",
        dir,
    )
}

pub(crate) fn save_rvl_image(info: &rom_converto_lib::info::RvlInfo, dir: &Path) -> Result<()> {
    let Some(img) = &info.image else {
        log::warn!("No Wii banner decoded; nothing to save");
        return Ok(());
    };
    save_png(&img.png_bytes, &info.game_id, "wii-banner", dir)
}

pub(crate) fn save_wup_image(info: &rom_converto_lib::info::WupInfo, dir: &Path) -> Result<()> {
    let Some(img) = &info.image else {
        log::warn!("No Wii U icon decoded; nothing to save");
        return Ok(());
    };
    save_png(&img.png_bytes, &info.title_id_hex, "wup-icon", dir)
}

pub(crate) fn save_ntr_icon(info: &rom_converto_lib::info::NtrInfo, dir: &Path) -> Result<()> {
    let Some(banner) = &info.banner else {
        log::warn!("No DS banner decoded; nothing to save");
        return Ok(());
    };
    save_png(&banner.icon.png_bytes, &info.game_code, "ntr-icon", dir)
}

pub(crate) fn save_pbp_icon(info: &rom_converto_lib::info::PbpInfo, dir: &Path) -> Result<()> {
    let Some(img) = &info.icon else {
        log::warn!("No ICON0.PNG decoded; nothing to save");
        return Ok(());
    };
    save_png(
        &img.png_bytes,
        info.disc_id.as_deref().unwrap_or_default(),
        "pbp-icon",
        dir,
    )
}

#[cfg(test)]
mod info_batch_tests {
    use super::*;

    #[test]
    fn a_library_of_dump_folders_lists_every_dump_and_other_game() {
        let library = tempfile::tempdir().unwrap();
        let mount = library.path().join("A.Game_1.0.0.0_x64__abc").join("Mount");
        let flat = library.path().join("B.Game_1.0.0.0_x64__abc");
        for root in [&mount, &flat] {
            std::fs::create_dir_all(root.join("Data")).unwrap();
            std::fs::write(root.join("AppxManifest.xml"), b"x").unwrap();
            std::fs::write(root.join("Data").join("intro.avi"), b"x").unwrap();
        }
        let packed = library.path().join("C.Game.x1z");
        std::fs::write(&packed, b"x").unwrap();

        let found = collect_info_batch_files(library.path(), &CancelToken::new()).unwrap();

        assert_eq!(found, [mount, flat, packed]);
    }
}

#[cfg(test)]
mod verify_gate_tests {
    use super::*;
    use rom_converto_lib::nintendo::disc::legacy::{ALL_MIGRATE_FORMATS, DOL_MIGRATE_FORMATS};

    fn write_wia(dir: &Path) -> std::path::PathBuf {
        let p = dir.join("game.wia");
        std::fs::write(&p, [b'W', b'I', b'A', 0x01, 0, 0, 0, 0]).unwrap();
        p
    }

    #[test]
    fn dol_verify_gate_rejects_wia() {
        let dir = tempfile::tempdir().unwrap();
        let wia = write_wia(dir.path());
        let err = verify_gate(&wia, DOL_MIGRATE_FORMATS).unwrap_err();
        assert_eq!(
            err.to_string(),
            "input is a WIA image; use rvl verify for Wii disc images"
        );
    }

    #[test]
    fn rvl_verify_gate_accepts_wia() {
        let dir = tempfile::tempdir().unwrap();
        let wia = write_wia(dir.path());
        verify_gate(&wia, ALL_MIGRATE_FORMATS).expect("rvl verify must accept a WIA image");
    }

    #[test]
    fn verify_gate_ignores_non_legacy_input() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("game.iso");
        std::fs::write(&plain, [0u8; 16]).unwrap();
        verify_gate(&plain, DOL_MIGRATE_FORMATS).expect("a plain file must pass the gate");
    }
}

#[cfg(test)]
mod migrate_opts_tests {
    use super::*;
    use rom_converto_lib::config::DiscDefaults;

    #[test]
    fn config_level_and_chunk_reach_migrate_opts() {
        let eff = DiscDefaults {
            level: Some(7),
            chunk_size: Some(262_144),
            ..Default::default()
        };
        let opts = resolve_migrate_opts(None, None, &eff);
        assert_eq!(opts.compression_level, 7);
        assert_eq!(opts.chunk_size, 262_144);
    }

    #[test]
    fn migrate_flag_beats_config() {
        let eff = DiscDefaults {
            level: Some(7),
            chunk_size: Some(262_144),
            ..Default::default()
        };
        let opts = resolve_migrate_opts(Some(3), Some(65_536), &eff);
        assert_eq!(opts.compression_level, 3);
        assert_eq!(opts.chunk_size, 65_536);
    }

    #[test]
    fn migrate_falls_back_to_builtin() {
        let opts = resolve_migrate_opts(None, None, &DiscDefaults::default());
        assert_eq!(
            opts.compression_level,
            RvzCompressOptions::default().compression_level
        );
        assert_eq!(opts.chunk_size, RvzCompressOptions::default().chunk_size);
    }
}

#[cfg(test)]
mod chd_migrate_target_tests {
    use super::*;
    use crate::commands::chd::MigrateCommand;
    use clap::Parser;

    #[test]
    fn derived_output_is_a_v5_sibling_not_the_input() {
        let derived = rom_converto_lib::disc::chd::migrated_chd_path(Path::new("roms/game.chd"));
        assert_eq!(derived, Path::new("roms/game.v5.chd"));
    }

    #[test]
    fn in_place_conflicts_with_an_explicit_output() {
        assert!(
            MigrateCommand::try_parse_from(["migrate", "--in-place", "-o", "out.chd", "in.chd"])
                .is_err()
        );
    }

    #[test]
    fn in_place_conflicts_with_delete_source() {
        let err =
            MigrateCommand::try_parse_from(["migrate", "--in-place", "--delete-source", "in.chd"])
                .unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
    }

    #[test]
    fn verify_after_requires_delete_source() {
        let err =
            MigrateCommand::try_parse_from(["migrate", "--verify-after", "in.chd"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
    }
}

#[cfg(test)]
mod chd_codecs_tip_tests {
    use super::*;

    #[test]
    fn preset_codecs_count_as_effectively_set() {
        // A preset/config codec list must resolve to Some so the DVD zstd
        // tip is suppressed for it, not just for an explicit --codecs flag.
        let resolved = resolve_chd_codecs(None, &Some(vec!["zstd".to_string()])).unwrap();
        assert!(resolved.is_some());
    }

    #[test]
    fn no_cli_and_no_preset_leaves_codecs_unset() {
        let resolved = resolve_chd_codecs(None, &None).unwrap();
        assert!(resolved.is_none());
    }

    #[test]
    fn part_hash_line_distinguishes_no_partitions_from_not_checked() {
        assert_eq!(
            part_hash_line(Some(false), 2),
            "RVZ partition table hash: FAIL"
        );
        assert_eq!(
            part_hash_line(None, 0),
            "RVZ partition table hash: n/a (no partitions)"
        );
        // A failed earlier hash skips the table read even on a Wii disc.
        assert_eq!(
            part_hash_line(None, 2),
            "RVZ partition table hash: not checked"
        );
    }
}

#[cfg(test)]
mod hash_single_tests {
    use super::*;
    use rom_converto_lib::runner::is_cancelled_error;
    use rom_converto_lib::util::NoProgress;

    #[test]
    fn a_cancelled_hash_returns_cancelled_and_writes_no_report() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.iso");
        std::fs::write(&input, [0u8; 16]).unwrap();
        let report = dir.path().join("hashes.json");
        let cancel = CancelToken::new();
        cancel.cancel();

        let err = hash_single(
            &NoProgress,
            &input,
            &input,
            &[HashAlgo::Crc32],
            Some(&report),
            None,
            &cancel,
        )
        .unwrap_err();

        assert!(is_cancelled_error(&err), "{err:#}");
        assert!(!report.exists());
    }
}

#[cfg(test)]
mod save_info_icon_tests {
    use super::*;
    use rom_converto_lib::info::{Image, LdAviInfo, Ps3Info, PspInfo, XisoInfo};
    use rom_converto_lib::microsoft::xex::XexInfo;

    const ICON: &[u8] = &[0x89, b'P', b'N', b'G', 1, 2, 3];

    fn icon() -> Option<Image> {
        Some(Image::new(ICON.to_vec(), 144, 80))
    }

    fn saved(dir: &Path, name: &str) -> Vec<u8> {
        std::fs::read(dir.join(name)).unwrap()
    }

    #[test]
    fn chd_with_psp_content_saves_the_psp_icon() {
        let dir = tempfile::tempdir().unwrap();
        let info = InfoResult::Chd(ChdInfo {
            content: Some(DiscContent::Psp(PspInfo {
                title_id: Some("ULUS10041".to_string()),
                icon: icon(),
                ..Default::default()
            })),
            ..Default::default()
        });

        save_info_icon(&info, dir.path()).unwrap();

        assert_eq!(saved(dir.path(), "ULUS10041.png"), ICON);
    }

    #[test]
    fn cso_with_ps3_content_saves_the_ps3_icon() {
        let dir = tempfile::tempdir().unwrap();
        let info = InfoResult::Cso(CsoInfo {
            content: Some(DiscContent::Ps3(Ps3Info {
                title_id: Some("BLUS30443".to_string()),
                icon: icon(),
                ..Default::default()
            })),
            ..Default::default()
        });

        save_info_icon(&info, dir.path()).unwrap();

        assert_eq!(saved(dir.path(), "BLUS30443.png"), ICON);
    }

    #[test]
    fn formats_without_artwork_still_bail() {
        let dir = tempfile::tempdir().unwrap();
        let info = InfoResult::LaserDisc(LdAviInfo::default());

        let err = save_info_icon(&info, dir.path()).unwrap_err();

        assert_eq!(
            err.to_string(),
            "--save-icon is not supported for this format: no embedded artwork"
        );
    }

    #[test]
    fn xbox_with_only_a_xex_icon_saves_under_the_xex_title_id() {
        let dir = tempfile::tempdir().unwrap();
        let info = InfoResult::Xbox(XisoInfo {
            kind: rom_converto_lib::microsoft::xdvdfs::PartitionKind::Xgd2,
            base: 0,
            root_sector: 0,
            root_size: 0,
            file_count: 1,
            dir_count: 1,
            total_file_bytes: 100,
            image_size: 200,
            xbe: None,
            xex: Some(XexInfo {
                title_id: 0x4D5307E6,
                title_id_hex: "4D5307E6".to_string(),
                media_id: 0,
                version: "1.0.0.0".to_string(),
                version_raw: 0,
                base_version: "1.0.0.0".to_string(),
                base_version_raw: 0,
                disc_number: 1,
                disc_count: 1,
                platform: 0,
                original_pe_name: None,
                region: 0,
                region_names: Vec::new(),
                allowed_media: 0,
                title_name: None,
                icon: icon(),
            }),
            root_entries: Vec::new(),
        });

        save_info_icon(&info, dir.path()).unwrap();

        assert_eq!(saved(dir.path(), "4D5307E6.png"), ICON);
    }
}
