//! Operation table and the per-format handlers behind it: one [`OpSpec`]
//! per dispatchable operation name, plus the shared output-resolution and
//! file-op bookkeeping every convert handler runs through.

use super::dat::{dat_fixdat, dat_identify, dat_rename, dat_scan, dat_verify};
use super::models::{
    COULD_NOT_VERIFY, ComparisonData, HashRow, OUTPUT_EXISTS, PlaylistPlanData, PlaylistsData,
    RunComparisonData, RunData, RunOptions, RunPlansData, RunRequest, RunResponse, RunRow,
    RunStatus, VERIFIED_VALID, VerifyReport, VerifyVerdict, WupTitleInputOption,
};
use super::ops_misc::{
    ctr_bundle, ctr_unbundle, cue_to_cso, cue_to_iso, game_scan, ntr_decrypt, ntr_encrypt,
    nx_decrypt_firmware, nx_extract, nx_merge, nx_split, patch_apply, trim, untrim,
};
use super::ops_ms::{
    x1z_compress, x1z_extract, x1z_verify, xbox_convert, xbox_extract, xenon_compress,
    xenon_convert, xenon_extract, xenon_verify,
};
use super::ops_nx_pack::{derive_pack_path, derive_unpack_dir, nx_pack, nx_rebuild, nx_unpack};
use super::ops_sony::{
    ps3_compress, ps3_decrypt, ps3_extract, ps3_verify, ps4_extract, ps4_to_zar, ps4_verify,
    ps5_compress, ps5_extract, ps5_verify, psp_extract, psp_to_iso, psx_to_pbp, vita_extract,
};
use super::organize::cdn::Platform;
use super::organize::{
    FileIdentity, entry_location, location_under_root, organize, paths_overlap, real_layout,
};
use super::release::ReleaseScope;
use super::{RUN_SCHEMA, invalid_arg, is_cancelled_error, planned_verb, record_verb};
use crate::cso::{CsoCompressOptions, CsoFormat};
use crate::disc::chd::error::ChdError;
use crate::disc::chd::{ChdCodec, ChdOptions, DiscMode};
use crate::nintendo::disc::convert::{
    DiscConvertOptions, DiscFormat, convert_disc, derive_convert_path, detect_disc_format,
};
use crate::nintendo::disc::legacy::{ALL_MIGRATE_FORMATS, DOL_MIGRATE_FORMATS, MigrateOptions};
use crate::nintendo::disc::partitions::PartitionRemoval;
use crate::nintendo::disc::rvz::RvzCompressOptions;
use crate::nintendo::disc::wia::{WiaCompressOptions, WiaCompression};
use crate::util::fs::{file_len, has_ext};
use crate::util::path::fold_name_case;
use crate::util::verify::unverifiable;
use crate::util::{
    CancelToken, Cancelled, ConflictPolicy, ConflictResolution, DEFAULT_SPACE_HEADROOM, FileStatus,
    HashAlgo, OutputExists, OutputVerify, PlanDecision, PlanLine, ProgressReporter, ReportRecord,
    ReportRecordInput, ReportTotals, ResolvedInput, VerifyOutcome, available_space,
    chd_media_label, format_bytes, hash_file, parse_algos, resolve_conflict, resolve_conflict_by,
    space_shortfall, spawn_blocking_with_progress, verify_existing_cached, verify_existing_output,
};
use anyhow::{Context, Result};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Record error of a batch child whose output an earlier one claimed, before
/// that one's input.
pub(crate) const SAME_OUTPUT_AS: &str = "would write the same output as ";

/// The case-folded output one batch child would claim, for duplicate
/// detection: the derived directory of a directory-output operation, else
/// the operation's default output derived from the child's output basis (the
/// walked file itself, or the archive member the run stages). Case-insensitive
/// volumes treat names that differ only in case as one. An archive whose
/// listing failed has no member to name, so it claims nothing.
fn batch_output_key(
    op: &OpSpec,
    options: &RunOptions,
    path: &Path,
    output_basis: &Path,
) -> Option<String> {
    if !op.writes_output {
        return None;
    }
    let claim = match (op.batch_output_dir, op.derive_output) {
        (Some(derive), _) => derive(path),
        (None, Some(_)) if crate::util::is_archive_path(path) && output_basis == path => {
            return None;
        }
        (None, Some(derive)) => derive(options, output_basis),
        (None, None) => return None,
    };
    Some(claim.to_string_lossy().to_lowercase())
}

/// The output of a directory-output child: the derived directory name for
/// `input`, placed under `output_dir` when one is set.
pub(crate) fn batch_dir_output(
    derive: fn(&Path) -> PathBuf,
    input: &Path,
    output_dir: Option<PathBuf>,
) -> PathBuf {
    let derived = derive(input);
    match output_dir {
        Some(dir) => dir.join(derived.file_name().unwrap_or_default()),
        None => derived,
    }
}

/// Where a batch child really writes: the claim key's file name under the
/// child's mirrored output directory when one is set, else the claim key
/// itself, which already sits next to its source. Case-folded, like the
/// walked paths it is compared against.
fn batch_destination(key: &str, dir: Option<&Path>) -> String {
    match dir {
        Some(dir) => Path::new(key).file_name().map_or_else(
            || key.to_string(),
            |name| dir.join(name).to_string_lossy().to_lowercase(),
        ),
        None => key.to_string(),
    }
}

pub(crate) type OpFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<RunResponse>> + 'a>>;

/// One dispatchable operation: its canonical name, the aliases accepted for
/// it, the extensions a recursive run scans (`None` when the operation has
/// no batch mode), what it needs of its input and output, and its handler.
pub(crate) struct OpSpec {
    pub(crate) name: &'static str,
    aliases: &'static [&'static str],
    batch_exts: Option<&'static [&'static str]>,
    /// Directory-output operations: the per-input output directory a
    /// recursive run derives, placed under the mirrored output directory
    /// when one is set.
    batch_output_dir: Option<fn(&Path) -> PathBuf>,
    /// Extensions an archive input is searched for; `None` reuses
    /// `batch_exts`. A few operations read formats a recursive run does not
    /// scan for: a legacy container or a LaserDisc source is a valid single
    /// input, including as an archive member.
    input_exts: Option<&'static [&'static str]>,
    /// False for read-only operations, which need no output space.
    writes_output: bool,
    /// Default output a recursive child derives from its input basis, used
    /// to detect two children writing the same output; the handler derives
    /// the same path when it runs. `None` for read-only operations and for
    /// directory-output operations, which claim `batch_output_dir` instead.
    derive_output: Option<fn(&RunOptions, &Path) -> PathBuf>,
    /// Bytes the output needs when the source file's own size is the wrong
    /// estimate: a decoded ISO, a source tree.
    required_bytes: Option<fn(&RunRequest, &Path, &CancelToken) -> u64>,
    run: for<'a> fn(RunRequest, &'a dyn ProgressReporter, CancelToken) -> OpFuture<'a>,
}

pub(crate) static OPS: &[OpSpec] = &[
    OpSpec {
        name: "cso.compress",
        aliases: &[],
        batch_exts: Some(&["iso"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, basis: &Path| basis.with_extension("cso")),
        run: |req, progress, cancel| Box::pin(cso_compress(req, progress, cancel)),
    },
    OpSpec {
        name: "cso.decompress",
        aliases: &[],
        batch_exts: Some(&["cso", "zso", "dax"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, basis: &Path| basis.with_extension("iso")),
        run: |req, progress, cancel| Box::pin(cso_decompress(req, progress, cancel)),
    },
    OpSpec {
        name: "cso.verify",
        aliases: &[],
        batch_exts: Some(&["cso", "zso", "dax"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: false,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(cso_verify(req, progress, cancel)),
    },
    OpSpec {
        name: "cso.to_chd",
        aliases: &["cso.to-chd"],
        batch_exts: Some(&["cso", "zso", "dax"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: Some(|_, source, _| {
            crate::cso::info::read_info(source)
                .map(|info| info.uncompressed_size)
                .unwrap_or_else(|_| file_len(source))
        }),
        derive_output: Some(|_, basis: &Path| basis.with_extension("chd")),
        run: |req, progress, cancel| Box::pin(cso_to_chd(req, progress, cancel)),
    },
    OpSpec {
        name: "chd.compress",
        aliases: &[],
        batch_exts: Some(&["iso", "cue", "gdi"]),
        input_exts: Some(&["iso", "cue", "gdi", "avi"]),
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, basis: &Path| basis.with_extension("chd")),
        run: |req, progress, cancel| Box::pin(chd_compress(req, progress, cancel)),
    },
    OpSpec {
        name: "chd.migrate",
        aliases: &[],
        batch_exts: Some(&["chd"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, p| crate::disc::chd::migrated_chd_path(p)),
        run: |req, progress, cancel| Box::pin(chd_migrate(req, progress, cancel)),
    },
    OpSpec {
        name: "chd.extract",
        aliases: &[],
        batch_exts: Some(&["chd"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        // Only a collision key: the real extension depends on the CHD's
        // flavor, which the walk cannot read. Two inputs naming one basis
        // still collide on it.
        derive_output: Some(|_, p| p.to_path_buf()),
        run: |req, progress, cancel| Box::pin(chd_extract(req, progress, cancel)),
    },
    OpSpec {
        name: "chd.verify",
        aliases: &[],
        batch_exts: Some(&["chd"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: false,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(chd_verify(req, progress, cancel)),
    },
    OpSpec {
        name: "chd.to_cso",
        aliases: &["chd.to-cso"],
        batch_exts: Some(&["chd"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: Some(|_, source, _| {
            crate::disc::chd::info::read_info(source)
                .map(|info| info.logical_bytes)
                .unwrap_or_else(|_| file_len(source))
        }),
        derive_output: Some(|_, basis: &Path| basis.with_extension("cso")),
        run: |req, progress, cancel| Box::pin(chd_to_cso(req, progress, cancel)),
    },
    OpSpec {
        name: "dol.compress",
        aliases: &[],
        batch_exts: Some(&["iso", "gcm"]),
        input_exts: Some(&["iso", "gcm", "gcz"]),
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, p| crate::nintendo::disc::rvz::derive_rvz_path(p)),
        run: |req, progress, cancel| Box::pin(rvz_compress(req, progress, cancel)),
    },
    OpSpec {
        name: "dol.convert",
        aliases: &[],
        batch_exts: Some(&["iso", "gcm", "rvz", "gcz"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: Some(|req, source, _| convert_required_bytes(req, source)),
        derive_output: Some(|o, p| {
            derive_convert_path(
                p,
                o.format
                    .as_deref()
                    .and_then(|format| format.parse().ok())
                    .unwrap_or(DiscFormat::Iso),
            )
        }),
        run: |req, progress, cancel| {
            Box::pin(disc_convert(req, progress, cancel, DOL_MIGRATE_FORMATS))
        },
    },
    OpSpec {
        name: "dol.decompress",
        aliases: &[],
        batch_exts: Some(&["rvz", "gcz"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: Some(|_, source, _| {
            crate::nintendo::disc::input::disc_size_of(source).unwrap_or_else(|_| file_len(source))
        }),
        derive_output: Some(|_, p| derive_convert_path(p, DiscFormat::Iso)),
        run: |req, progress, cancel| Box::pin(rvz_decompress(req, progress, cancel)),
    },
    OpSpec {
        name: "dol.migrate",
        aliases: &[],
        batch_exts: Some(&["gcz", "iso"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, p| crate::nintendo::disc::rvz::derive_rvz_path(p)),
        run: |req, progress, cancel| {
            Box::pin(migrate_disc(req, progress, cancel, DOL_MIGRATE_FORMATS))
        },
    },
    OpSpec {
        name: "dol.verify",
        aliases: &[],
        batch_exts: Some(&["iso", "gcm", "rvz", "gcz"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: false,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(dol_verify(req, progress, cancel)),
    },
    OpSpec {
        name: "rvl.compress",
        aliases: &[],
        batch_exts: Some(&["iso", "wbfs"]),
        input_exts: Some(&["iso", "wbfs", "gcz", "wia"]),
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, p| crate::nintendo::disc::rvz::derive_rvz_path(p)),
        run: |req, progress, cancel| Box::pin(rvz_compress(req, progress, cancel)),
    },
    OpSpec {
        name: "rvl.convert",
        aliases: &[],
        batch_exts: Some(&["iso", "wbfs", "rvz", "gcz", "wia"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: Some(|req, source, _| convert_required_bytes(req, source)),
        derive_output: Some(|o, p| {
            derive_convert_path(
                p,
                o.format
                    .as_deref()
                    .and_then(|format| format.parse().ok())
                    .unwrap_or(DiscFormat::Iso),
            )
        }),
        run: |req, progress, cancel| {
            Box::pin(disc_convert(req, progress, cancel, ALL_MIGRATE_FORMATS))
        },
    },
    OpSpec {
        name: "rvl.decompress",
        aliases: &[],
        batch_exts: Some(&["rvz", "gcz", "wia", "wbfs"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: Some(|_, source, _| {
            crate::nintendo::disc::input::disc_size_of(source).unwrap_or_else(|_| file_len(source))
        }),
        derive_output: Some(|_, p| derive_convert_path(p, DiscFormat::Iso)),
        run: |req, progress, cancel| Box::pin(rvz_decompress(req, progress, cancel)),
    },
    OpSpec {
        name: "rvl.migrate",
        aliases: &[],
        batch_exts: Some(&["wia", "gcz", "iso"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, p| crate::nintendo::disc::rvz::derive_rvz_path(p)),
        run: |req, progress, cancel| {
            Box::pin(migrate_disc(req, progress, cancel, ALL_MIGRATE_FORMATS))
        },
    },
    OpSpec {
        name: "rvl.verify",
        aliases: &[],
        batch_exts: Some(&["iso", "wbfs", "rvz", "wia", "gcz"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: false,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(rvl_verify(req, progress, cancel)),
    },
    OpSpec {
        name: "rvz.compress",
        aliases: &[],
        batch_exts: Some(&["iso", "gcm", "wbfs"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, p| crate::nintendo::disc::rvz::derive_rvz_path(p)),
        run: |req, progress, cancel| Box::pin(rvz_compress(req, progress, cancel)),
    },
    OpSpec {
        name: "rvz.decompress",
        aliases: &[],
        batch_exts: Some(&["rvz"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, p| derive_convert_path(p, DiscFormat::Iso)),
        run: |req, progress, cancel| Box::pin(rvz_decompress(req, progress, cancel)),
    },
    OpSpec {
        name: "rvz.migrate",
        aliases: &[],
        batch_exts: Some(&["wia", "gcz", "iso"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, p| crate::nintendo::disc::rvz::derive_rvz_path(p)),
        run: |req, progress, cancel| {
            Box::pin(migrate_disc(req, progress, cancel, ALL_MIGRATE_FORMATS))
        },
    },
    OpSpec {
        name: "ctr.cdn_to_cia",
        aliases: &["ctr.cdn-to-cia"],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, basis: &Path| {
            let mut name = basis.file_name().unwrap_or_default().to_os_string();
            name.push(".cia");
            basis.with_file_name(name)
        }),
        run: |req, progress, cancel| Box::pin(ctr_cdn_to_cia(req, progress, cancel)),
    },
    OpSpec {
        name: "ctr.generate_cdn_ticket",
        aliases: &["ctr.generate-cdn-ticket"],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(ctr_generate_cdn_ticket(req, progress, cancel)),
    },
    OpSpec {
        name: "ctr.decrypt",
        aliases: &[],
        batch_exts: Some(&["cia", "3ds", "cci", "cxi"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, p| crate::nintendo::ctr::derive_decrypted_path(p)),
        run: |req, progress, cancel| Box::pin(ctr_decrypt(req, progress, cancel)),
    },
    OpSpec {
        name: "ctr.encrypt",
        aliases: &[],
        batch_exts: Some(&["cia", "3ds", "cci", "cxi"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, p| crate::nintendo::ctr::derive_encrypted_path(p)),
        run: |req, progress, cancel| Box::pin(ctr_encrypt(req, progress, cancel)),
    },
    OpSpec {
        name: "ctr.compress",
        aliases: &[],
        batch_exts: Some(&["cia", "cci", "3ds", "cxi", "3dsx"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        // A decrypt stages the decrypted ROM (about 1x input) beside the
        // compressed scratch.
        required_bytes: Some(|req, source, _| {
            if req.options.decrypt == Some(true) {
                2 * file_len(source)
            } else {
                file_len(source)
            }
        }),
        derive_output: Some(|_, p| crate::nintendo::ctr::z3ds::derive_compressed_path(p)),
        run: |req, progress, cancel| Box::pin(ctr_compress(req, progress, cancel)),
    },
    OpSpec {
        name: "ctr.decompress",
        aliases: &[],
        batch_exts: Some(&["zcia", "zcci", "zcxi", "z3dsx"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, p| crate::nintendo::ctr::z3ds::derive_decompressed_path(p)),
        run: |req, progress, cancel| Box::pin(ctr_decompress(req, progress, cancel)),
    },
    OpSpec {
        name: "ctr.convert",
        aliases: &[],
        batch_exts: Some(&["cia", "3ds", "cci"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: Some(|req, source, _| {
            crate::nintendo::ctr::convert::converted_size(source, req.options.trim.unwrap_or(false))
                .unwrap_or_else(|_| file_len(source))
        }),
        derive_output: Some(|_, p| crate::nintendo::ctr::convert::derive_converted_path(p)),
        run: |req, progress, cancel| Box::pin(ctr_convert(req, progress, cancel)),
    },
    OpSpec {
        name: "ctr.gba_to_cia",
        aliases: &["ctr.gba-to-cia"],
        batch_exts: Some(&["gba"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: Some(|_, source, _| {
            // An archive, not staged yet, and a ROM without the cartridge
            // logo have no footer to read.
            let rom_len = std::fs::File::open(source)
                .ok()
                .and_then(|mut rom| crate::trim::detect_restore(&mut rom).ok().flatten())
                .filter(|restore| restore.from_footer)
                .map_or_else(|| file_len(source), |restore| restore.restored_len);
            crate::nintendo::ctr::convert::gba_cia_size(rom_len)
        }),
        derive_output: Some(|_, p| crate::nintendo::ctr::convert::derive_gba_cia_path(p)),
        run: |req, progress, cancel| Box::pin(ctr_gba_to_cia(req, progress, cancel)),
    },
    OpSpec {
        name: "ctr.verify",
        aliases: &[],
        batch_exts: Some(&["cia", "3ds", "cci", "cxi", "zcia", "zcci", "zcxi"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: false,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(ctr_verify(req, progress, cancel)),
    },
    OpSpec {
        name: "ctr.bundle",
        aliases: &[],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: Some(|req, _, _| inputs_total_len(req)),
        run: |req, progress, cancel| Box::pin(ctr_bundle(req, progress, cancel)),
    },
    OpSpec {
        name: "ctr.unbundle",
        aliases: &[],
        batch_exts: None,
        input_exts: Some(crate::nintendo::ctr::bundle::BUNDLE_EXTS),
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(ctr_unbundle(req, progress, cancel)),
    },
    OpSpec {
        name: "nx.compress",
        aliases: &[],
        batch_exts: Some(&["nsp", "xci", "nca"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, p| crate::nintendo::nx::derive_compressed_path(p)),
        run: |req, progress, cancel| Box::pin(nx_compress(req, progress, cancel)),
    },
    OpSpec {
        name: "nx.decompress",
        aliases: &[],
        batch_exts: Some(&["nsz", "xcz", "ncz"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, p| crate::nintendo::nx::derive_decompressed_path(p)),
        run: |req, progress, cancel| Box::pin(nx_decompress(req, progress, cancel)),
    },
    OpSpec {
        name: "nx.decrypt",
        aliases: &[],
        batch_exts: Some(&["nsp", "xci"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, p| crate::nintendo::nx::derive_decrypted_path(p)),
        run: |req, progress, cancel| Box::pin(nx_decrypt(req, progress, cancel)),
    },
    OpSpec {
        name: "nx.decrypt_firmware",
        aliases: &[],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: Some(|_, source, _| {
            crate::nintendo::nx::firmware::list_firmware(source, &CancelToken::new())
                .map(|listing| listing.nca_bytes())
                .unwrap_or_else(|_| file_len(source))
        }),
        derive_output: None,
        run: |req, progress, cancel| Box::pin(nx_decrypt_firmware(req, progress, cancel)),
    },
    OpSpec {
        name: "nx.verify",
        aliases: &[],
        batch_exts: Some(&[
            "nsp", "xci", "nca", "nsz", "xcz", "ncz", "dnsp", "dxci", "nup", "nx",
        ]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: false,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(nx_verify(req, "nx.verify", progress, cancel)),
    },
    OpSpec {
        name: "wup.compress",
        aliases: &[],
        batch_exts: Some(&["wud", "wux"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, p| crate::nintendo::wup::derive_wua_path(p)),
        run: |req, progress, cancel| Box::pin(wup_compress(req, progress, cancel)),
    },
    OpSpec {
        name: "wup.cdn_to_wua",
        aliases: &["wup.cdn-to-wua"],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, basis: &Path| {
            let mut name = basis.file_name().unwrap_or_default().to_os_string();
            name.push(".wua");
            basis.with_file_name(name)
        }),
        run: |req, progress, cancel| Box::pin(wup_cdn_to_wua(req, progress, cancel)),
    },
    OpSpec {
        name: "rvl.cdn_to_wad",
        aliases: &["rvl.cdn-to-wad"],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, basis: &Path| {
            let mut name = basis.file_name().unwrap_or_default().to_os_string();
            name.push(".wad");
            basis.with_file_name(name)
        }),
        run: |req, progress, cancel| Box::pin(rvl_cdn_to_wad(req, progress, cancel)),
    },
    OpSpec {
        name: "wup.decrypt",
        aliases: &[],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(wup_decrypt(req, progress, cancel)),
    },
    OpSpec {
        name: "wup.verify",
        aliases: &[],
        batch_exts: Some(&["wud", "wux", "wua"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: false,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(wup_verify(req, progress, cancel)),
    },
    OpSpec {
        name: "wup.to_wux",
        aliases: &["wup.to-wux"],
        batch_exts: Some(&["wud"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: Some(|_, source, _| {
            // A continuation part is converted with its game_part1.wud, so
            // it needs no output space of its own.
            if crate::nintendo::wup::disc::is_split_continuation(source) {
                0
            } else {
                crate::nintendo::wup::disc::logical_disc_size(source)
                    .unwrap_or_else(|_| file_len(source))
            }
        }),
        derive_output: Some(|_, basis: &Path| basis.with_extension("wux")),
        run: |req, progress, cancel| Box::pin(wup_to_wux(req, progress, cancel)),
    },
    OpSpec {
        name: "wup.to_wud",
        aliases: &["wup.to-wud"],
        batch_exts: Some(&["wux"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: Some(|_, source, _| {
            crate::nintendo::wup::disc::logical_disc_size(source)
                .unwrap_or_else(|_| file_len(source))
        }),
        derive_output: Some(|_, basis: &Path| basis.with_extension("wud")),
        run: |req, progress, cancel| Box::pin(wup_to_wud(req, progress, cancel)),
    },
    OpSpec {
        name: "cue.merge",
        aliases: &[],
        batch_exts: Some(&["cue"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(cue_merge(req, progress, cancel)),
    },
    OpSpec {
        name: "cue.to_iso",
        aliases: &["cue.to-iso"],
        batch_exts: Some(&["cue"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, basis: &Path| basis.with_extension("iso")),
        run: |req, progress, cancel| Box::pin(cue_to_iso(req, progress, cancel)),
    },
    OpSpec {
        name: "cue.to_cso",
        aliases: &["cue.to-cso"],
        batch_exts: Some(&["cue"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, basis: &Path| basis.with_extension("cso")),
        run: |req, progress, cancel| Box::pin(cue_to_cso(req, progress, cancel)),
    },
    OpSpec {
        name: "ntr.encrypt",
        aliases: &["nds.encrypt"],
        batch_exts: Some(&["nds", "dsi"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, p| crate::nintendo::ntr::derive_encrypted_path(p)),
        run: |req, progress, cancel| Box::pin(ntr_encrypt(req, progress, cancel)),
    },
    OpSpec {
        name: "ntr.decrypt",
        aliases: &["nds.decrypt"],
        batch_exts: Some(&["nds", "dsi"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, p| crate::nintendo::ntr::derive_decrypted_path(p)),
        run: |req, progress, cancel| Box::pin(ntr_decrypt(req, progress, cancel)),
    },
    OpSpec {
        name: "trim",
        aliases: &[],
        batch_exts: Some(crate::trim::TRIM_EXTS),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, p| crate::trim::derive_trimmed_path(p)),
        run: |req, progress, cancel| Box::pin(trim(req, progress, cancel)),
    },
    OpSpec {
        name: "untrim",
        aliases: &[],
        batch_exts: Some(crate::trim::TRIM_EXTS),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: Some(|_, source, _| {
            // An archive's ROM is not staged yet.
            if crate::util::is_archive_path(source) {
                return file_len(source);
            }
            // A ROM that untrim skips or refuses writes nothing.
            std::fs::File::open(source)
                .ok()
                .and_then(|mut rom| crate::trim::detect_restore(&mut rom).ok().flatten())
                .filter(|restore| !restore.is_incomplete())
                .map_or(0, |restore| restore.restored_len)
        }),
        derive_output: Some(|_, p| crate::trim::derive_untrimmed_path(p)),
        run: |req, progress, cancel| Box::pin(untrim(req, progress, cancel)),
    },
    OpSpec {
        name: "nx.merge",
        aliases: &[],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        derive_output: Some(|o, p| {
            let ext = match o.format.as_deref() {
                Some("xci") => "xci",
                _ => "nsp",
            };
            crate::nintendo::nx::derive_merged_path(p, ext)
        }),
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(nx_merge(req, progress, cancel)),
    },
    OpSpec {
        name: "nx.extract",
        aliases: &[],
        batch_exts: None,
        input_exts: Some(super::ops_misc::EXTRACT_EXTS),
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(nx_extract(req, progress, cancel)),
    },
    OpSpec {
        name: "nx.split",
        aliases: &[],
        batch_exts: Some(&["nsp", "xci"]),
        input_exts: None,
        batch_output_dir: Some(crate::nintendo::nx::derive_split_dir),
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(nx_split(req, progress, cancel)),
    },
    OpSpec {
        name: "nx.pack",
        aliases: &[],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        derive_output: Some(derive_pack_path),
        required_bytes: Some(|req, source, _| pack_required_bytes(req, source)),
        run: |req, progress, cancel| {
            Box::pin(nx_pack(
                req,
                crate::nintendo::nx::Platform::Switch1,
                progress,
                cancel,
            ))
        },
    },
    OpSpec {
        name: "nx.unpack",
        aliases: &[],
        batch_exts: Some(&["nup", "nx"]),
        input_exts: None,
        batch_output_dir: Some(derive_unpack_dir),
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(nx_unpack(req, "nx.unpack", progress, cancel)),
    },
    OpSpec {
        name: "nx.rebuild",
        aliases: &[],
        batch_exts: None,
        input_exts: Some(&["nx"]),
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(nx_rebuild(req, progress, cancel)),
    },
    OpSpec {
        name: "nx2.pack",
        aliases: &[],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        derive_output: Some(derive_pack_path),
        required_bytes: Some(|req, source, _| pack_required_bytes(req, source)),
        run: |req, progress, cancel| {
            Box::pin(nx_pack(
                req,
                crate::nintendo::nx::Platform::Switch2,
                progress,
                cancel,
            ))
        },
    },
    OpSpec {
        name: "nx2.unpack",
        aliases: &[],
        batch_exts: Some(&["nup", "nx"]),
        input_exts: None,
        batch_output_dir: Some(derive_unpack_dir),
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(nx_unpack(req, "nx2.unpack", progress, cancel)),
    },
    OpSpec {
        name: "nx2.verify",
        aliases: &[],
        batch_exts: Some(&["nup", "nx"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: false,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(nx_verify(req, "nx2.verify", progress, cancel)),
    },
    OpSpec {
        name: "ps3.decrypt",
        aliases: &[],
        batch_exts: Some(&["iso"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        required_bytes: None,
        derive_output: Some(|_, p| crate::sony::ps3::derive_decrypted_path(p)),
        run: |req, progress, cancel| Box::pin(ps3_decrypt(req, progress, cancel)),
    },
    OpSpec {
        name: "ps3.compress",
        aliases: &[],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        derive_output: Some(|_, basis| crate::zar::folder_zar_path(basis)),
        required_bytes: Some(|_, source, _| input_size(source)),
        run: |req, progress, cancel| Box::pin(ps3_compress(req, progress, cancel)),
    },
    OpSpec {
        name: "ps3.extract",
        aliases: &[],
        batch_exts: None,
        input_exts: Some(&["zar"]),
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(ps3_extract(req, progress, cancel)),
    },
    OpSpec {
        name: "ps3.verify",
        aliases: &[],
        batch_exts: None,
        input_exts: Some(&["zar"]),
        batch_output_dir: None,
        writes_output: false,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(ps3_verify(req, progress, cancel)),
    },
    OpSpec {
        name: "ps4.to_zar",
        aliases: &["ps4.to-zar"],
        batch_exts: Some(&["pkg"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        derive_output: Some(|_, basis| crate::sony::ps4::derive_zar_path(basis)),
        required_bytes: Some(|_, source, _| input_size(source)),
        run: |req, progress, cancel| Box::pin(ps4_to_zar(req, progress, cancel)),
    },
    OpSpec {
        name: "ps4.extract",
        aliases: &[],
        batch_exts: None,
        input_exts: Some(&["zar"]),
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(ps4_extract(req, progress, cancel)),
    },
    OpSpec {
        name: "ps4.verify",
        aliases: &[],
        batch_exts: None,
        input_exts: Some(&["zar"]),
        batch_output_dir: None,
        writes_output: false,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(ps4_verify(req, progress, cancel)),
    },
    OpSpec {
        name: "ps5.compress",
        aliases: &[],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        derive_output: Some(|_, basis| crate::zar::folder_zar_path(basis)),
        required_bytes: Some(|_, source, _| input_size(source)),
        run: |req, progress, cancel| Box::pin(ps5_compress(req, progress, cancel)),
    },
    OpSpec {
        name: "ps5.extract",
        aliases: &[],
        batch_exts: None,
        input_exts: Some(&["zar"]),
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(ps5_extract(req, progress, cancel)),
    },
    OpSpec {
        name: "ps5.verify",
        aliases: &[],
        batch_exts: None,
        input_exts: Some(&["zar"]),
        batch_output_dir: None,
        writes_output: false,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(ps5_verify(req, progress, cancel)),
    },
    OpSpec {
        name: "psp.to_iso",
        aliases: &["psp.to-iso"],
        batch_exts: Some(&["pbp", "pkg"]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        derive_output: Some(|_, basis| basis.with_extension("iso")),
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(psp_to_iso(req, progress, cancel)),
    },
    OpSpec {
        name: "psp.extract",
        aliases: &[],
        batch_exts: None,
        input_exts: Some(&["pbp"]),
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(psp_extract(req, progress, cancel)),
    },
    OpSpec {
        name: "psx.to_pbp",
        aliases: &["psx.to-pbp"],
        batch_exts: None,
        input_exts: Some(&["cue", "chd", "m3u"]),
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(psx_to_pbp(req, progress, cancel)),
    },
    OpSpec {
        name: "vita.extract",
        aliases: &[],
        batch_exts: None,
        input_exts: Some(&["pkg"]),
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(vita_extract(req, progress, cancel)),
    },
    OpSpec {
        name: "xbox.convert",
        aliases: &[],
        batch_exts: None,
        input_exts: Some(&["iso"]),
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: Some(|_, source, _| {
            if !source.is_dir() {
                return file_len(source);
            }
            crate::microsoft::xbox::input_total_bytes(source).unwrap_or_else(|_| file_len(source))
        }),
        run: |req, progress, cancel| Box::pin(xbox_convert(req, progress, cancel)),
    },
    OpSpec {
        name: "xbox.extract",
        aliases: &[],
        batch_exts: None,
        input_exts: Some(&["xiso", "iso"]),
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(xbox_extract(req, progress, cancel)),
    },
    OpSpec {
        name: "xenon.compress",
        aliases: &[],
        batch_exts: None,
        input_exts: Some(&["iso"]),
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: Some(|_, source, _| {
            if !source.is_dir() {
                return file_len(source);
            }
            crate::microsoft::xenon::total_input_bytes(source).unwrap_or_else(|_| file_len(source))
        }),
        run: |req, progress, cancel| Box::pin(xenon_compress(req, progress, cancel)),
    },
    OpSpec {
        name: "xenon.extract",
        aliases: &[],
        batch_exts: None,
        input_exts: Some(&["zar"]),
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(xenon_extract(req, progress, cancel)),
    },
    OpSpec {
        name: "xenon.convert",
        aliases: &[],
        batch_exts: Some(&["iso"]),
        input_exts: None,
        batch_output_dir: Some(crate::microsoft::xenon::derive_god_dir),
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(xenon_convert(req, progress, cancel)),
    },
    OpSpec {
        name: "xenon.verify",
        aliases: &[],
        batch_exts: None,
        input_exts: Some(&["zar"]),
        batch_output_dir: None,
        writes_output: false,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(xenon_verify(req, progress, cancel)),
    },
    OpSpec {
        name: "x1z.compress",
        aliases: &[],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: Some(|_, source, cancel| {
            crate::microsoft::x1z::total_input_bytes(source, cancel)
                .unwrap_or_else(|_| file_len(source))
        }),
        run: |req, progress, cancel| Box::pin(x1z_compress(req, progress, cancel)),
    },
    OpSpec {
        name: "x1z.extract",
        aliases: &[],
        batch_exts: None,
        input_exts: Some(&["x1z"]),
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(x1z_extract(req, progress, cancel)),
    },
    OpSpec {
        name: "x1z.verify",
        aliases: &[],
        batch_exts: None,
        input_exts: Some(&["x1z"]),
        batch_output_dir: None,
        writes_output: false,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(x1z_verify(req, progress, cancel)),
    },
    OpSpec {
        name: "patch.apply",
        aliases: &[],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(patch_apply(req, progress, cancel)),
    },
    OpSpec {
        name: "playlist.write",
        aliases: &["playlist"],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(playlist_write(req, progress, cancel)),
    },
    OpSpec {
        name: "dat.verify",
        aliases: &[],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: false,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(dat_verify(req, progress, cancel)),
    },
    OpSpec {
        name: "dat.scan",
        aliases: &[],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: false,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(dat_scan(req, progress, cancel)),
    },
    OpSpec {
        name: "dat.rename",
        aliases: &[],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(dat_rename(req, progress, cancel)),
    },
    OpSpec {
        name: "dat.identify",
        aliases: &[],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: false,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(dat_identify(req, progress, cancel)),
    },
    OpSpec {
        name: "dat.fixdat",
        aliases: &[],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(dat_fixdat(req, progress, cancel)),
    },
    OpSpec {
        name: "hash",
        aliases: &[],
        // Marks the operation recursive; the walk itself is every file.
        batch_exts: Some(&[]),
        input_exts: None,
        batch_output_dir: None,
        writes_output: false,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(hash(req, progress, cancel)),
    },
    OpSpec {
        name: "organize",
        aliases: &[],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: true,
        derive_output: None,
        required_bytes: None,
        run: |req, progress, cancel| Box::pin(organize(req, progress, cancel)),
    },
    OpSpec {
        name: "info",
        aliases: &["info.read"],
        batch_exts: None,
        input_exts: None,
        batch_output_dir: None,
        writes_output: false,
        derive_output: None,
        required_bytes: None,
        run: |req, _progress, cancel| Box::pin(info(req, cancel)),
    },
];

/// Bytes a merge or bundle writes: the combined size of every input path,
/// since the output reproduces its inputs verbatim.
fn inputs_total_len(req: &RunRequest) -> u64 {
    req.options
        .inputs
        .iter()
        .flatten()
        .map(|input| match input {
            WupTitleInputOption::Path(path) | WupTitleInputOption::Object { path, .. } => {
                file_len(path)
            }
        })
        .sum()
}

/// Bytes a pack reads: every input file, or every file under an input folder.
fn pack_required_bytes(req: &RunRequest, source: &Path) -> u64 {
    if let Some(inputs) = &req.options.inputs {
        inputs
            .iter()
            .map(|input| match input {
                WupTitleInputOption::Path(path) | WupTitleInputOption::Object { path, .. } => {
                    input_size(path)
                }
            })
            .sum()
    } else {
        input_size(source)
    }
}

impl OpSpec {
    fn input_exts(&self) -> &'static [&'static str] {
        self.input_exts.or(self.batch_exts).unwrap_or(&[])
    }
}

pub(crate) fn find_op(operation: &str) -> Option<&'static OpSpec> {
    OPS.iter()
        .find(|op| op.name == operation || op.aliases.contains(&operation))
}

/// Every dispatchable operation name, canonical names and aliases alike.
pub(crate) fn operation_names() -> &'static [&'static str] {
    static NAMES: std::sync::LazyLock<Vec<&'static str>> = std::sync::LazyLock::new(|| {
        OPS.iter()
            .flat_map(|op| std::iter::once(op.name).chain(op.aliases.iter().copied()))
            .collect()
    });
    NAMES.as_slice()
}

/// The console whose keys `operation` (a canonical op name) uses, so a
/// `keys` file holding only another console's keys is refused.
pub(crate) fn console_of(operation: &str) -> Option<crate::keys::console::Console> {
    use crate::keys::console::Console;
    match operation.split_once('.')?.0 {
        "ctr" => Some(Console::N3ds),
        "ntr" => Some(Console::Nds),
        "rvl" | "rvz" => Some(Console::Wii),
        "wup" => Some(Console::WiiU),
        "ps4" => Some(Console::Ps4),
        "psp" | "psx" => Some(Console::Psp),
        "xenon" => Some(Console::Xbox360),
        _ => None,
    }
}

/// Loads the console keys `op` uses from `options.keys` or a search beside
/// the input. Each note about a file it skipped is shown once per run.
async fn prepare_console_keys(
    req: &RunRequest,
    op: &'static OpSpec,
    progress: &dyn ProgressReporter,
) -> Result<()> {
    // nx and nx2 operations use only the Switch keyset: their own loader
    // finds it, and a dry run plans past a missing one.
    if op.name.starts_with("nx.") || op.name.starts_with("nx2.") {
        return Ok(());
    }
    let keys = req.options.keys.clone();
    let basis = req
        .ctx
        .key_basis
        .clone()
        .or_else(|| req.input.clone())
        .or_else(|| first_wup_input(req));
    // These read whatever the input turns out to be, Switch titles too.
    let takes_prod_keys = matches!(
        op.name
            .split_once('.')
            .map_or(op.name, |(family, _)| family),
        "organize" | "info" | "dat"
    );
    let notes = tokio::task::spawn_blocking(move || {
        use crate::keys::console::{prepare_any_noted, prepare_noted};
        if takes_prod_keys {
            prepare_any_noted(keys.as_deref(), basis.as_deref())
        } else {
            prepare_noted(keys.as_deref(), basis.as_deref(), console_of(op.name))
        }
    })
    .await??;
    for note in notes {
        let first = req
            .ctx
            .key_notes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(note.clone());
        if first {
            progress.warn(&note);
        }
    }
    Ok(())
}

pub(crate) async fn run_single_request(
    mut req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let Some(op) = find_op(&req.operation) else {
        let other = &req.operation;
        return Err(invalid_arg(format!("unknown operation {other:?}")));
    };
    if op.name == "info"
        && let Some(note) =
            crate::keys::console::reroute_disc_key(&mut req.options.keys, &mut req.options.key)
    {
        progress.warn(&note);
    }
    prepare_console_keys(&req, op, progress).await?;
    if req.options.delete_source != Some(true) {
        return (op.run)(req, progress, cancel).await;
    }
    // A queue of single runs reaches each split part after the first
    // part's run deleted the set.
    if let Some(input) = &req.input
        && super::release::is_released_part(input)
    {
        let reason = super::release::RELEASED_PART;
        return Ok(skipped_already_done(input, op.name, reason, &reason));
    }
    req.ctx.output_claim = Some(Default::default());
    let mut release = req.clone();
    if op.name == "ps5.compress"
        && !req.dry_run
        && let Some(input) = req.input.clone()
    {
        // Without a listing the release keeps the folder, so an error here
        // must not fail a run that skips its output.
        let listed = tokio::task::spawn_blocking(move || {
            crate::sony::ps5::is_game_folder(&input)
                .then(|| super::release::list_folder(&input).ok())
                .flatten()
        })
        .await?;
        release.ctx.listed_folder = listed.map(std::sync::Arc::new);
    }
    let mut response = (op.run)(req, progress, cancel.clone()).await?;
    super::release::release_after(
        &release,
        op.name,
        op.input_exts(),
        &mut response,
        progress,
        &cancel,
    )
    .await?;
    Ok(response)
}

pub(crate) async fn run_batch_request(
    mut req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let root = required_input(&req)?;
    let op = find_op(&req.operation)
        .ok_or_else(|| invalid_arg(format!("unknown operation {:?}", req.operation)))?;
    if matches!(op.name, "xenon.convert" | "ctr.gba_to_cia") && req.options.title.is_some() {
        return Err(invalid_arg("title cannot be combined with recursive"));
    }
    if op.name == "ctr.gba_to_cia" && req.options.title_id.is_some() {
        return Err(invalid_arg("title_id cannot be combined with recursive"));
    }
    let is_game_folder = match op.name {
        "ps3.compress" => crate::sony::ps3::is_disc_folder(&root),
        "ps5.compress" => crate::sony::ps5::is_game_folder(&root),
        _ => false,
    };
    // A recursive run staged onto a single file, or onto the folder of one
    // game, still processes that input, and directory-output ops still name
    // the output the batch way so one file and a folder run agree on the
    // layout. An explicit `output` stays, and an output template names the
    // folder itself.
    if !root.is_dir() || is_game_folder {
        if let Some(derive) = op.batch_output_dir
            && req.output.is_none()
            && req.options.output_template.is_none()
        {
            req.output = Some(batch_dir_output(
                derive,
                &root,
                req.options.output_dir.clone(),
            ));
        }
        return run_single_request(req, progress, cancel).await;
    }
    // Each file searches only its own folder, so a key file at the root of
    // the scan is loaded here.
    prepare_console_keys(&req, op, progress).await?;
    // A CDN dump is a tree of title directories, not of files, so its batch
    // form enumerates the subdirectories instead of scanning for extensions,
    // plus the archives beside them that each hold a title.
    let (files, wanted) = if super::organize::cdn::op_platform(op.name).is_some() {
        let scan_root = root.clone();
        let scan_cancel = cancel.clone();
        let files = tokio::task::spawn_blocking(move || -> Result<Vec<_>> {
            let mut files = immediate_subdirs(&scan_root)?
                .into_iter()
                .map(crate::util::CollectedInput::plain)
                .collect::<Vec<_>>();
            let archives = crate::util::fs::collect_files_with_exts(
                &scan_root,
                crate::util::ARCHIVE_EXTS,
                Some(1),
                &scan_cancel,
            )
            .with_context(|| format!("scanning {}", scan_root.display()))?;
            // An archive's basis is the folder it stands for, so `Game.zip`
            // and `Game/` claim the same output.
            files.extend(
                archives
                    .into_iter()
                    .filter(|path| {
                        crate::util::archive::kind_of(path).is_some()
                            && !crate::util::archive::is_rar_continuation(path)
                    })
                    .map(|path| crate::util::CollectedInput {
                        output_basis: path.with_file_name(crate::util::archive::strip_archive_ext(
                            path.file_name().unwrap_or_default(),
                        )),
                        path,
                        selection: None,
                        unreadable: None,
                    }),
            );
            Ok(files)
        })
        .await??;
        (files, "title directories or archives".to_string())
    } else if op.name == "nx.merge" {
        // Each game is a folder of its base, updates and DLC, so the batch
        // enumerates game folders; max_depth applies inside each game.
        if req.options.inputs.is_some() {
            return Err(invalid_arg("inputs cannot be combined with recursive"));
        }
        let scan_root = root.clone();
        let output_dir = req.options.output_dir.clone();
        let max_depth = req.options.max_depth;
        let scan_cancel = cancel.clone();
        let files = tokio::task::spawn_blocking(move || -> Result<Vec<_>> {
            // An output directory inside the base holds merged outputs, not
            // a game. One that does not exist yet cannot be a subfolder.
            let output_dir = output_dir.and_then(|dir| FileIdentity::probe(&dir).ok());
            let scan = game_scan(max_depth);
            let mut games = Vec::new();
            for dir in immediate_subdirs(&scan_root)? {
                // A link could point anywhere, the base's own parent included.
                if dir.is_symlink()
                    || (output_dir.is_some() && FileIdentity::probe(&dir).ok() == output_dir)
                {
                    continue;
                }
                // An NSP or XCI by name makes a game without opening any
                // archive; otherwise only an archive that holds one does.
                let found = crate::util::fs::collect_files_with_exts(
                    &dir,
                    scan.exts,
                    scan.max_depth,
                    &scan_cancel,
                )
                .and_then(|plain| {
                    if !plain.is_empty() {
                        return Ok(true);
                    }
                    crate::util::collect_input_entries(&dir, &scan, &scan_cancel)
                        .map(|entries| entries.iter().any(|entry| entry.unreadable.is_none()))
                });
                match found {
                    Ok(true) => games.push(crate::util::CollectedInput::plain(dir)),
                    Ok(false) => {}
                    Err(_) if scan_cancel.is_cancelled() => return Err(Cancelled.into()),
                    // A folder the run cannot read is skipped, not a game
                    // that fails.
                    Err(err) => games.push(crate::util::CollectedInput {
                        output_basis: dir.clone(),
                        path: dir,
                        selection: None,
                        unreadable: Some(err.to_string()),
                    }),
                }
            }
            Ok(games)
        })
        .await??;
        (files, "game folders with NSP or XCI files".to_string())
    } else if matches!(op.name, "ps3.compress" | "ps5.compress") {
        // A game is a folder here too, at any depth.
        let (find, wanted): (fn(&Path, _, &_) -> _, _) = match op.name {
            "ps3.compress" => (crate::sony::ps3::find_disc_folders, "PS3 disc folders"),
            _ => (crate::sony::ps5::find_game_folders, "PS5 game folders"),
        };
        let scan_root = root.clone();
        let max_depth = req.options.max_depth;
        let scan_cancel = cancel.clone();
        let files = tokio::task::spawn_blocking(move || find(&scan_root, max_depth, &scan_cancel))
            .await?
            .with_context(|| format!("scanning {}", root.display()))?;
        let files = files
            .into_iter()
            .map(crate::util::CollectedInput::plain)
            .collect::<Vec<_>>();
        (files, wanted.to_string())
    } else if op.name == "hash" {
        // Hashing is the CLI's plain digest walk: every file hashes as
        // itself, and an archive through the member the hash operation
        // would convert (raw bytes when it holds none).
        let scan_root = root.clone();
        let scan_cancel = cancel.clone();
        let files = tokio::task::spawn_blocking(move || {
            crate::util::fs::collect_all_files(&scan_root, req.options.max_depth, &scan_cancel)
        })
        .await?
        .with_context(|| format!("scanning {}", root.display()))?;
        let files = files
            .into_iter()
            .map(crate::util::CollectedInput::plain)
            .collect::<Vec<_>>();
        (files, "files".to_string())
    } else {
        let exts = batch_exts(&req.operation)?;
        // A fix rewrites the .chd in place, so an archive member is never a
        // fixable input and the walk collects plain files only.
        let plain_only = op.name == "chd.verify" && req.options.fix.unwrap_or(false);
        let scan_root = root.clone();
        let scan_cancel = cancel.clone();
        let files = tokio::task::spawn_blocking(move || {
            if plain_only {
                crate::util::fs::collect_files_with_exts(
                    &scan_root,
                    exts,
                    req.options.max_depth,
                    &scan_cancel,
                )
                .map(|files| {
                    files
                        .into_iter()
                        .map(crate::util::CollectedInput::plain)
                        .collect::<Vec<_>>()
                })
            } else {
                crate::util::collect_input_entries(
                    &scan_root,
                    &crate::util::InputScan {
                        exts,
                        member_exts: Some(op.input_exts()),
                        max_depth: req.options.max_depth,
                        skip_unpacked_twins: op.writes_output,
                    },
                    &scan_cancel,
                )
            }
        })
        .await?
        .with_context(|| format!("scanning {}", root.display()))?;
        (files, format!("files with extensions {}", exts.join(", ")))
    };
    if files.is_empty() {
        return Err(invalid_arg(format!(
            "no {wanted} found in {}",
            root.display()
        )));
    }

    // Directory-output children preflight their own output directory, a
    // skipped single-title container must not count against the free space,
    // and neither does an unreadable archive, which is never processed.
    if op.writes_output
        && op.batch_output_dir.is_none()
        && !req.dry_run
        && !req.options.skip_space_check.unwrap_or(false)
    {
        let mut required = 0;
        for entry in files.iter().filter(|entry| entry.unreadable.is_none()) {
            required += required_bytes(op, &req, &entry.path, &cancel).await;
        }
        preflight_space(req.options.output_dir.as_deref().unwrap_or(&root), required)?;
    }
    // Children inherit the scope through `req.clone()`: a bin two sheets
    // share goes with the last of them, and emptied folders are pruned once
    // every child ran.
    let release = match req.options.delete_source {
        Some(true) => Some(std::sync::Arc::new(ReleaseScope::batch(
            &root,
            files.iter().map(|collected| collected.path.as_path()),
        )?)),
        _ => None,
    };
    req.ctx.release = release.clone();
    // Templated names are not predictable from the walk, so the children
    // check what each resolves against the walked inputs and the names
    // earlier children took, before anything is written.
    if req.options.output_template.is_some() {
        let mut batch = TemplatedBatch {
            folder_ids: HashSet::new(),
            input_ids: HashSet::new(),
            locations: BTreeSet::new(),
            claimed: overwrites(conflict_policy(&req)).then(Default::default),
        };
        for collected in &files {
            let id = FileIdentity::probe(&collected.path).ok();
            if collected.path.is_dir() {
                batch.folder_ids.extend(id.clone());
            }
            batch.input_ids.extend(id);
            batch.locations.insert(entry_location(&collected.path));
            batch.locations.insert(real_layout(&collected.path));
        }
        req.ctx.templated = Some(std::sync::Arc::new(batch));
    }

    let started = Instant::now();
    progress.batch_start(
        files.len() as u64,
        files.iter().map(|p| file_len(&p.path)).sum(),
    );
    let mut records = Vec::new();
    let mut plans = Vec::new();
    let mut hashes = Vec::new();
    let child_options = child_options(&req.options);
    // Two children that would write the same output must not both run: the
    // first one that succeeds (or is planned, or finds the output already
    // there) holds it and later ones become skipped records. A plain file
    // beats an archive, the way the unpacked-twin rule does. Under `rename`
    // the second child gets its own name, and an output template places
    // outputs somewhere the default name does not predict, so neither
    // claims anything.
    let claims = op.writes_output
        && req.options.output_template.is_none()
        && conflict_policy(&req).is_ok_and(|policy| policy != ConflictPolicy::Rename);
    // An archive whose output a plain file also derives runs after every
    // plain file, so the plain file's outcome decides: a plain file that
    // fails or writes nothing leaves the output free for the archive.
    let mut files = if claims {
        let plain_keys: std::collections::HashSet<String> = files
            .iter()
            .filter(|collected| !crate::util::is_archive_path(&collected.path))
            .filter_map(|collected| {
                batch_output_key(op, &req.options, &collected.path, &collected.output_basis)
            })
            .collect();
        let (late, mut ordered): (Vec<_>, Vec<_>) = files.into_iter().partition(|collected| {
            crate::util::is_archive_path(&collected.path)
                && batch_output_key(op, &req.options, &collected.path, &collected.output_basis)
                    .is_some_and(|key| plain_keys.contains(&key))
        });
        ordered.extend(late);
        ordered
    } else {
        files
    };
    // Under `overwrite` a walked input must be read before a same-format
    // output replaces it. Cross-format conversions must keep the original
    // even after reading it: converting back cannot restore every field, and
    // nothing brings back a removed partition.
    // Other policies keep or verify an existing output themselves
    // (`overwrite-invalid` may repair one), so they are left alone.
    let guard_walked =
        claims && conflict_policy(&req).is_ok_and(|p| p == ConflictPolicy::Overwrite);
    let canonical_root = guard_walked.then(|| root.canonicalize()).transpose()?;
    let guarded = |path: &Path| {
        canonical_root.as_ref().map(|canonical| {
            canonical.join(
                path.strip_prefix(&root)
                    .expect("walked inputs and output bases sit under the root"),
            )
        })
    };
    let walked: HashMap<String, PathBuf> = if guard_walked {
        files
            .iter()
            .map(|collected| {
                (
                    guarded(&collected.path)
                        .expect("walked inputs are guarded")
                        .to_string_lossy()
                        .to_lowercase(),
                    collected.path.clone(),
                )
            })
            .collect()
    } else {
        HashMap::new()
    };
    // Compare canonical paths, but keep the user's spelling in child requests
    // and reports. A directory that does not exist contains no walked inputs.
    let guard_dir = guard_walked
        .then(|| {
            req.options
                .output_dir
                .as_ref()
                .map(|dir| dir.canonicalize().unwrap_or_else(|_| dir.clone()))
        })
        .flatten();
    if guard_walked {
        let dest_of: Vec<Option<String>> = files
            .iter()
            .map(|collected| {
                let input = guarded(&collected.path).expect("walked inputs are guarded");
                let basis = guarded(&collected.output_basis).expect("output bases are guarded");
                let own = basis.to_string_lossy().to_lowercase();
                batch_output_key(op, &req.options, &input, &basis)
                    .map(|key| {
                        batch_destination(
                            &key,
                            mirrored_output_dir(
                                &req.options,
                                guard_dir.as_deref(),
                                &root,
                                &collected.path,
                            )
                            .as_deref(),
                        )
                    })
                    .filter(|dest| Path::new(dest).extension() == Path::new(&own).extension())
            })
            .collect();
        let index: HashMap<String, usize> = files
            .iter()
            .enumerate()
            .map(|(i, collected)| {
                (
                    guarded(&collected.path)
                        .expect("walked inputs are guarded")
                        .to_string_lossy()
                        .to_lowercase(),
                    i,
                )
            })
            .collect();
        fn readers_first(
            i: usize,
            dest_of: &[Option<String>],
            index: &HashMap<String, usize>,
            slots: &mut [Option<crate::util::CollectedInput>],
            out: &mut Vec<crate::util::CollectedInput>,
        ) {
            let Some(collected) = slots[i].take() else {
                return;
            };
            if let Some(dest) = dest_of[i].as_deref()
                && let Some(&j) = index.get(dest)
                && j != i
            {
                readers_first(j, dest_of, index, slots, out);
            }
            out.push(collected);
        }
        let mut ordered = Vec::with_capacity(files.len());
        let mut slots: Vec<_> = files.into_iter().map(Some).collect();
        for i in 0..slots.len() {
            readers_first(i, &dest_of, &index, &mut slots, &mut ordered);
        }
        files = ordered;
    }
    let mut claimed: HashMap<String, String> = HashMap::new();
    // Walked inputs whose child finished (planned, converted, or failed):
    // once read, a later same-format child may write over them.
    let mut consumed: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut unreadable_skips = 0usize;
    // A cancel still prunes the folders the finished children emptied.
    let mut stopped = None;
    for collected in files {
        let input = collected.path;
        let selection = collected.selection;
        if cancel.is_cancelled() {
            stopped = Some(Cancelled.into());
            break;
        }
        // An archive the walk could not list, and whose name claims no
        // scanned extension, is a skipped row for an operation that writes
        // output, so one corrupt file does not fail the run, and a failed
        // row for a verify operation, which exists to catch exactly that.
        if let Some(reason) = collected.unreadable {
            let status = if op.writes_output {
                FileStatus::Skipped
            } else {
                FileStatus::Failed
            };
            unreadable_skips += usize::from(status == FileStatus::Skipped);
            let record = ReportRecord::new(ReportRecordInput {
                input_path: input.display().to_string(),
                output_path: String::new(),
                operation: planned_verb(&req.operation, req.dry_run),
                status,
                input_bytes: file_len(&input),
                output_bytes: 0,
                elapsed_ms: 0,
                error: Some(reason),
            });
            progress.row(&RunRow::Record(record.clone()));
            records.push(record);
            progress.batch_advance(file_len(&input));
            continue;
        }
        // A file an earlier child deleted with its own set (a split part,
        // a track its sheet covered) was converted with that set.
        if let Some(scope) = &release
            && scope.is_released(&input).await
        {
            let reason = if req.dry_run {
                super::release::PLANNED_PART
            } else {
                super::release::RELEASED_PART
            };
            let record = ReportRecord::new(ReportRecordInput {
                input_path: input.display().to_string(),
                output_path: String::new(),
                operation: planned_verb(&req.operation, req.dry_run),
                status: FileStatus::Skipped,
                input_bytes: 0,
                output_bytes: 0,
                elapsed_ms: 0,
                error: Some(reason.to_string()),
            });
            progress.row(&RunRow::Record(record.clone()));
            records.push(record);
            progress.batch_advance(0);
            continue;
        }
        // Read before the child runs: a deleted source has no size after.
        let input_len = file_len(&input);
        let mut new_records = Vec::new();
        let guard_input = guarded(&input);
        let guard_basis = guarded(&collected.output_basis);
        let key = claims
            .then(|| {
                batch_output_key(
                    op,
                    &req.options,
                    guard_input.as_deref().unwrap_or(&input),
                    guard_basis.as_deref().unwrap_or(&collected.output_basis),
                )
            })
            .flatten();
        // A destination equal to the child's own basis is not another input
        // (an archive's basis is its member's name beside the archive).
        let own = guard_basis
            .as_ref()
            .map(|basis| basis.to_string_lossy().to_lowercase());
        let destination = key.as_ref().filter(|_| guard_walked).map(|key| {
            batch_destination(
                key,
                mirrored_output_dir(&req.options, guard_dir.as_deref(), &root, &input).as_deref(),
            )
        });
        let duplicate = key.as_ref().and_then(|key| {
            claimed
                .get(key)
                .cloned()
                .map(|winner| format!("{SAME_OUTPUT_AS}{winner}"))
                .or_else(|| {
                    destination
                        .as_ref()
                        .filter(|dest| {
                            walked.contains_key(*dest)
                                && own.as_ref() != Some(*dest)
                                && (!consumed.contains(*dest)
                                    || removes_partitions(&req.options)
                                    || Path::new(dest).extension()
                                        != own.as_deref().and_then(|own| Path::new(own).extension()))
                        })
                        .map(|dest| {
                            format!(
                                "its output is another input of this run that cannot be replaced: {}",
                                walked[dest].display()
                            )
                        })
                })
        });
        let mut holds_output = false;
        match duplicate {
            Some(reason) => {
                new_records.push(ReportRecord::new(ReportRecordInput {
                    input_path: input.display().to_string(),
                    output_path: String::new(),
                    operation: planned_verb(&req.operation, req.dry_run),
                    status: FileStatus::Skipped,
                    input_bytes: file_len(&input),
                    output_bytes: 0,
                    elapsed_ms: 0,
                    error: Some(reason),
                }));
            }
            None => {
                let mut child = req.clone();
                child.input = Some(input.clone());
                child.ctx.archive_selection = selection;
                child.output = None;
                child.options = child_options.clone();
                child.options.output_dir = mirrored_output_dir(
                    &req.options,
                    req.options.output_dir.as_deref(),
                    &root,
                    &input,
                );
                // A template names each child's folder under the plain
                // output directory.
                if let Some(derive) = op.batch_output_dir
                    && req.options.output_template.is_none()
                {
                    child.output = Some(batch_dir_output(
                        derive,
                        &input,
                        child.options.output_dir.take(),
                    ));
                }
                match run_single_request(child, progress, cancel.clone()).await {
                    Ok(mut response) => {
                        match response.data.take() {
                            Some(RunData::Plan(line)) if req.dry_run => {
                                progress.row(&RunRow::Plan(line.clone()));
                                plans.push(line);
                            }
                            // The child streamed these lines itself.
                            Some(RunData::Plans(data)) if req.dry_run => {
                                plans.extend(data.plans);
                            }
                            Some(RunData::Hash(digests)) => {
                                let row = HashRow {
                                    path: input.clone(),
                                    digests,
                                };
                                progress.row(&RunRow::Hash(row.clone()));
                                hashes.push(row);
                            }
                            _ => {}
                        }
                        // A skip that names no output (already in the target
                        // format) leaves the default output free.
                        holds_output = response.records.is_empty()
                            || response.records.iter().any(|record| {
                                record.status != FileStatus::Skipped
                                    || !record.output_path.is_empty()
                            });
                        if response.records.is_empty() {
                            new_records.push(ReportRecord::new(ReportRecordInput {
                                input_path: input.display().to_string(),
                                output_path: String::new(),
                                operation: planned_verb(&req.operation, req.dry_run),
                                status: FileStatus::Ok,
                                input_bytes: file_len(&input),
                                output_bytes: 0,
                                elapsed_ms: 0,
                                error: None,
                            }));
                        } else {
                            new_records.append(&mut response.records);
                        }
                    }
                    Err(_) if cancel.is_cancelled() => {
                        stopped = Some(Cancelled.into());
                        break;
                    }
                    Err(err) if is_cancelled_error(&err) => {
                        stopped = Some(err);
                        break;
                    }
                    // An existing output under `on_conflict error` skips that file and
                    // leaves the run passing, the way the CLI's batches always did.
                    Err(err) if OutputExists::in_chain(&err) => {
                        holds_output = true;
                        progress.warn(&err.to_string());
                        new_records.push(ReportRecord::new(ReportRecordInput {
                            input_path: input.display().to_string(),
                            output_path: String::new(),
                            operation: planned_verb(&req.operation, req.dry_run),
                            status: FileStatus::Skipped,
                            input_bytes: file_len(&input),
                            output_bytes: 0,
                            elapsed_ms: 0,
                            error: Some(err.to_string()),
                        }));
                    }
                    Err(err) => new_records.push(ReportRecord::new(ReportRecordInput {
                        input_path: input.display().to_string(),
                        output_path: String::new(),
                        operation: planned_verb(&req.operation, req.dry_run),
                        status: FileStatus::Failed,
                        input_bytes: file_len(&input),
                        output_bytes: 0,
                        elapsed_ms: 0,
                        error: Some(err.to_string()),
                    })),
                }
                if let Some(input) = guard_input {
                    consumed.insert(input.to_string_lossy().to_lowercase());
                }
            }
        }
        if holds_output && let Some(key) = key {
            claimed.insert(key, input.display().to_string());
        }
        for record in new_records {
            progress.row(&RunRow::Record(record.clone()));
            records.push(record);
        }
        progress.batch_advance(input_len);
    }
    if let Some(scope) = &release {
        scope.finish(progress).await?;
    }
    if let Some(err) = stopped {
        return Err(err);
    }

    let totals = totals_for_records(&records, elapsed_ms(started));
    let status = if totals.failed == 0 {
        RunStatus::Ok
    } else if totals.ok == 0 && totals.skipped == unreadable_skips {
        RunStatus::Failed
    } else {
        RunStatus::PartialFailure
    };
    Ok(RunResponse {
        schema: RUN_SCHEMA,
        ok: status == RunStatus::Ok,
        status: status.as_i32(),
        code: status.code().to_string(),
        message: batch_message(&totals),
        details: None,
        totals: Some(totals),
        records,
        events: Vec::new(),
        data: if !plans.is_empty() {
            Some(RunData::Plans(RunPlansData { plans }))
        } else if !hashes.is_empty() {
            Some(RunData::Hashes(hashes))
        } else {
            None
        },
    })
}

/// Every immediate subdirectory of `root` that is not OS junk, sorted: the
/// CDN title directories of a recursive `ctr.cdn_to_cia`, `wup.cdn_to_wua`
/// or `rvl.cdn_to_wad` run and the game folder candidates of a recursive
/// `nx.merge` run.
fn immediate_subdirs(root: &Path) -> Result<Vec<PathBuf>> {
    let mut dirs = std::fs::read_dir(root)
        .with_context(|| format!("scanning {}", root.display()))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_none_or(|name| !crate::util::fs::is_os_junk_dir(name))
        })
        .collect::<Vec<_>>();
    dirs.sort();
    Ok(dirs)
}

pub(crate) async fn cso_compress(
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
            operation: "cso.compress",
            verify: OutputVerify::Cso,
        },
        cancel,
        |input, output, cancel| async move {
            let opts = CsoCompressOptions {
                format,
                block_size: req.options.block_size,
                force: true,
            };
            crate::cso::compress_to_cso(progress, input, output, opts, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn cso_decompress(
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
            operation: "cso.decompress",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            crate::cso::decompress_from_cso(progress, input, output, true, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn cso_verify(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let resolved = stage_input(&input, "cso.verify", &cancel).await?;
    let source = staged_path(&resolved, &input);
    crate::cso::verify_cso(
        progress,
        source.to_path_buf(),
        req.options.full.unwrap_or(true),
        cancel,
    )
    .await?;
    Ok(RunResponse::ok("CSO verification passed.", None))
}

pub(crate) async fn chd_compress(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let req = &req;
    let input = required_input(req)?;
    let basis = key_basis(req, &input).to_path_buf();
    convert_op(
        progress,
        req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| basis.with_extension("chd"),
            operation: "chd.compress",
            verify: OutputVerify::Chd,
        },
        cancel,
        |source, output, cancel| async move {
            let mut opts = chd_options(req)?;
            // Without --decrypt the key still checks a 3k3y image whose
            // watermark would be zeroed.
            opts.ps3_key = Some(crate::sony::ps3::Ps3KeySource::new(
                &basis,
                &source,
                req.options.key.clone(),
            ));
            opts.decrypt = req.options.decrypt.unwrap_or(false);
            let mode = disc_mode(req.options.mode.as_deref())?;
            crate::disc::chd::convert_disc_to_chd(progress, source, output, mode, opts, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

/// Refuses a CHD header a migration would reject: not a CHD at all, already
/// v5, or a version this tool does not read (0, or newer than 5).
fn chd_migrate_header_gate(head: &[u8]) -> Result<()> {
    let Some(head) = head.get(..16).filter(|head| &head[0..8] == b"MComprHD") else {
        anyhow::bail!("input is not a CHD image");
    };
    match u32::from_be_bytes([head[12], head[13], head[14], head[15]]) {
        5 => Err(ChdError::ChdAlreadyV5.into()),
        0 | 6.. => Err(ChdError::UnsupportedChdVersion.into()),
        _ => Ok(()),
    }
}

pub(crate) async fn chd_migrate(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let req = &req;
    let input = required_input(req)?;
    // A migrated CHD keeps the .chd extension, so the derived name carries a
    // v5 infix to stay off its own source. The member's header proves it is
    // a pre-v5 CHD before anything is staged or planned.
    let mut selection = None;
    if crate::util::is_archive_path(&input) {
        let probe_input = input.clone();
        let probe_cancel = cancel.clone();
        let probed = tokio::task::spawn_blocking(move || {
            crate::util::archive::probe_with_head(&probe_input, &["chd"], 16, &probe_cancel)
        })
        .await??;
        if let Some((picked, head)) = probed {
            if let Some(head) = head {
                chd_migrate_header_gate(&head)?;
            }
            selection = Some(picked);
        }
    } else if req.dry_run {
        // The real run gates inside the lib; a dry run applies the same
        // header check so a plain v5 CHD is not planned as a write.
        let mut head = Vec::with_capacity(16);
        std::io::Read::read_to_end(
            &mut std::io::Read::take(std::fs::File::open(&input)?, 16),
            &mut head,
        )?;
        chd_migrate_header_gate(&head)?;
    }
    convert_op_with_selection(
        progress,
        req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| crate::disc::chd::migrated_chd_path(basis),
            operation: "chd.migrate",
            verify: OutputVerify::Chd,
        },
        selection,
        cancel,
        |input, output, cancel| async move {
            crate::disc::chd::migrate_chd_to_v5(progress, input, output, chd_options(req)?, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn chd_extract(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let req = &req;
    let input = required_input(req)?;
    // The derived extension comes from the staged source, not the output
    // basis: an archive's basis names a file that does not exist yet.
    convert_op(
        progress,
        req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, source| basis.with_extension(chd_extract_ext(source)),
            operation: "chd.extract",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            crate::disc::chd::extract_from_chd(
                progress,
                input,
                output,
                req.options.parent.clone(),
                cancel,
            )
            .await
            .map_err(anyhow::Error::from)
        },
    )
    .await
}

/// Derived output extension: DVD restores `.iso`, CD `.cue` beside its `.bin`.
/// LaserDisc and unreadable inputs get no extension here; `chd_extract_target`
/// rejects them before planning.
fn chd_extract_ext(input: &Path) -> &'static str {
    crate::disc::chd::reader::open_chd_sync(input)
        .and_then(|handle| crate::disc::chd::extract::extract_ext(handle.flavor()))
        .unwrap_or("")
}

/// An explicit path keeps its extension or gets the missing mode extension;
/// a contradicting extension is refused. A derived name appends it unless present.
/// A target or any CD track bin resolving to the input is rejected as an invalid argument.
fn chd_extract_target(
    output: PathBuf,
    source: &Path,
    input: &Path,
    explicit: bool,
) -> Result<PathBuf> {
    let flavor = crate::disc::chd::reader::open_chd_sync(source)
        .map_err(|err| anyhow::anyhow!("opening {}: {err}", source.display()))?
        .flavor();
    let ext = crate::disc::chd::extract::extract_ext(flavor)?;
    let target = if explicit {
        if output.is_dir() {
            return Err(invalid_arg(format!(
                "{} is a directory; set output_dir (--output-dir <DIR>) to extract into it",
                output.display()
            )));
        }
        crate::disc::chd::extract::extract_target(flavor, output).map_err(|err| match err {
            ChdError::CdExtractNeedsCue(_) | ChdError::DvdExtractNeedsImage(_) => {
                invalid_arg(err.to_string())
            }
            _ => err.into(),
        })?
    } else if output
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case(ext))
    {
        output
    } else {
        let mut output = output.into_os_string();
        output.push(".");
        output.push(ext);
        output.into()
    };
    if let Ok(input_identity) = FileIdentity::probe(input) {
        let bins = (flavor == crate::disc::chd::reader::ChdFlavor::Cd)
            .then(|| crate::disc::chd::extract::possible_track_bins(&target));
        for candidate in std::iter::once(std::borrow::Cow::Borrowed(target.as_path()))
            .chain(bins.into_iter().flatten().map(std::borrow::Cow::Owned))
        {
            if FileIdentity::probe(&candidate).is_ok_and(|identity| identity == input_identity) {
                return Err(invalid_arg(format!(
                    "{} is the input file; extracting would overwrite it",
                    candidate.display()
                )));
            }
        }
    }
    Ok(target)
}

pub(crate) async fn chd_verify(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let fix = req.options.fix.unwrap_or(false);
    if fix && crate::util::is_archive_path(&input) {
        return Err(invalid_arg("fix needs a plain .chd, not an archive"));
    }
    // A dry run verifies read-only: it never rewrites the header.
    let fix = fix && !req.dry_run;
    let resolved = stage_input(&input, "chd.verify", &cancel).await?;
    let source = staged_path(&resolved, &input);
    crate::disc::chd::verify_chd(
        progress,
        source.to_path_buf(),
        req.options.parent.clone(),
        fix,
        cancel,
    )
    .await?;
    Ok(RunResponse::ok("CHD verification passed.", None))
}

pub(crate) async fn cso_to_chd(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let req = &req;
    let input = required_input(req)?;
    convert_op(
        progress,
        req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| basis.with_extension("chd"),
            operation: "cso.to_chd",
            verify: OutputVerify::Chd,
        },
        cancel,
        |input, output, cancel| async move {
            let opts = chd_options(req)?;
            crate::pipeline::cso_to_chd(
                progress,
                input,
                output,
                disc_mode(req.options.mode.as_deref())?,
                opts,
                cancel,
            )
            .await
        },
    )
    .await
}

pub(crate) async fn chd_to_cso(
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
            operation: "chd.to_cso",
            verify: OutputVerify::Cso,
        },
        cancel,
        |input, output, cancel| async move {
            let opts = CsoCompressOptions {
                format,
                block_size: req.options.block_size,
                force: true,
            };
            crate::pipeline::chd_to_cso(progress, input, output, opts, cancel).await
        },
    )
    .await
}

pub(crate) async fn rvz_compress(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let req = &req;
    let input = required_input(req)?;
    convert_op(
        progress,
        req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| crate::nintendo::disc::rvz::derive_rvz_path(basis),
            operation: &req.operation,
            verify: OutputVerify::Rvz,
        },
        cancel,
        |input, output, cancel| async move {
            crate::nintendo::disc::rvz::compress_disc(
                &input,
                &output,
                rvz_options(req),
                progress,
                cancel,
            )
            .await
            .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) fn resolve_convert_target(req: &RunRequest) -> Result<DiscFormat> {
    let formats = if req.operation == "dol.convert" {
        "iso, gcz, rvz"
    } else {
        "iso, wbfs, gcz, wia, rvz"
    };
    let specified = req
        .options
        .format
        .as_deref()
        .map(|format| {
            format.parse::<DiscFormat>().map_err(|_| {
                invalid_arg(format!(
                    "invalid format {format:?}; expected one of {formats}"
                ))
            })
        })
        .transpose()?;
    let extension = req.output.as_deref().and_then(DiscFormat::from_extension);
    if let (Some(format), Some(extension)) = (specified, extension)
        && format != extension
    {
        return Err(invalid_arg(format!(
            "--format {} disagrees with output extension .{}",
            format.extension(),
            extension.extension()
        )));
    }
    let format = specified.or(extension).unwrap_or(DiscFormat::Iso);
    if req.operation == "dol.convert" && matches!(format, DiscFormat::Wbfs | DiscFormat::Wia) {
        return Err(invalid_arg(
            "use rvl convert for Wii disc images (WBFS and WIA output)",
        ));
    }
    Ok(format)
}

fn can_skip_disc_convert(req: &RunRequest, input: &Path) -> bool {
    req.output.is_none()
        && input.is_file()
        && !crate::util::is_archive_path(input)
        && !req
            .input
            .as_deref()
            .is_some_and(crate::util::is_archive_path)
        && req.options.level.is_none()
        && req.options.chunk_size.is_none()
        && req.options.block_size.is_none()
        && req.options.compression.is_none()
        && !removes_partitions(&req.options)
}

fn removes_partitions(options: &RunOptions) -> bool {
    options
        .remove_partitions
        .as_ref()
        .is_some_and(|names| !names.is_empty())
}

fn partition_removal(req: &RunRequest) -> Result<PartitionRemoval> {
    let names = req.options.remove_partitions.as_deref().unwrap_or(&[]);
    if req.operation == "dol.convert" && !names.is_empty() {
        return Err(invalid_arg(
            "remove_partitions applies to Wii disc images only; use rvl convert",
        ));
    }
    let mut removal = PartitionRemoval::default();
    for name in names {
        match name.as_str() {
            "update" => removal.update = true,
            "channel" => removal.channel = true,
            _ => {
                return Err(invalid_arg(format!(
                    "invalid remove_partitions entry {name:?}; expected update or channel"
                )));
            }
        }
    }
    Ok(removal)
}

fn convert_required_bytes(req: &RunRequest, source: &Path) -> u64 {
    let format = resolve_convert_target(req).unwrap_or(DiscFormat::Iso);
    if can_skip_disc_convert(req, source)
        && detect_disc_format(source).ok().flatten() == Some(format)
    {
        return 0;
    }
    if format == DiscFormat::Rvz {
        file_len(source)
    } else {
        crate::nintendo::disc::input::disc_size_of(source).unwrap_or_else(|_| file_len(source))
    }
}

async fn disc_convert(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
    allowed: &'static [crate::nintendo::disc::legacy::LegacyFormat],
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let format = resolve_convert_target(&req)?;
    if let Some(block_size) = req.options.block_size {
        crate::nintendo::disc::gcz::validate_block_size(block_size)
            .map_err(|err| invalid_arg(err.to_string()))?;
    }
    if let Some(chunk_size) = req.options.chunk_size {
        crate::nintendo::disc::rvz::compress::validate_chunk_size(chunk_size)
            .map_err(|err| invalid_arg(err.to_string()))?;
    }
    let mut options = DiscConvertOptions {
        format,
        rvz: rvz_options(&req),
        gcz_block_size: req
            .options
            .block_size
            .unwrap_or(crate::nintendo::disc::gcz::DEFAULT_BLOCK_SIZE),
        skip_verify: req.options.skip_verify.unwrap_or(false),
        remove_partitions: partition_removal(&req)?,
        allowed_legacy: allowed,
        next_command: if req.operation == "dol.convert" {
            "dol convert"
        } else {
            "rvl convert"
        },
        ..DiscConvertOptions::default()
    };
    if format == DiscFormat::Rvz
        && let Some(level) = req.options.level
        && !(-22..=22).contains(&level)
    {
        return Err(invalid_arg(format!(
            "invalid RVZ level {level}: expected -22..=22"
        )));
    }
    if format == DiscFormat::Wia {
        let compression = req
            .options
            .compression
            .as_deref()
            .map(str::parse::<WiaCompression>)
            .transpose()
            .map_err(|err| invalid_arg(err.to_string()))?
            .unwrap_or_default();
        let level = req
            .options
            .level
            .unwrap_or(crate::nintendo::disc::wia::DEFAULT_WIA_LEVEL as i32);
        if let Some(range) = compression.level_range()
            && !u32::try_from(level).is_ok_and(|level| range.contains(&level))
        {
            return Err(invalid_arg(format!(
                "invalid WIA {} level {level}: expected {}..={}",
                compression.as_str(),
                range.start(),
                range.end()
            )));
        }
        options.wia = WiaCompressOptions {
            compression,
            level: u32::try_from(level).unwrap_or(crate::nintendo::disc::wia::DEFAULT_WIA_LEVEL),
        };
    }
    convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: can_skip_disc_convert(&req, &input).then_some(format),
            input: &input,
            derive: &|basis, _| derive_convert_path(basis, format),
            operation: &req.operation,
            verify: if format == DiscFormat::Rvz {
                OutputVerify::Rvz
            } else {
                OutputVerify::None
            },
        },
        cancel,
        |input, output, cancel| async move {
            convert_disc(&input, &output, options, progress, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn rvz_decompress(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let skip_verify = req.options.skip_verify.unwrap_or(false);
    let allowed_legacy = if req.operation == "dol.decompress" {
        DOL_MIGRATE_FORMATS
    } else {
        ALL_MIGRATE_FORMATS
    };
    convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| derive_convert_path(basis, DiscFormat::Iso),
            operation: &req.operation,
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            let options = DiscConvertOptions {
                format: if has_ext(&output, "wbfs") {
                    DiscFormat::Wbfs
                } else {
                    DiscFormat::Iso
                },
                skip_verify,
                allowed_legacy,
                next_command: "rvl decompress",
                ..DiscConvertOptions::default()
            };
            convert_disc(&input, &output, options, progress, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn migrate_disc(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
    allowed: &'static [crate::nintendo::disc::legacy::LegacyFormat],
) -> Result<RunResponse> {
    let req = &req;
    let input = required_input(req)?;
    // The legacy gate reads the image header; an archive member proves it
    // carries a legacy container before anything is staged or planned.
    let mut selection = None;
    if crate::util::is_archive_path(&input) {
        let probe_input = input.clone();
        let probe_cancel = cancel.clone();
        let exts = find_op(&req.operation).map_or(&[][..], OpSpec::input_exts);
        let probed = tokio::task::spawn_blocking(move || {
            crate::util::archive::probe_with_head(
                &probe_input,
                exts,
                crate::nintendo::disc::legacy::LEGACY_MAGIC_PROBE_LEN,
                &probe_cancel,
            )
        })
        .await??;
        if let Some((picked, head)) = probed {
            if let Some(head) = head
                && !crate::nintendo::disc::legacy::head_has_legacy_magic(&head)
            {
                anyhow::bail!(
                    "input is not a GCZ, WIA, or NKit image; use compress for .iso/.gcm/.wbfs"
                );
            }
            selection = Some(picked);
        }
    }
    // Past the header gate, the console check (`ensure_format_allowed`) and a
    // RAR member's gate (a RAR cannot be read partially) run inside the lib
    // after staging. A plain-file dry run never gets there, so it refuses a
    // non-legacy or wrong-console input up front.
    if req.dry_run && !crate::util::is_archive_path(&input) {
        match crate::nintendo::disc::legacy::detect_legacy_format(&input)? {
            None => anyhow::bail!(
                "input is not a GCZ, WIA, or NKit image; use compress for .iso/.gcm/.wbfs"
            ),
            Some(format) => crate::nintendo::disc::legacy::ensure_format_allowed(format, allowed)?,
        }
    }
    convert_op_with_selection(
        progress,
        req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| crate::nintendo::disc::rvz::derive_rvz_path(basis),
            operation: &req.operation,
            verify: OutputVerify::Rvz,
        },
        selection,
        cancel,
        |input, output, cancel| async move {
            let migrate = MigrateOptions {
                skip_verify: req.options.skip_verify.unwrap_or(false),
                deep_verify: req.options.deep.unwrap_or(false)
                    || req.options.deep_verify.unwrap_or(false),
            };
            crate::nintendo::disc::legacy::migrate_disc(
                &input,
                &output,
                rvz_options(req),
                migrate,
                allowed,
                progress,
                cancel,
            )
            .await
            .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn hash(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let algos = req
        .options
        .algo
        .as_deref()
        .map(|s| parse_algos(s).map_err(invalid_arg))
        .transpose()?
        .unwrap_or_else(|| vec![HashAlgo::Crc32, HashAlgo::Sha1]);
    let cache = req.ctx.hash_cache.as_deref();
    let resolved = tokio::task::spawn_blocking({
        let input = input.clone();
        let cancel = cancel.clone();
        move || crate::util::resolve_for_hash(&input, &crate::util::HASH_MEMBER_EXTS, &cancel)
    })
    .await??;
    let source = resolved
        .as_ref()
        .map_or(input.as_path(), ResolvedInput::path);
    // Cache entries are keyed by the raw file, which is what a `None`
    // resolution hashed; a staged archive member never touches the entry
    // stored under the archive's own path.
    let cache = cache.filter(|_| resolved.is_none());
    let digest = match cache.and_then(|c| c.lookup_raw(source, &algos)) {
        Some(digest) => digest,
        None => {
            let digest = spawn_blocking_with_progress(progress, {
                let source = source.to_path_buf();
                move |progress| hash_file(&source, &algos, progress, &cancel)
            })
            .await?;
            if let Some(cache) = cache {
                cache.store_raw(source, &digest);
            }
            digest
        }
    };
    Ok(RunResponse::ok(
        "Hash complete.",
        Some(RunData::Hash(digest)),
    ))
}

pub(crate) async fn ctr_decrypt(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let seeds = &crate::nintendo::ctr::seed::SeedSource::new(
        key_basis(&req, &input),
        req.options.seeddb.clone(),
    )?;
    convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| crate::nintendo::ctr::derive_decrypted_path(basis),
            operation: "ctr.decrypt",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            crate::nintendo::ctr::decrypt_rom(&input, &output, seeds, progress, cancel).await
        },
    )
    .await
}

pub(crate) async fn ctr_encrypt(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let seeds = &crate::nintendo::ctr::seed::SeedSource::new(
        key_basis(&req, &input),
        req.options.seeddb.clone(),
    )?;
    convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| crate::nintendo::ctr::derive_encrypted_path(basis),
            operation: "ctr.encrypt",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            crate::nintendo::ctr::encrypt_rom(&input, &output, seeds, progress, cancel).await
        },
    )
    .await
}

pub(crate) async fn ctr_compress(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    // Built only for a decrypt: a bad --seeddb path must not fail a plain compress.
    let seeds = (req.options.decrypt == Some(true))
        .then(|| {
            crate::nintendo::ctr::seed::SeedSource::new(
                key_basis(&req, &input),
                req.options.seeddb.clone(),
            )
        })
        .transpose()?;
    let seeds = seeds.as_ref();
    let unit = key_basis(&req, &input);
    convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| crate::nintendo::ctr::z3ds::derive_compressed_path(basis),
            operation: "ctr.compress",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            let level = req.options.level;
            let allow_encrypted = req.options.allow_encrypted.unwrap_or(false);
            match seeds {
                Some(seeds) => {
                    crate::nintendo::ctr::decrypt_and_compress_rom(
                        &input,
                        unit,
                        &output,
                        level,
                        allow_encrypted,
                        seeds,
                        progress,
                        cancel,
                    )
                    .await
                }
                None => crate::nintendo::ctr::z3ds::compress_rom(
                    &input,
                    &output,
                    level,
                    allow_encrypted,
                    progress,
                    cancel,
                )
                .await
                .map_err(anyhow::Error::from),
            }
        },
    )
    .await
}

pub(crate) async fn ctr_decompress(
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
            derive: &|basis, _| crate::nintendo::ctr::z3ds::derive_decompressed_path(basis),
            operation: "ctr.decompress",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            crate::nintendo::ctr::z3ds::decompress_rom(&input, &output, progress, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn ctr_convert(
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
            derive: &|basis, _| crate::nintendo::ctr::convert::derive_converted_path(basis),
            operation: "ctr.convert",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            crate::nintendo::ctr::convert::convert_rom(
                &input,
                &output,
                req.options.trim.unwrap_or(false),
                progress,
                cancel,
            )
            .await
        },
    )
    .await
}

pub(crate) async fn ctr_gba_to_cia(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    use crate::nintendo::ctr::convert::{
        GbaSaveType, GbaToCiaError, GbaToCiaOptions, derive_gba_cia_path, gba_to_cia, parse_title,
        parse_title_id,
    };

    let input = required_input(&req)?;
    let options = GbaToCiaOptions {
        save_type: req
            .options
            .save_type
            .as_deref()
            .map(str::parse::<GbaSaveType>)
            .transpose()
            .map_err(|err| invalid_arg(err.to_string()))?,
        rtc: req.options.rtc,
        title: req
            .options
            .title
            .as_deref()
            .map(parse_title)
            .transpose()
            .map_err(|err| invalid_arg(err.to_string()))?,
        title_id: req
            .options
            .title_id
            .as_deref()
            .map(parse_title_id)
            .transpose()
            .map_err(|err| invalid_arg(err.to_string()))?,
        icon: req.options.icon.clone(),
        banner: req.options.banner.clone(),
    };
    if options.rtc == Some(true)
        && let Some(save_type) = options.save_type
        && !save_type.can_have_clock()
    {
        return Err(invalid_arg(
            GbaToCiaError::ClockNeedsFlash(save_type).to_string(),
        ));
    }
    convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| derive_gba_cia_path(basis),
            operation: "ctr.gba_to_cia",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            gba_to_cia(&input, &output, &options, progress, cancel).await
        },
    )
    .await
}

pub(crate) async fn ctr_verify(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let resolved = stage_input(&input, "ctr.verify", &cancel).await?;
    let source = staged_path(&resolved, &input);
    let result = crate::nintendo::ctr::verify::verify_ctr(
        source,
        &crate::nintendo::ctr::verify::CtrVerifyOptions {
            verify_content_hashes: req.options.content_hashes.unwrap_or(false),
        },
        progress,
        &cancel,
    )
    .await?;
    Ok(RunResponse::ok(
        "CTR verification complete.",
        Some(RunData::CtrVerify(result)),
    ))
}

pub(crate) async fn ctr_cdn_to_cia(
    mut req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    if req.options.output_dir.is_none() {
        req.options.output_dir = req.options.output_dir_cia.clone();
    }
    let input = required_input(&req)?;
    let input = input.as_path();
    let compress = req.options.compress.unwrap_or(false);
    // Built before the dry-run return, so a bad `seeddb` fails the plan too.
    let seeds = crate::nintendo::ctr::seed::SeedSource::new(
        key_basis(&req, input),
        req.options.seeddb.clone(),
    )?;
    let req = &req;
    let written = |cia: &Path| {
        if compress {
            crate::nintendo::ctr::z3ds::derive_compressed_path(cia)
        } else {
            cia.to_path_buf()
        }
    };
    cdn_to_file(
        req,
        input,
        Platform::Ctr,
        "cia",
        written,
        progress,
        &cancel,
        |job| async move {
            // An extracted title is one title folder too, read the way
            // organize reads one.
            let title_folder = req.ctx.cdn_title_folder || job.archive;
            let title = if title_folder {
                let dir = job.dir.clone();
                let title = tokio::task::spawn_blocking(move || {
                    crate::nintendo::ctr::probe_cdn_title(&dir)
                })
                .await??
                .ok_or_else(|| Platform::Ctr.no_title(input))?;
                if !req.options.skip_space_check.unwrap_or(false) {
                    // The encrypted CIA, the decrypted CIA, and the `.zcia`
                    // all land beside the output before the intermediates go.
                    let content_bytes: u64 =
                        title.content_paths.iter().map(|path| file_len(path)).sum();
                    preflight_space(
                        job.output.parent().unwrap_or(&job.output),
                        content_bytes.saturating_mul(3),
                    )?;
                }
                Some(title)
            } else {
                None
            };
            let opts = crate::nintendo::ctr::CdnToCiaOptions {
                cdn_dir: job.dir,
                output: Some(job.named),
                // The extraction is a temp folder; the archive goes after.
                cleanup: req.options.cleanup.unwrap_or(false) && !job.archive,
                recursive: false,
                ensure_ticket_exists: req.options.ensure_ticket_exists.unwrap_or(false),
                decrypt: req.options.decrypt.unwrap_or(false),
                compress,
                output_dir: req.options.output_dir.clone(),
                seeds,
                // The runner settled the conflict already; `overwrite-invalid`
                // would make the conversion skip the rewrite the plan just
                // approved, and a `skip` there would succeed without writing
                // and let cleanup go on.
                on_conflict: match job.policy {
                    ConflictPolicy::OverwriteInvalid => ConflictPolicy::Overwrite,
                    ConflictPolicy::Skip => ConflictPolicy::Error,
                    other => other,
                },
                tmd_path: title.as_ref().map(|title| title.tmd_path.clone()),
                ticket_path: title.and_then(|title| title.ticket_path),
                forge_ticket_in_scratch: title_folder,
            };
            crate::nintendo::ctr::convert_cdn_to_cia(opts, progress, progress, job.cancel).await
        },
    )
    .await
}

pub(crate) async fn wup_cdn_to_wua(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let input = input.as_path();
    let req = &req;
    cdn_to_file(
        req,
        input,
        Platform::Wup,
        "wua",
        Path::to_path_buf,
        progress,
        &cancel,
        |job| async move {
            // cdn_to_file names an archive itself.
            let archive = job.archive;
            let named = |err: anyhow::Error| {
                if archive {
                    err
                } else {
                    let context = format!("{}: {err:#}", input.display());
                    err.context(context)
                }
            };
            let dir = job.dir.clone();
            let title_bytes = tokio::task::spawn_blocking(move || wup_title_bytes(&dir))
                .await?
                .map_err(named)?
                .ok_or_else(|| Platform::Wup.no_title(input))?;
            if !req.options.skip_space_check.unwrap_or(false) {
                preflight_space(job.output.parent().unwrap_or(&job.output), title_bytes)?;
            }
            // Always run, cleanup or not: a corrupt dump would convert into a
            // broken .wua, and -C and organize --move would then delete the
            // only good copy of what is left.
            let (dir, cancel) = (job.dir.clone(), job.cancel.clone());
            crate::util::spawn_blocking_with_progress(progress, move |progress| {
                crate::nintendo::wup::verify::verify_nus_contents(&dir, progress, &cancel)
            })
            .await
            .map_err(named)?;
            let mut opts = crate::nintendo::wup::WupCompressOptions::default();
            if let Some(level) = req.options.level {
                opts.zstd_level = level;
            }
            let title = crate::nintendo::wup::TitleInput {
                format: Some(crate::nintendo::wup::TitleInputFormat::Nus),
                ..crate::nintendo::wup::TitleInput::auto(job.dir)
            };
            crate::nintendo::wup::compress_titles_async(
                vec![title],
                job.output,
                opts,
                progress,
                job.cancel,
            )
            .await
            .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn rvl_cdn_to_wad(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let input = input.as_path();
    let req = &req;
    cdn_to_file(
        req,
        input,
        Platform::Rvl,
        "wad",
        Path::to_path_buf,
        progress,
        &cancel,
        |job| async move {
            // cdn_to_file names an archive itself.
            let archive = job.archive;
            let named = |err: anyhow::Error| {
                if archive {
                    err
                } else {
                    let context = format!("{}: {err:#}", input.display());
                    err.context(context)
                }
            };
            let dir = job.dir.clone();
            let wii = tokio::task::spawn_blocking(move || -> Result<bool> {
                use crate::nintendo::wup::nus::layout::{file_names, pick_nus_names};
                let names = file_names(&dir)?;
                let Some(picked) = pick_nus_names(&names) else {
                    return Ok(false);
                };
                let tmd = super::organize::cdn::tmd_platform(&dir.join(picked.tmd))?;
                Ok(matches!(tmd, Some((Platform::Rvl, ..))))
            })
            .await?
            .map_err(named)?;
            if !wii {
                return Err(Platform::Rvl.no_title(input));
            }
            if !req.options.skip_space_check.unwrap_or(false) {
                let dir = job.dir.clone();
                let wad_bytes =
                    tokio::task::spawn_blocking(move || crate::nintendo::rvl::wad::wad_size(&dir))
                        .await?
                        .map_err(named)?;
                preflight_space(job.output.parent().unwrap_or(&job.output), wad_bytes)?;
            }
            // The plan settled the conflict already: an `overwrite-invalid`
            // that reached here approved rewriting the output.
            let overwrite = matches!(
                job.policy,
                ConflictPolicy::Overwrite | ConflictPolicy::OverwriteInvalid
            );
            let CdnJob {
                dir,
                output,
                cancel,
                ..
            } = job;
            crate::util::spawn_blocking_with_progress(progress, move |progress| {
                crate::nintendo::rvl::wad::cdn_to_wad(&dir, &output, overwrite, progress, &cancel)
            })
            .await
            .map_err(named)
        },
    )
    .await
}

/// The content bytes the TMD in `dir` lists, or `None` when `dir` holds no
/// Wii U NUS title. The NUS loader skips a file that runs past a short
/// content, so a content missing or shorter than its TMD size fails here
/// instead of converting into an incomplete WUA.
fn wup_title_bytes(dir: &Path) -> Result<Option<u64>> {
    use crate::nintendo::wup::error::WupError;
    use crate::nintendo::wup::nus::layout::NusLayout;
    let layout = match NusLayout::discover(dir) {
        Ok(layout) => layout,
        Err(WupError::UnrecognizedTitleDirectory(_)) => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    if !matches!(
        super::organize::cdn::tmd_platform(&layout.tmd_path)?,
        Some((Platform::Wup, ..))
    ) {
        return Ok(None);
    }
    let tmd = crate::nintendo::wup::nus::read_tmd_file(&layout.tmd_path)?;
    let mut total = 0u64;
    let mut seen = std::collections::HashSet::new();
    for content in tmd
        .contents
        .iter()
        .filter(|content| seen.insert(content.content_id))
    {
        let id = content.content_id;
        let Some(path) = layout.content.resolve(id) else {
            anyhow::bail!("content {id:08x} is missing: the dump is incomplete");
        };
        let len = std::fs::metadata(&path)?.len();
        if len < content.size {
            anyhow::bail!(
                "content {id:08x} is {len} bytes but the TMD lists {}: the dump is incomplete",
                content.size
            );
        }
        total = total.saturating_add(content.size);
    }
    Ok(Some(total))
}

/// What a CDN conversion reads and writes, settled by [`cdn_to_file`].
struct CdnJob {
    /// The title folder: the input, or the archive's temp extraction.
    dir: PathBuf,
    /// The output named after the input, before the conflict policy.
    named: PathBuf,
    /// The path the plan resolved for the output.
    output: PathBuf,
    archive: bool,
    policy: ConflictPolicy,
    cancel: CancelToken,
}

/// Converts `input`, a CDN title folder or an archive holding one
/// `platform` title, into one file: `{name}.{ext}` beside it (the folder's
/// name, or the archive's without its extension), mapped by `written` to
/// the path `convert` writes. An archive is checked and staged only once
/// the plan writes. With `cleanup`, an archive goes when it holds nothing
/// but the title and is no split rar volume, and a Wii U or Wii folder goes
/// the way `delete_source` deletes one; either removal commits the output
/// claim, and a failed one fails the record.
#[allow(clippy::too_many_arguments)]
async fn cdn_to_file<F, Fut>(
    req: &RunRequest,
    input: &Path,
    platform: Platform,
    ext: &str,
    written: impl FnOnce(&Path) -> PathBuf,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
    convert: F,
) -> Result<RunResponse>
where
    F: FnOnce(CdnJob) -> Fut,
    Fut: std::future::Future<Output = Result<()>>,
{
    let operation = platform.target().op;
    let archive = input.is_file() && crate::util::is_archive_path(input);
    let named = output_or(req, input, input, || {
        let name = match input.file_name() {
            Some(name) if archive => crate::util::archive::strip_archive_ext(name),
            name => name
                .and_then(|name| name.to_str())
                .unwrap_or("title")
                .to_string(),
        };
        input.with_file_name(format!("{name}.{ext}"))
    })?;
    let output = written(&named);
    // A compressed write lands beside the templated name, so that path is
    // the one checked.
    if output_template(req)?.is_some() {
        check_templated_output(req, input, &output)?;
    }
    let policy = conflict_policy(req)?;
    refuse_overwriting_input(policy, input, &output)?;
    let plan = prepare_output(
        progress,
        req,
        input,
        &output,
        operation,
        OutputVerify::None,
        cancel,
    )
    .await?;
    let Some(resolved) = plan.output else {
        return Ok(skipped(input, &output, operation, None));
    };
    if let Some(line) = plan.line {
        return Ok(planned(line));
    }
    let cleanup = req.options.cleanup.unwrap_or(false);
    let staged = if archive {
        Some(super::organize::cdn::stage_archive(input, cleanup, platform, cancel).await?)
    } else {
        None
    };
    let job = CdnJob {
        dir: staged.as_ref().map_or_else(
            || input.to_path_buf(),
            |(staged, _)| staged.path().to_path_buf(),
        ),
        named,
        output: resolved.clone(),
        archive,
        policy,
        cancel: cancel.clone(),
    };
    let response = run_file_op(input, &resolved, operation, file_len, || async {
        // The conversion names the temp extraction, so lead with the archive.
        match convert(job).await {
            Err(err) if archive => {
                let context = format!("{}: {err:#}", input.display());
                Err(err.context(context))
            }
            converted => converted,
        }
    })
    .await?;
    if !cleanup {
        return Ok(response);
    }
    let (removed, failure) = match (staged, platform) {
        (Some((_, claims_every_entry)), _) => {
            let kept = split_rar_note(input).or_else(|| {
                (claims_every_entry != Some(true)).then(|| {
                    format!(
                        "kept {}: it holds entries outside its CDN title",
                        input.display()
                    )
                })
            });
            match kept {
                Some(note) => {
                    progress.warn(&note);
                    (false, None)
                }
                None => {
                    tokio::fs::remove_file(input).await?;
                    (true, None)
                }
            }
        }
        // The 3DS conversion removes its folder itself.
        (None, Platform::Ctr) => (false, None),
        (None, Platform::Wup | Platform::Rvl) => {
            let (_, failures, kept) =
                super::release::release_folder(input, operation, &[resolved], None, false, cancel)
                    .await;
            for note in &kept {
                progress.warn(note);
            }
            let failure = (!failures.is_empty()).then(|| {
                failures
                    .iter()
                    .map(|(path, err)| format!("could not delete source {}: {err}", path.display()))
                    .collect::<Vec<_>>()
                    .join("; ")
            });
            // A folder renamed aside is gone even when deleting it failed.
            (std::fs::symlink_metadata(input).is_err(), failure)
        }
    };
    // The output is the only copy of the title now, so no later job may
    // write over it.
    if removed && let Some(claim) = plan.claim {
        claim.commit();
    }
    match failure {
        Some(detail) => Err(anyhow::anyhow!(detail)),
        None => Ok(response),
    }
}

/// Why cleanup keeps the archive `input` whatever it holds: it is one
/// volume of a split rar set, and only a single-file archive is deleted.
fn split_rar_note(input: &Path) -> Option<String> {
    use crate::util::archive::{has_old_rar_volumes, is_rar_continuation, rar_volumes};
    let split =
        is_rar_continuation(input) || has_old_rar_volumes(input) || rar_volumes(input).len() > 1;
    split.then(|| {
        format!(
            "kept {}: it is part of a multi-volume rar set",
            input.display()
        )
    })
}

pub(crate) async fn ctr_generate_cdn_ticket(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let desired = output_or(&req, &input, &input, || input.join("ticket.tik"))?;
    let operation = "ctr.generate_cdn_ticket";
    let plan = prepare_output(
        progress,
        &req,
        &input,
        &desired,
        operation,
        OutputVerify::None,
        &cancel,
    )
    .await?;
    let Some(output) = plan.output else {
        return Ok(skipped(&input, &desired, operation, None));
    };
    if let Some(line) = plan.line {
        return Ok(planned(line));
    }
    crate::nintendo::ctr::generate_ticket_from_cdn_with_publish(
        &input,
        &output,
        &cancel,
        conflict_policy(&req)? == ConflictPolicy::Overwrite,
    )
    .await?;
    Ok(
        RunResponse::ok("CDN ticket generated.", None).with_record(ReportRecord::new(
            ReportRecordInput {
                input_path: input.display().to_string(),
                output_path: output.display().to_string(),
                operation: record_verb("ctr.generate_cdn_ticket"),
                status: FileStatus::Ok,
                input_bytes: file_len(&input),
                output_bytes: file_len(&output),
                elapsed_ms: 0,
                error: None,
            },
        )),
    )
}

pub(crate) async fn dol_verify(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let resolved = stage_input(&input, "dol.verify", &cancel).await?;
    let source = staged_path(&resolved, &input);
    let result = crate::nintendo::dol::verify::verify_dol(
        source,
        &crate::nintendo::dol::verify::DolVerifyOptions {
            full: req.options.full.unwrap_or(false),
        },
        progress,
        &cancel,
    )?;
    Ok(RunResponse::ok(
        "DOL verification complete.",
        Some(RunData::DolVerify(result)),
    ))
}

pub(crate) async fn rvl_verify(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let resolved = stage_input(&input, "rvl.verify", &cancel).await?;
    let source = staged_path(&resolved, &input);
    let result = crate::nintendo::rvl::verify::verify_rvl(
        source,
        &crate::nintendo::rvl::verify::RvlVerifyOptions {
            full: req.options.full.unwrap_or(false),
        },
        progress,
        &cancel,
    )?;
    Ok(RunResponse::ok(
        "RVL verification complete.",
        Some(RunData::RvlVerify(result)),
    ))
}

pub(crate) async fn nx_compress(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let req = &req;
    let input = required_input(req)?;
    let (keys, missing_keys) = nx_keys_for_run(req, &input)?;
    let mut response = convert_op(
        progress,
        req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| crate::nintendo::nx::derive_compressed_path(basis),
            operation: "nx.compress",
            verify: OutputVerify::Nx(Box::new(keys.clone())),
        },
        cancel,
        |input, output, cancel| async move {
            let kind = crate::nintendo::nx::detect_container(&input)?;
            let mut opts = crate::nintendo::nx::NxCompressOptions::for_kind(kind);
            if let Some(level) = req.options.level {
                opts.level = level;
            }
            if let Some(mode) = req.options.mode.as_deref() {
                opts.mode = nx_mode(mode, req.options.block_size_exp)?;
            }
            crate::nintendo::nx::compress_container_async(
                input, output, opts, keys, progress, cancel,
            )
            .await
            .map_err(anyhow::Error::from)
        },
    )
    .await?;
    if let Some(RunData::Plan(line)) = &mut response.data {
        line.missing_keys = missing_keys;
    }
    Ok(response)
}

pub(crate) async fn nx_decompress(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    // Decompression never consumes the keys, but the documented contract is
    // that a prod.keys must be present, so keep validating it.
    crate::nintendo::nx::load_keyset(
        req.options.keys.as_deref(),
        &crate::nintendo::nx::keys_dirs(Some(key_basis(&req, &input))),
    )?;
    convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| crate::nintendo::nx::derive_decompressed_path(basis),
            operation: "nx.decompress",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            crate::nintendo::nx::decompress_container_async(input, output, progress, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn nx_decrypt(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let (keys, missing_keys) = nx_keys_for_run(&req, &input)?;
    let mut response = convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| crate::nintendo::nx::derive_decrypted_path(basis),
            operation: "nx.decrypt",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            crate::nintendo::nx::decrypt_container_async(input, output, keys, progress, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await?;
    if let Some(RunData::Plan(line)) = &mut response.data {
        line.missing_keys = missing_keys;
    }
    Ok(response)
}

/// Verifies a Switch container, or a `.nup` or `.nx` archive; `nx2.verify`
/// takes only the archives. The archives hold decrypted content, so they
/// verify without keys.
pub(crate) async fn nx_verify(
    req: RunRequest,
    operation: &str,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let resolved = stage_input(&input, operation, &cancel).await?;
    let source = staged_path(&resolved, &input).to_path_buf();
    if operation == "nx2.verify" && !crate::nintendo::nx::verify::is_nx_archive(&source) {
        return Err(invalid_arg(format!(
            "{} is not a .nup or .nx archive",
            input.display()
        )));
    }
    let keys = crate::nintendo::nx::verify::verify_keys(
        &source,
        req.options.keys.as_deref(),
        &crate::nintendo::nx::keys_dirs(Some(key_basis(&req, &input))),
    )?;
    let result =
        crate::nintendo::nx::verify_container_async(source, keys, progress, cancel).await?;
    Ok(RunResponse::ok(
        "NX verification complete.",
        Some(RunData::NxVerify(result)),
    ))
}

pub(crate) async fn wup_compress(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let req = &req;
    let input = req
        .input
        .clone()
        .or_else(|| first_wup_input(req))
        .ok_or_else(|| invalid_arg("input path is required"))?;
    let basis = key_basis(req, &input).to_path_buf();
    convert_op(
        progress,
        req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| crate::nintendo::wup::derive_wua_path(basis),
            operation: "wup.compress",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            let mut opts = crate::nintendo::wup::WupCompressOptions::default();
            if let Some(level) = req.options.level {
                opts.zstd_level = level;
            }
            let titles = wup_titles(req, &input, &basis)?;
            // A deleted source leaves the output as the only copy, so its
            // contents must match their TMD hashes first.
            let verify = req.options.delete_source == Some(true);
            let verify_cancel = cancel.clone();
            let titles =
                crate::util::spawn_blocking_with_progress(progress, move |progress| -> Result<_> {
                    use crate::nintendo::wup::{TitleInputFormat, detect_title_format};
                    for title in &titles {
                        let format = title
                            .format
                            .or_else(|| detect_title_format(&title.dir).ok());
                        if format != Some(TitleInputFormat::Nus) {
                            continue;
                        }
                        let named = |err: anyhow::Error| {
                            let context = format!("{}: {err:#}", title.dir.display());
                            err.context(context)
                        };
                        wup_title_bytes(&title.dir).map_err(named)?;
                        if verify {
                            crate::nintendo::wup::verify::verify_nus_contents(
                                &title.dir,
                                progress,
                                &verify_cancel,
                            )
                            .map_err(named)?;
                        }
                    }
                    Ok(titles)
                })
                .await?;
            crate::nintendo::wup::compress_titles_async(titles, output, opts, progress, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn wup_decrypt(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    // The input is a title folder, so there is nothing to stage.
    let desired = match output_template(&req)? {
        Some(template) => template_output_dir(&req, template, &input, &input).await?,
        None => req
            .output
            .clone()
            .ok_or_else(|| invalid_arg("output path is required"))?,
    };
    let plan = prepare_output_dir(&req, &input, &desired, "wup.decrypt")?;
    let Some(output) = plan.output else {
        return Ok(skipped(&input, &desired, "wup.decrypt", None));
    };
    if let Some(line) = plan.line {
        return Ok(planned(line));
    }
    let started = Instant::now();
    crate::nintendo::wup::decrypt_nus_title_async(input.clone(), output.clone(), progress, cancel)
        .await?;
    Ok(
        RunResponse::ok("WUP decrypt complete.", None).with_record(dir_op_record(
            &input,
            &output,
            "wup.decrypt",
            0,
            started,
        )),
    )
}

pub(crate) async fn wup_verify(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let resolved = stage_input(&input, "wup.verify", &cancel).await?;
    let source = staged_path(&resolved, &input).to_path_buf();
    let key = crate::nintendo::wup::disc::DiscKeySource::new(
        key_basis(&req, &input),
        &source,
        req.options.key.clone(),
    );
    let result = crate::nintendo::wup::verify_wup_async(source, key, progress, cancel).await?;
    Ok(RunResponse::ok(
        "WUP verification complete.",
        Some(RunData::WupVerify(result)),
    ))
}

pub(crate) async fn wup_to_wux(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    if crate::nintendo::wup::disc::is_split_continuation(&input) {
        return Ok(skipped_already_done(
            &input,
            "wup.to_wux",
            "split continuation part",
            &"converted together with game_part1.wud",
        ));
    }
    if crate::nintendo::wup::disc::sector_stream::is_wux_file(&input) {
        return Ok(skipped_already_done(
            &input,
            "wup.to_wux",
            "already WUX",
            &"input is already a WUX image",
        ));
    }
    convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| basis.with_extension("wux"),
            operation: "wup.to_wux",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            crate::nintendo::wup::wud_to_wux(progress, input, output, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn wup_to_wud(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    // A plain file that lacks the WUX magic is not a disc image; without
    // this check a .wud input would fail with "output already exists"
    // instead. Archive members are rejected once opened.
    if input.is_file()
        && !crate::util::archive::is_archive_path(&input)
        && !crate::nintendo::wup::disc::sector_stream::is_wux_file(&input)
    {
        return Err(crate::nintendo::wup::WupError::UnsupportedDiscFormat(input).into());
    }
    convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|basis, _| basis.with_extension("wud"),
            operation: "wup.to_wud",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            crate::nintendo::wup::wux_to_wud(progress, input, output, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn cue_merge(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    if req.output.is_none() {
        return Err(invalid_arg("output path is required"));
    }
    convert_op(
        progress,
        &req,
        ConvertTarget {
            skip_if_already: None,
            input: &input,
            derive: &|_, _| unreachable!("cue.merge requires an explicit output"),
            operation: "cue.merge",
            verify: OutputVerify::None,
        },
        cancel,
        |input, output, cancel| async move {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            crate::disc::cue::merge::merge_bin(progress, input, output, true, cancel)
                .await
                .map_err(anyhow::Error::from)
        },
    )
    .await
}

pub(crate) async fn playlist_write(
    req: RunRequest,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<RunResponse> {
    let input = required_input(&req)?;
    if !input.is_dir() {
        return Err(invalid_arg(format!(
            "playlist input must be a directory: {}",
            input.display()
        )));
    }
    let extensions = req
        .options
        .extensions
        .as_deref()
        .unwrap_or("cue,chd,iso,cso,zso")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>();
    let extension_refs = extensions.iter().map(String::as_str).collect::<Vec<_>>();
    let mode = match req.options.playlist_mode.as_deref().unwrap_or("multiple") {
        "multiple" => crate::playlist::PlaylistMode::Multiple,
        "always" => crate::playlist::PlaylistMode::Always,
        other => return Err(invalid_arg(format!("invalid playlist_mode {other:?}"))),
    };
    let plans = crate::playlist::plan_playlists(
        &crate::playlist::PlaylistOptions {
            scan_dir: &input,
            output_dir: req.options.output_dir.as_deref(),
            extensions: &extension_refs,
            mode,
            max_depth: req.options.max_depth,
        },
        &cancel,
    )?;
    let started = Instant::now();
    let policy = conflict_policy(&req)?;
    let mut records = Vec::new();
    let mut playlists = Vec::new();
    for plan in plans {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        if plan.has_duplicate_numbers {
            progress.warn(&format!(
                "Duplicate disc numbers in set {}, including all entries",
                plan.base_title
            ));
        }
        let entry_exts = plan
            .contents
            .lines()
            .filter_map(|line| Path::new(line).extension())
            .filter_map(|ext| ext.to_str());
        if let Some(mixed) = crate::util::mixed_playlist_extensions(entry_exts) {
            progress.warn(&format!(
                "Mixed track formats ({mixed}) in set {}; emulators expect every disc \
                 in a playlist to use the same format",
                plan.base_title
            ));
        }
        let resolution = resolve_conflict(&plan.m3u_path, policy)?;
        let output = match &resolution {
            ConflictResolution::Write(path) => path.clone(),
            ConflictResolution::Skip => plan.m3u_path.clone(),
        };
        playlists.push(PlaylistPlanData {
            base_title: plan.base_title.clone(),
            output: output.clone(),
            contents: plan.contents.clone(),
            disc_count: plan.disc_count,
            has_duplicate_numbers: plan.has_duplicate_numbers,
        });
        if req.dry_run {
            records.push(ReportRecord::new(ReportRecordInput {
                input_path: input.display().to_string(),
                output_path: output.display().to_string(),
                operation: planned_verb("playlist.write", true),
                status: if matches!(resolution, ConflictResolution::Skip) {
                    FileStatus::Skipped
                } else {
                    FileStatus::Ok
                },
                input_bytes: 0,
                output_bytes: 0,
                elapsed_ms: 0,
                error: None,
            }));
            continue;
        }
        match resolution {
            ConflictResolution::Write(path) => {
                if let Some(parent) = path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                tokio::fs::write(&path, plan.contents).await?;
                records.push(ReportRecord::new(ReportRecordInput {
                    input_path: input.display().to_string(),
                    output_path: path.display().to_string(),
                    operation: record_verb("playlist.write"),
                    status: FileStatus::Ok,
                    input_bytes: 0,
                    output_bytes: file_len(&path),
                    elapsed_ms: 0,
                    error: None,
                }));
            }
            ConflictResolution::Skip => records.push(ReportRecord::new(ReportRecordInput {
                input_path: input.display().to_string(),
                output_path: plan.m3u_path.display().to_string(),
                operation: record_verb("playlist.write"),
                status: FileStatus::Skipped,
                input_bytes: 0,
                output_bytes: 0,
                elapsed_ms: 0,
                error: None,
            })),
        }
    }
    let totals = totals_for_records(&records, elapsed_ms(started));
    Ok(RunResponse {
        schema: RUN_SCHEMA,
        ok: true,
        status: RunStatus::Ok.as_i32(),
        code: RunStatus::Ok.code().to_string(),
        message: batch_message(&totals),
        details: None,
        totals: Some(totals),
        records,
        events: Vec::new(),
        data: Some(RunData::Playlists(PlaylistsData { playlists })),
    })
}

pub(crate) async fn info(req: RunRequest, cancel: CancelToken) -> Result<RunResponse> {
    let input = required_input(&req)?;
    let keys_path = req.options.keys.clone();
    let key = req.options.key.clone();
    let seeddb = req.options.seeddb.clone();
    let info = tokio::task::spawn_blocking(move || {
        crate::info::read_input_info(
            &input,
            &crate::info::InfoOptions {
                keys_path,
                key,
                seeddb,
                ..Default::default()
            },
            &cancel,
        )
    })
    .await??;
    Ok(RunResponse::ok(
        "Info read.",
        Some(RunData::Info(info.into())),
    ))
}

/// Shared convert prelude: resolve the output path, short-circuit a skip or
/// a dry run, stage an archive input, check free space, then run `run` under
/// the file-op bookkeeping. Records and plan lines name the input the caller
/// staged; the conversion reads the extracted member when that is an archive.
pub(crate) struct ConvertTarget<'a> {
    pub input: &'a Path,
    /// Default output for the input's basis (the input itself, or for an
    /// archive the member's name placed next to the archive), plus the real
    /// file the conversion reads for handlers that name their output from
    /// the source's own header.
    pub derive: &'a dyn Fn(&Path, &Path) -> PathBuf,
    pub operation: &'a str,
    pub verify: OutputVerify,
    pub skip_if_already: Option<DiscFormat>,
}

/// Refuses an overwrite whose `output` is the `input` file itself, which
/// would destroy the source before it was read.
///
/// # Errors
/// An invalid-argument error when `policy` overwrites and `output` is
/// `input`.
fn refuse_overwriting_input(policy: ConflictPolicy, input: &Path, output: &Path) -> Result<()> {
    if matches!(
        policy,
        ConflictPolicy::Overwrite | ConflictPolicy::OverwriteInvalid
    ) && output.is_file()
        && FileIdentity::probe(input).is_ok_and(|input_identity| {
            FileIdentity::probe(output).is_ok_and(|identity| identity == input_identity)
        })
    {
        return Err(invalid_arg(format!(
            "{} is the input file; writing the output there would replace it",
            output.display()
        )));
    }
    Ok(())
}

/// The response of an operation that verified a `.zar`.
pub(crate) fn zar_verified(result: crate::zar::ZarVerifyResult) -> RunResponse {
    RunResponse::ok(
        "ZAR verification complete.",
        Some(RunData::XenonVerify(super::models::XenonVerifyData {
            blocks: result.blocks,
            logical_bytes: result.logical_bytes,
            hash_ok: result.hash_ok,
        })),
    )
}

pub(crate) async fn convert_op<F, Fut>(
    progress: &dyn ProgressReporter,
    req: &RunRequest,
    target: ConvertTarget<'_>,
    cancel: CancelToken,
    run: F,
) -> Result<RunResponse>
where
    F: FnOnce(PathBuf, PathBuf, CancelToken) -> Fut,
    Fut: std::future::Future<Output = Result<()>>,
{
    convert_op_with_selection(progress, req, target, None, cancel, run).await
}

/// [`convert_op`] reusing an archive probe the caller already made, so the
/// archive is not listed again.
pub(crate) async fn convert_op_with_selection<F, Fut>(
    progress: &dyn ProgressReporter,
    req: &RunRequest,
    target: ConvertTarget<'_>,
    mut selection: Option<crate::util::ArchiveSelection>,
    cancel: CancelToken,
    run: F,
) -> Result<RunResponse>
where
    F: FnOnce(PathBuf, PathBuf, CancelToken) -> Fut,
    Fut: std::future::Future<Output = Result<()>>,
{
    let ConvertTarget {
        input,
        derive,
        operation,
        verify,
        skip_if_already,
    } = target;
    let op = find_op(operation)
        .ok_or_else(|| invalid_arg(format!("unknown operation {operation:?}")))?;
    // A recursive walk already listed the archive.
    if selection.is_none() {
        selection = req.ctx.archive_selection.clone();
    }
    // Templates need the staged member's metadata, and CHD extraction needs
    // its media type to choose the output extension before planning.
    let mut resolved = if req.options.output_template.is_some() || operation == "chd.extract" {
        stage_input_with_selection(input, operation, selection.take(), &cancel).await?
    } else {
        None
    };
    let basis = match &resolved {
        Some(staged) => staged.output_basis().to_path_buf(),
        None => {
            if selection.is_none() {
                selection = probe_selection(input, op, &cancel).await?;
            }
            selection
                .as_ref()
                .map(|selected| selected.output_basis(input))
                .transpose()?
                .unwrap_or_else(|| input.to_path_buf())
        }
    };
    let source = staged_path(&resolved, input);
    if let Some(format) = skip_if_already {
        let probe_input = input.to_path_buf();
        if tokio::task::spawn_blocking(move || detect_disc_format(&probe_input)).await??
            == Some(format)
        {
            let reason = format!("already {}", format.extension().to_ascii_uppercase());
            return Ok(skipped_already_done(input, operation, &reason, &reason));
        }
    }
    let desired = output_or(req, input, source, || derive(&basis, source))?;
    let desired = if operation == "chd.extract" {
        chd_extract_target(desired, source, input, req.output.is_some())?
    } else {
        desired
    };
    refuse_overwriting_input(conflict_policy(req)?, input, &desired)?;
    // The archive would hold its own unfinished copy. The first path catches
    // a link in the folder that leads out, the second a folder not made yet.
    if matches!(operation, "ps3.compress" | "ps4.to_zar" | "ps5.compress") && input.is_dir() {
        let folder = real_layout(input);
        if location_under_root(&desired, &folder)
            || location_under_root(&real_layout(&desired), &folder)
        {
            return Err(invalid_arg(format!(
                "{} is inside the game folder {}; write the output outside it",
                desired.display(),
                input.display()
            )));
        }
    }
    let mut plan = prepare_output(
        progress,
        req,
        input,
        &desired,
        operation,
        verify.clone(),
        &cancel,
    )
    .await?;
    let Some(output) = plan.output else {
        return Ok(skipped(
            input,
            &desired,
            operation,
            plan.kept_valid.then(|| VERIFIED_VALID.to_string()),
        ));
    };
    if let Some(mut line) = plan.line {
        if operation.starts_with("chd.") {
            line.media = chd_media_label(input);
        } else if operation.starts_with("nx.") {
            line.media = nx_media_label(input);
        }
        return Ok(planned(line));
    }
    // A `delete_source` run keeps its claim past the write: the release
    // commits it once the source went.
    if let Some(slot) = &req.ctx.output_claim {
        *slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = plan.claim.take();
    }
    if resolved.is_none() {
        resolved = stage_input_with_selection(input, operation, selection.take(), &cancel).await?;
    }
    let source = staged_path(&resolved, input).to_path_buf();
    if !req.options.skip_space_check.unwrap_or(false) {
        let required = required_bytes(op, req, &source, &cancel).await;
        preflight_space(output.parent().unwrap_or(&output), required)?;
    }
    let output_size = if operation == "chd.extract" {
        extracted_output_size
    } else {
        file_len
    };
    let target = output.clone();
    let run_cancel = cancel.clone();
    let mut response = run_file_op(input, &output, operation, output_size, move || {
        run(source, target, run_cancel)
    })
    .await?;
    if req.options.verify_after.unwrap_or(false)
        && let Some(RunData::Comparison(data)) = &mut response.data
    {
        data.comparison.verify = run_comparison_verify(progress, &output, verify, &cancel).await;
        data.comparison.output_sha1 = spawn_blocking_with_progress(progress, {
            let output = output.clone();
            let cancel = cancel.clone();
            move |progress| hash_file(&output, &[HashAlgo::Sha1], progress, &cancel)
        })
        .await
        .ok()
        .and_then(|d| d.sha1);
        // A cancel during the verify pass reads as a failed check; report
        // the cancellation instead.
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
    }
    Ok(response)
}

/// Response for a dry-run plan line, with the record a real run of it
/// would produce.
pub(crate) fn planned(line: PlanLine) -> RunResponse {
    let record = plan_record(&line);
    RunResponse::ok("Dry run planned.", Some(RunData::Plan(line))).with_record(record)
}

/// Report record for a dry-run plan line: a keep decision is a skip with
/// its reason, everything else is ok with nothing written yet.
pub(crate) fn plan_record(line: &PlanLine) -> ReportRecord {
    let (status, error) = match line.decision {
        PlanDecision::Skip => (FileStatus::Skipped, Some(OUTPUT_EXISTS)),
        PlanDecision::KeepValid => (FileStatus::Skipped, Some(VERIFIED_VALID)),
        _ => (FileStatus::Ok, None),
    };
    ReportRecord::new(ReportRecordInput {
        input_path: line.input.display().to_string(),
        output_path: line.output.display().to_string(),
        operation: planned_verb(&line.operation, true),
        status,
        input_bytes: input_size(&line.input),
        output_bytes: 0,
        elapsed_ms: 0,
        error: error.map(str::to_string),
    })
}

/// Media label for an NX dry-run plan line: the container the input names.
/// `nx.merge` and `nx.split` name theirs from the chosen format instead.
fn nx_media_label(input: &Path) -> Option<String> {
    let label = path_ext(input).to_ascii_uppercase();
    matches!(
        label.as_str(),
        "NSP" | "XCI" | "NCA" | "NSZ" | "XCZ" | "NCZ"
    )
    .then_some(label)
}

/// Stages an archive input for `operation`.
pub(crate) async fn stage_input(
    input: &Path,
    operation: &str,
    cancel: &CancelToken,
) -> Result<Option<ResolvedInput>> {
    stage_input_with_selection(input, operation, None, cancel).await
}

async fn stage_input_with_selection(
    input: &Path,
    operation: &str,
    selection: Option<crate::util::ArchiveSelection>,
    cancel: &CancelToken,
) -> Result<Option<ResolvedInput>> {
    let exts = find_op(operation).map_or(&[][..], OpSpec::input_exts);
    if exts.is_empty() {
        return Ok(None);
    }
    let input = input.to_path_buf();
    let cancel = cancel.clone();
    tokio::task::spawn_blocking(move || {
        crate::util::resolve_input_with_selection(&input, exts, selection, &cancel)
    })
    .await?
    .map(Some)
}

async fn probe_selection(
    input: &Path,
    op: &OpSpec,
    cancel: &CancelToken,
) -> Result<Option<crate::util::ArchiveSelection>> {
    let exts = op.input_exts();
    if exts.is_empty() {
        return Ok(None);
    }
    let input = input.to_path_buf();
    let cancel = cancel.clone();
    tokio::task::spawn_blocking(move || crate::util::probe_archive(&input, exts, &cancel)).await?
}

/// The file a conversion reads: the staged member, else `input` itself.
pub(crate) fn staged_path<'a>(resolved: &'a Option<ResolvedInput>, input: &'a Path) -> &'a Path {
    resolved.as_ref().map_or(input, ResolvedInput::path)
}

/// Bytes a conversion of `source` needs at the output: the operation's own
/// estimate when it has one, the referenced tracks for a cue or gdi sheet,
/// else the file.
async fn required_bytes(op: &OpSpec, req: &RunRequest, source: &Path, cancel: &CancelToken) -> u64 {
    if let Some(estimate) = op.required_bytes {
        let (req, cancel) = (req.clone(), cancel.clone());
        let path = source.to_path_buf();
        return tokio::task::spawn_blocking(move || estimate(&req, &path, &cancel))
            .await
            .unwrap_or_else(|_| file_len(source));
    }
    if has_ext(source, "cue") {
        return crate::disc::cue::referenced_files_size(source)
            .await
            .unwrap_or_else(|_| file_len(source));
    }
    if has_ext(source, "gdi") {
        let sheet = source.to_path_buf();
        let tracks_len = tokio::task::spawn_blocking(move || {
            crate::sega::katana::parse_gdi_index(&sheet)
                .ok()
                .map(|index| {
                    index
                        .track_paths(&sheet)
                        .iter()
                        .map(|path| file_len(path))
                        .sum()
                })
        })
        .await
        .ok()
        .flatten();
        return tracks_len.unwrap_or_else(|| file_len(source));
    }
    file_len(source)
}

/// Refuses the write when the output filesystem lacks `required_bytes` plus
/// headroom. The output dir may not exist yet, so the nearest existing
/// ancestor is probed; an unreadable filesystem does not block the run.
pub(crate) fn preflight_space(output_dir: &Path, required_bytes: u64) -> Result<()> {
    let probe = output_dir
        .ancestors()
        .find(|p| p.exists())
        .unwrap_or(output_dir);
    if let Ok(available) = available_space(probe)
        && space_shortfall(available, required_bytes, DEFAULT_SPACE_HEADROOM).is_some()
    {
        anyhow::bail!(
            "Not enough free space at {}: need about {}, only {} available. Skip the free space check to proceed anyway.",
            output_dir.display(),
            format_bytes(required_bytes.saturating_add(DEFAULT_SPACE_HEADROOM)),
            format_bytes(available),
        );
    }
    Ok(())
}

/// Total bytes written by a CHD extraction: the named output plus, for cue
/// sheets, every data file the sheet references.
pub(crate) fn extracted_output_size(output: &Path) -> u64 {
    let mut total = file_len(output);
    if has_ext(output, "cue")
        && let Ok(text) = std::fs::read_to_string(output)
    {
        let dir = output.parent().unwrap_or_else(|| Path::new("."));
        for line in text.lines() {
            if let Some(rest) = line.trim().strip_prefix("FILE ")
                && let Some(name) = rest.split('"').nth(1)
            {
                total += file_len(&dir.join(name));
            }
        }
    }
    total
}

/// Format-specific integrity check for the comparison card. Unlike
/// [`verify_existing_output`], this never treats "could not check" as a
/// pass: every arm classifies its error through the shared fail-closed
/// [`unverifiable`] filter, so a decode, parse, truncation, or hash
/// mismatch reports a failed verification and only cancellation, unusable
/// keys, worker-pool trouble, and environment io errors leave the check
/// without a verdict.
async fn run_comparison_verify(
    progress: &dyn ProgressReporter,
    output: &Path,
    target: OutputVerify,
    cancel: &CancelToken,
) -> Option<VerifyReport> {
    let report = |ok: bool, round_trip: bool| VerifyReport {
        ok,
        round_trip,
        verdict: if ok {
            VerifyVerdict::Verified
        } else {
            VerifyVerdict::Failed
        },
        message: if ok {
            "Verified"
        } else {
            "Verification failed"
        }
        .to_string(),
    };
    let could_not = |err: String| VerifyReport {
        ok: false,
        round_trip: false,
        verdict: VerifyVerdict::Unverified,
        message: format!("{COULD_NOT_VERIFY}{err}"),
    };
    // Zip, Archive and Raw reuse the overwrite-invalid check wholesale and only map
    // its verdict onto a report; only cancellation escapes it as an error.
    Some(match target {
        OutputVerify::None => return None,
        OutputVerify::Chd => {
            match crate::disc::chd::verify_chd(
                progress,
                output.to_path_buf(),
                None,
                false,
                cancel.clone(),
            )
            .await
            {
                Ok(()) => report(true, true),
                Err(e) if unverifiable(&e) => could_not(e.to_string()),
                Err(_) => report(false, false),
            }
        }
        OutputVerify::Cso => {
            match crate::cso::verify_cso(progress, output.to_path_buf(), true, cancel.clone()).await
            {
                Ok(()) => report(true, true),
                Err(e) if unverifiable(&e) => could_not(e.to_string()),
                Err(_) => report(false, false),
            }
        }
        OutputVerify::Rvz => {
            let output = output.to_path_buf();
            let cancel = cancel.clone();
            match tokio::task::spawn_blocking(move || {
                crate::nintendo::disc::rvz::verify_rvz_structure(&output, &cancel)
            })
            .await
            {
                Ok(Ok(structure)) => report(structure.ok(), false),
                Ok(Err(e)) if unverifiable(&e) => could_not(e.to_string()),
                Ok(Err(_)) => report(false, false),
                // The blocking task never produced a verdict:
                // infrastructure, not data, like the Chd/Cso worker pools.
                Err(e) => could_not(e.to_string()),
            }
        }
        OutputVerify::X1z => {
            match crate::microsoft::x1z::verify(output, progress, cancel.clone()).await {
                Ok(_) => report(true, true),
                Err(e) if unverifiable(&e) => could_not(e.to_string()),
                Err(_) => report(false, false),
            }
        }
        OutputVerify::Zip { .. }
        | OutputVerify::Archive { .. }
        | OutputVerify::Raw { .. }
        | OutputVerify::Files(_) => {
            match verify_existing_output(progress, output, target, cancel.clone()).await {
                Ok(VerifyOutcome::Valid) => report(true, false),
                Ok(VerifyOutcome::Invalid) => report(false, false),
                Ok(VerifyOutcome::Unverified(cause)) => could_not(cause),
                Err(e) => could_not(e.to_string()),
            }
        }
        OutputVerify::Nx(keys) => {
            if keys.header_key.is_none() {
                return Some(could_not("keyset has no header key".to_string()));
            }
            match crate::nintendo::nx::verify_container_async(
                output.to_path_buf(),
                *keys,
                progress,
                cancel.clone(),
            )
            .await
            {
                Ok(result) => report(result.ok, result.ok),
                Err(e) if unverifiable(&e) => could_not(e.to_string()),
                Err(_) => report(false, false),
            }
        }
    })
}

pub(crate) fn chd_options(req: &RunRequest) -> Result<ChdOptions> {
    Ok(ChdOptions {
        hunk_size: req.options.hunk_size,
        codecs: opt_chd_codecs(req)?,
        level: req.options.level,
        force: true,
        ps3_key: None,
        decrypt: false,
    })
}

pub(crate) fn rvz_options(req: &RunRequest) -> RvzCompressOptions {
    let mut opts = RvzCompressOptions::default();
    if let Some(level) = req.options.level {
        opts.compression_level = level;
    }
    if let Some(chunk_size) = req.options.chunk_size {
        opts.chunk_size = chunk_size;
    }
    opts
}

#[derive(Debug)]
pub(crate) struct PreparedOutput {
    pub(crate) output: Option<PathBuf>,
    pub(crate) line: Option<PlanLine>,
    /// True when a real run kept an existing output because it verified
    /// valid under `overwrite-invalid`. Never set for a dry run, and never
    /// for an operation carrying [`OutputVerify::None`]: an output nobody
    /// checked is never claimed valid.
    pub(crate) kept_valid: bool,
    /// True when an existing output failed verification under
    /// `overwrite-invalid` and the returned output path rewrites it. Set
    /// only for that verdict: a brand-new output never sets it, so callers
    /// announce a rewrite exactly when one replaces an invalid file.
    pub(crate) rewrite_invalid: bool,
    /// The real run's claim on `output`: the caller holds it until its
    /// write landed or failed, so no other run writes the path meanwhile.
    pub(crate) claim: Option<super::release::OutputClaim>,
}

/// An existing-output refusal carrying the [`OutputExists`] marker, so a
/// batched run skips the file the way [`prepare_output`]'s refusal does.
pub(crate) fn output_exists(desired: &Path, message: String) -> anyhow::Error {
    anyhow::Error::new(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        OutputExists(desired.to_path_buf()),
    ))
    .context(message)
}

/// Refusal of a directory output whose path is a file, before that path.
pub(crate) const OUTPUT_IS_FILE: &str =
    "output path exists and is a file, use --on-conflict overwrite to replace it: ";
/// Refusal of a directory output that holds files, before its path.
pub(crate) const OUTPUT_DIR_IN_USE: &str =
    "output directory is not empty, use overwrite to replace it: ";

/// Whether `policy` lets a write replace an occupied directory output:
/// `overwrite` does, `skip` and `overwrite-invalid` keep it, `rename` and
/// `error` refuse. The caller decides what counts as occupied; nothing is
/// touched here.
pub(crate) fn dir_conflict_write(desired: &Path, policy: ConflictPolicy) -> Result<bool> {
    if desired.is_file() {
        match policy {
            ConflictPolicy::Overwrite => Ok(true),
            ConflictPolicy::Skip | ConflictPolicy::OverwriteInvalid => Ok(false),
            _ => Err(output_exists(
                desired,
                format!("{OUTPUT_IS_FILE}{}", desired.display()),
            )),
        }
    } else {
        match policy {
            ConflictPolicy::Overwrite => Ok(true),
            ConflictPolicy::Skip | ConflictPolicy::OverwriteInvalid => Ok(false),
            ConflictPolicy::Rename => anyhow::bail!(
                "rename is not supported for directory outputs, use overwrite/skip/error: {}",
                desired.display()
            ),
            ConflictPolicy::Error => Err(output_exists(
                desired,
                format!("{OUTPUT_DIR_IN_USE}{}", desired.display()),
            )),
        }
    }
}

/// Directory-output twin of [`prepare_output`]. Directories cannot
/// auto-number, so `rename` is rejected; `skip` keeps a directory that
/// already holds files and `error` refuses it. `overwrite` removes an
/// existing file at the path and writes into a non-empty directory as is,
/// but refuses a path that is the input itself or a file inside a
/// directory input. A templated path takes its name from untrusted
/// metadata, which may spell any file or folder beside it, so `overwrite`
/// never writes over an occupied one.
pub(crate) fn prepare_output_dir(
    req: &RunRequest,
    input: &Path,
    desired: &Path,
    operation: &str,
) -> Result<PreparedOutput> {
    let policy = conflict_policy(req)?;
    let occupied =
        desired.is_file() || (desired.is_dir() && std::fs::read_dir(desired)?.next().is_some());
    let write = !occupied || dir_conflict_write(desired, policy)?;
    if write && occupied && req.options.output_template.is_some() {
        return Err(invalid_arg(if desired.is_file() {
            format!(
                "{} is a file where output_template names a folder; it is not replaced",
                desired.display()
            )
        } else {
            format!(
                "{} already holds files; an output template never replaces an existing folder",
                desired.display()
            )
        }));
    }
    if write {
        super::release::check_output_dir(desired)?;
    }
    if write && desired.is_file() {
        // `overwrite` removes the file at the output path, which would delete
        // the input before it is read when the two are the same file.
        if FileIdentity::probe(input).is_ok_and(|input_identity| {
            FileIdentity::probe(desired).is_ok_and(|identity| identity == input_identity)
        }) {
            return Err(invalid_arg(format!(
                "{} is the input file; writing the output there would delete it",
                desired.display()
            )));
        }
        // The input may be a directory (wup.decrypt takes a title folder):
        // overwriting a file inside it would delete part of the input even
        // though the paths differ. The entry is judged where it sits, so a
        // link inside the input counts and a link pointing in does not.
        if input.is_dir()
            && location_under_root(
                desired,
                &input.canonicalize().unwrap_or_else(|_| input.to_path_buf()),
            )
        {
            return Err(invalid_arg(format!(
                "{} is inside the input directory; writing the output there would delete part of it",
                desired.display()
            )));
        }
        if !req.dry_run {
            std::fs::remove_file(desired)?;
        }
    }
    let line = req.dry_run.then(|| PlanLine {
        operation: operation.to_string(),
        input: input.to_path_buf(),
        output: desired.to_path_buf(),
        decision: if !write {
            crate::util::PlanDecision::Skip
        } else if occupied {
            crate::util::PlanDecision::Overwrite
        } else {
            crate::util::PlanDecision::New
        },
        media: None,
        missing_keys: None,
    });
    if !write && !req.dry_run {
        log::info!("Skipped, output exists: {}", desired.display());
    }
    Ok(PreparedOutput {
        output: write.then(|| desired.to_path_buf()),
        line,
        kept_valid: false,
        rewrite_invalid: false,
        claim: None,
    })
}

pub(crate) async fn prepare_output(
    progress: &dyn ProgressReporter,
    req: &RunRequest,
    input: &Path,
    desired: &Path,
    operation: &str,
    verify: OutputVerify,
    cancel: &CancelToken,
) -> Result<PreparedOutput> {
    prepare_output_inner(
        progress,
        req,
        input,
        desired,
        operation,
        verify,
        cancel,
        false,
        false,
        &|_| Vec::new(),
    )
    .await
}

/// [`prepare_output`] with the rewrite announcement suppressed: organize
/// logs it only after its write guards pass. `released` is a dry run's
/// mirror of a source this run frees: the desired path still exists on
/// disk, but a real run finds it gone, so the dry run plans it as new.
/// `sidecars` names the files written beside an output path (a copied
/// set's tracks), which conflict and rename together with it.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn prepare_output_quiet(
    progress: &dyn ProgressReporter,
    req: &RunRequest,
    input: &Path,
    desired: &Path,
    operation: &str,
    verify: OutputVerify,
    cancel: &CancelToken,
    released: bool,
    sidecars: &dyn Fn(&Path) -> Vec<PathBuf>,
) -> Result<PreparedOutput> {
    prepare_output_inner(
        progress, req, input, desired, operation, verify, cancel, true, released, sidecars,
    )
    .await
}

/// File taking `output`'s slot: a CD-mode `chd.extract` also writes one bin per
/// track, so any existing `<stem>.bin` or `<stem> (Track N).bin` occupies the slot.
fn output_occupant(operation: &str, output: &Path) -> Option<PathBuf> {
    if output.exists() {
        Some(output.to_path_buf())
    } else if operation == "chd.extract"
        && output
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cue"))
    {
        crate::disc::chd::extract::possible_track_bins(output).find(|bin| bin.exists())
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
async fn prepare_output_inner(
    progress: &dyn ProgressReporter,
    req: &RunRequest,
    input: &Path,
    desired: &Path,
    operation: &str,
    verify: OutputVerify,
    cancel: &CancelToken,
    quiet_rewrite: bool,
    released: bool,
    sidecars: &dyn Fn(&Path) -> Vec<PathBuf>,
) -> Result<PreparedOutput> {
    let policy = conflict_policy(req)?;
    let absent = req.dry_run && released;
    let occupant = |path: &Path| {
        output_occupant(operation, path)
            .or_else(|| sidecars(path).into_iter().find(|sidecar| sidecar.exists()))
    };
    // A set with its sheet gone but a stale sidecar left is verified (and
    // found broken) like one whose sheet is still there.
    let verifiable = policy == ConflictPolicy::OverwriteInvalid
        && (desired.exists() || sidecars(desired).iter().any(|sidecar| sidecar.exists()));
    let resolution = if absent {
        ConflictResolution::Write(desired.to_path_buf())
    } else {
        resolve_conflict_by(desired, policy, occupant)?
    };
    if req.dry_run {
        let output = match &resolution {
            ConflictResolution::Write(p) => p.clone(),
            ConflictResolution::Skip => desired.to_path_buf(),
        };
        let decision = if absent {
            crate::util::PlanDecision::New
        } else if verifiable {
            match verify_existing(req, progress, desired, verify, cancel).await? {
                VerifyOutcome::Valid => crate::util::PlanDecision::KeepValid,
                VerifyOutcome::Invalid => crate::util::PlanDecision::RewriteInvalid,
                // Nobody checked this output, so a dry run cannot claim
                // it verified; a plain skip keeps the real run in step.
                VerifyOutcome::Unverified(_) => crate::util::PlanDecision::Skip,
            }
        } else if matches!(&resolution, ConflictResolution::Write(p) if p == desired)
            && occupant(desired).is_some()
        {
            crate::util::PlanDecision::Overwrite
        } else {
            crate::util::classify(desired, &resolution)
        };
        // The real run claims only a path it writes, so the plan checks only
        // that one, refused the way the claim would be.
        if !matches!(
            decision,
            crate::util::PlanDecision::Skip | crate::util::PlanDecision::KeepValid
        ) {
            super::release::check_output(&output, req.ctx.output_claim.is_some())?;
        }
        return Ok(PreparedOutput {
            output: Some(output.clone()),
            line: Some(PlanLine {
                operation: operation.to_string(),
                input: input.to_path_buf(),
                output,
                decision,
                media: None,
                missing_keys: None,
            }),
            kept_valid: false,
            rewrite_invalid: false,
            claim: None,
        });
    }

    let delete_source = req.ctx.output_claim.is_some();
    match resolution {
        ConflictResolution::Write(path) => Ok(PreparedOutput {
            claim: Some(super::release::claim_output(input, &path, delete_source)?),
            output: Some(path),
            line: None,
            kept_valid: false,
            rewrite_invalid: false,
        }),
        ConflictResolution::Skip if verifiable => {
            match verify_existing(req, progress, desired, verify, cancel).await? {
                VerifyOutcome::Valid => {
                    log::info!("Kept, output verified valid: {}", desired.display());
                    Ok(PreparedOutput {
                        output: None,
                        line: None,
                        kept_valid: true,
                        rewrite_invalid: false,
                        claim: None,
                    })
                }
                VerifyOutcome::Unverified(_) => {
                    log::info!("Kept, output exists (unverified): {}", desired.display());
                    Ok(PreparedOutput {
                        output: None,
                        line: None,
                        kept_valid: false,
                        rewrite_invalid: false,
                        claim: None,
                    })
                }
                VerifyOutcome::Invalid => {
                    if !quiet_rewrite {
                        log::info!(
                            "Rewriting, output failed verification: {}",
                            desired.display()
                        );
                    }
                    Ok(PreparedOutput {
                        claim: Some(super::release::claim_output(input, desired, delete_source)?),
                        output: Some(desired.to_path_buf()),
                        line: None,
                        kept_valid: false,
                        rewrite_invalid: true,
                    })
                }
            }
        }
        ConflictResolution::Skip => {
            let existing = occupant(desired);
            log::info!(
                "Skipped, output exists: {}",
                existing.as_deref().unwrap_or(desired).display()
            );
            Ok(PreparedOutput {
                output: None,
                line: None,
                kept_valid: false,
                rewrite_invalid: false,
                claim: None,
            })
        }
    }
}

/// Existing-output check for `overwrite-invalid`, through the request's hash
/// cache when one is attached so an unchanged valid output is not re-read.
async fn verify_existing(
    req: &RunRequest,
    progress: &dyn ProgressReporter,
    path: &Path,
    verify: OutputVerify,
    cancel: &CancelToken,
) -> Result<VerifyOutcome> {
    match req.ctx.hash_cache.as_deref() {
        Some(cache) => verify_existing_cached(cache, progress, path, verify, cancel.clone()).await,
        None => verify_existing_output(progress, path, verify, cancel.clone()).await,
    }
}

/// `output_size` measures what was written: [`extracted_output_size`] for
/// outputs that are a cue sheet plus its data files, [`file_len`] otherwise.
pub(crate) async fn run_file_op<F, Fut>(
    input: &Path,
    output: &Path,
    operation: &str,
    output_size: fn(&Path) -> u64,
    run: F,
) -> Result<RunResponse>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<()>>,
{
    if let Some(parent) = output.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let started = Instant::now();
    let input_bytes = input_size(input);
    run().await?;
    let output_bytes = output_size(output);
    let record = ReportRecord::new(ReportRecordInput {
        input_path: input.display().to_string(),
        output_path: output.display().to_string(),
        operation: record_verb(operation),
        status: FileStatus::Ok,
        input_bytes,
        output_bytes,
        elapsed_ms: elapsed_ms(started),
        error: None,
    });
    let mut response = RunResponse::ok(
        format!("Wrote {}", output.display()),
        Some(RunData::Comparison(RunComparisonData {
            comparison: comparison_data(input, output, input_bytes, output_bytes),
        })),
    )
    .with_record(record);
    if input_bytes == 0 && output_bytes == 0 {
        response.data = None;
    }
    Ok(response)
}

/// Shared directory-output prelude: resolve the output directory, short-circuit
/// a skip or a dry run, check free space, then run `run` into it. `run`
/// returns the bytes it wrote and any operation data for the response.
/// The directory is `default` unless `output_template` names it, which
/// stages the input first.
pub(crate) async fn dir_op<F, Fut>(
    req: &RunRequest,
    input: &Path,
    default: impl FnOnce() -> Result<PathBuf>,
    operation: &str,
    required_bytes: fn(&Path) -> u64,
    cancel: CancelToken,
    run: F,
) -> Result<RunResponse>
where
    F: FnOnce(PathBuf, PathBuf, CancelToken) -> Fut,
    Fut: std::future::Future<Output = Result<(u64, Option<RunData>)>>,
{
    let (desired, staged) = match staged_template_dir(req, input, operation, &cancel).await? {
        Some((dir, resolved)) => (dir, Some(resolved)),
        None => (default()?, None),
    };
    let plan = prepare_output_dir(req, input, &desired, operation)?;
    let Some(output) = plan.output else {
        return Ok(skipped(input, &desired, operation, None));
    };
    if let Some(line) = plan.line {
        return Ok(planned(line));
    }
    let resolved = match staged {
        Some(resolved) => resolved,
        None => stage_input(input, operation, &cancel).await?,
    };
    let source = staged_path(&resolved, input).to_path_buf();
    if !req.options.skip_space_check.unwrap_or(false) {
        preflight_space(&output, required_bytes(&source))?;
    }
    let started = Instant::now();
    let (output_bytes, data) = run(source, output.clone(), cancel).await?;
    Ok(
        RunResponse::ok(format!("Wrote {}", output.display()), data).with_record(dir_op_record(
            input,
            &output,
            operation,
            output_bytes,
            started,
        )),
    )
}

/// The output directory of a directory-output operation: the request's
/// `output`, else `options.output_dir`.
pub(crate) fn required_output_dir(req: &RunRequest) -> Result<PathBuf> {
    req.output
        .clone()
        .or_else(|| req.options.output_dir.clone())
        .ok_or_else(|| invalid_arg("output path is required"))
}

/// Record for a finished directory-output operation.
pub(crate) fn dir_op_record(
    input: &Path,
    output: &Path,
    operation: &str,
    output_bytes: u64,
    started: Instant,
) -> ReportRecord {
    ReportRecord::new(ReportRecordInput {
        input_path: input.display().to_string(),
        output_path: output.display().to_string(),
        operation: record_verb(operation),
        status: FileStatus::Ok,
        input_bytes: input_size(input),
        output_bytes,
        elapsed_ms: elapsed_ms(started),
        error: None,
    })
}

/// Bytes a record reports for its input. A directory input (a Wii U title
/// tree, an XISO source folder, a CDN dump) counts every file it holds, the
/// way the space preflight already sizes one.
fn input_size(input: &Path) -> u64 {
    if !input.is_dir() {
        if !has_ext(input, "wud") {
            return file_len(input);
        }
        // A game_part1.wud record reports the whole part set it converts.
        return crate::nintendo::wup::disc::sector_stream::discover_split_parts(input)
            .iter()
            .map(|part| file_len(part))
            .sum();
    }
    crate::util::fs::collect_all_files(input, None, &CancelToken::new())
        .map(|files| files.iter().map(|file| file_len(file)).sum())
        .unwrap_or(0)
}

/// A skip because the input is already in the target format, distinct from
/// a conflict-policy skip: there is no output path, and the record's error
/// carries the detection reason.
pub(crate) fn skipped_already_done(
    input: &Path,
    operation: &str,
    message: &str,
    reason: &dyn std::fmt::Display,
) -> RunResponse {
    RunResponse::ok(format!("Skipped {}: {message}", input.display()), None).with_record(
        ReportRecord::new(ReportRecordInput {
            input_path: input.display().to_string(),
            output_path: String::new(),
            operation: record_verb(operation),
            status: FileStatus::Skipped,
            input_bytes: 0,
            output_bytes: 0,
            elapsed_ms: 0,
            error: Some(reason.to_string()),
        }),
    )
}

/// Loads the NX keyset, searching for `prod.keys` around `basis`, the
/// input the user passed. A dry run falls back to an empty keyset and
/// reports why the real one is missing, so the plan line can flag it; a
/// real run refuses.
pub(crate) fn nx_keys_for_run(
    req: &RunRequest,
    basis: &Path,
) -> Result<(crate::nintendo::nx::KeySet, Option<String>)> {
    match crate::nintendo::nx::load_keyset(
        req.options.keys.as_deref(),
        &crate::nintendo::nx::keys_dirs(Some(key_basis(req, basis))),
    ) {
        Ok(keys) => Ok((keys, None)),
        Err(err) if req.dry_run => Ok((
            crate::nintendo::nx::KeySet::default(),
            Some(err.to_string()),
        )),
        Err(err) => Err(err.into()),
    }
}

/// A plain skip of an existing output; `detail`, the kept-valid marker for
/// an output that verified valid under `overwrite-invalid`, lands on the
/// record's error so batched runs can tell the two apart.
pub(crate) fn skipped(
    input: &Path,
    desired: &Path,
    operation: &str,
    detail: Option<String>,
) -> RunResponse {
    let existing = output_occupant(operation, desired);
    RunResponse::ok(
        format!(
            "Skipped existing {}",
            existing.as_deref().unwrap_or(desired).display()
        ),
        None,
    )
    .with_record(ReportRecord::new(ReportRecordInput {
        input_path: input.display().to_string(),
        output_path: desired.display().to_string(),
        operation: record_verb(operation),
        status: FileStatus::Skipped,
        input_bytes: 0,
        output_bytes: 0,
        elapsed_ms: 0,
        error: detail,
    }))
}

pub(crate) fn totals_for(record: &ReportRecord) -> ReportTotals {
    totals_for_records(std::slice::from_ref(record), record.elapsed_ms)
}

pub(crate) fn totals_for_records(records: &[ReportRecord], elapsed_ms: u64) -> ReportTotals {
    let mut totals = ReportTotals {
        total_files: records.len(),
        elapsed_ms,
        ..ReportTotals::default()
    };
    for record in records {
        match record.status {
            FileStatus::Ok => {
                totals.ok += 1;
                totals.total_input_bytes += record.input_bytes;
                totals.total_output_bytes += record.output_bytes;
            }
            FileStatus::Skipped => totals.skipped += 1,
            FileStatus::Failed => totals.failed += 1,
        }
    }
    totals
}

pub(crate) fn batch_message(totals: &ReportTotals) -> String {
    if totals.failed == 0 {
        format!(
            "{} files completed ({} ok, {} skipped).",
            totals.total_files, totals.ok, totals.skipped
        )
    } else {
        format!("{} of {} files failed.", totals.failed, totals.total_files)
    }
}

/// Output directory for one file of a recursive run: `output_dir` with the
/// file's subpath under `root` appended, so the run mirrors the source tree
/// instead of flattening it into one directory. An `output_template` already
/// carries its own layout, so it keeps the plain output directory as its base.
fn mirrored_output_dir(
    options: &RunOptions,
    output_dir: Option<&Path>,
    root: &Path,
    input: &Path,
) -> Option<PathBuf> {
    let dir = output_dir?;
    if options.output_template.is_some() {
        return Some(dir.to_path_buf());
    }
    Some(match input.strip_prefix(root).ok().and_then(Path::parent) {
        Some(rel) => dir.join(rel),
        None => dir.to_path_buf(),
    })
}

pub(crate) fn child_options(options: &RunOptions) -> RunOptions {
    let mut options = options.clone();
    options.recursive = None;
    options.report = None;
    options
}

/// Extensions a recursive run of `operation` scans.
pub(crate) fn batch_exts(operation: &str) -> Result<&'static [&'static str]> {
    find_op(operation)
        .and_then(|op| op.batch_exts)
        .ok_or_else(|| {
            invalid_arg(format!(
                "operation {operation:?} does not support recursive runs"
            ))
        })
}

/// The titles of a `wup.compress` run: `options.inputs`, else `fallback`,
/// the staged copy of `basis`.
pub(crate) fn wup_titles(
    req: &RunRequest,
    fallback: &Path,
    basis: &Path,
) -> Result<Vec<crate::nintendo::wup::TitleInput>> {
    let Some(inputs) = req.options.inputs.as_ref() else {
        return Ok(vec![crate::nintendo::wup::TitleInput {
            key_path: req.options.key.clone(),
            basis: Some(basis.to_path_buf()),
            ..crate::nintendo::wup::TitleInput::auto(fallback)
        }]);
    };
    let mut titles = Vec::with_capacity(inputs.len());
    for input in inputs {
        match input {
            WupTitleInputOption::Path(path) => {
                titles.push(crate::nintendo::wup::TitleInput::auto(path))
            }
            WupTitleInputOption::Object {
                path,
                format,
                key,
                key_path,
            } => {
                let format = format.as_deref().map(wup_format).transpose()?;
                titles.push(crate::nintendo::wup::TitleInput {
                    dir: path.clone(),
                    format,
                    key_path: key.clone().or_else(|| key_path.clone()),
                    basis: None,
                });
            }
        }
    }
    if titles.is_empty() {
        return Err(invalid_arg("options.inputs must not be empty"));
    }
    Ok(titles)
}

pub(crate) fn first_wup_input(req: &RunRequest) -> Option<PathBuf> {
    let first = req.options.inputs.as_ref()?.first()?;
    match first {
        WupTitleInputOption::Path(path) => Some(path.clone()),
        WupTitleInputOption::Object { path, .. } => Some(path.clone()),
    }
}

pub(crate) fn wup_format(value: &str) -> Result<crate::nintendo::wup::TitleInputFormat> {
    match value {
        "loadiine" => Ok(crate::nintendo::wup::TitleInputFormat::Loadiine),
        "nus" => Ok(crate::nintendo::wup::TitleInputFormat::Nus),
        "disc" => Ok(crate::nintendo::wup::TitleInputFormat::Disc),
        other => Err(invalid_arg(format!("invalid WUP input format {other:?}"))),
    }
}

/// The path keys and seeds for `input` are looked up beside: the organize
/// unit `input` was staged or patched from, else `input` itself.
pub(crate) fn key_basis<'a>(req: &'a RunRequest, input: &'a Path) -> &'a Path {
    req.ctx.key_basis.as_deref().unwrap_or(input)
}

pub(crate) fn required_input(req: &RunRequest) -> Result<PathBuf> {
    req.input
        .clone()
        .ok_or_else(|| invalid_arg("input path is required"))
}

/// The request's explicit output, else `default` re-rooted into `output_dir`
/// or shaped by `output_template`. Template tokens read `source`, the file
/// the conversion consumes (an archive's extracted member); `input` stands
/// in for `req.input` when the request names none (a bundle given only as
/// `options.inputs`), so the template still sits beside a real input.
pub(crate) fn output_or(
    req: &RunRequest,
    input: &Path,
    source: &Path,
    default: impl FnOnce() -> PathBuf,
) -> Result<PathBuf> {
    let template = output_template(req)?;
    if let Some(output) = req.output.clone() {
        return Ok(output);
    }
    let derived = default();
    if let Some(template) = template {
        let input = req.input.as_deref().unwrap_or(input);
        let ext = derived.extension().and_then(|s| s.to_str()).unwrap_or("");
        let mut tokens = template_tokens(req, input, source, ext);
        // The names of dump and title folders hold dots, so the last part is
        // no extension.
        if source.is_dir()
            && matches!(
                req.operation.as_str(),
                "x1z.compress" | "ps3.compress" | "ps4.to_zar" | "ps4.to-zar" | "ps5.compress"
            )
            && let Some(name) = derived.file_stem().and_then(|name| name.to_str())
        {
            tokens.basename = name.to_string();
        }
        let path = template_base(req, input).join(crate::util::apply_template(template, &tokens)?);
        check_templated_output(req, input, &path)?;
        return Ok(path);
    }
    Ok(crate::util::place_in_dir(
        &derived,
        req.options.output_dir.as_deref(),
    ))
}

/// The request's `output_template`, refused next to an explicit output.
pub(crate) fn output_template(req: &RunRequest) -> Result<Option<&str>> {
    let template = req.options.output_template.as_deref();
    if req.output.is_some() && template.is_some() {
        return Err(invalid_arg(
            "output_template conflicts with an explicit output path",
        ));
    }
    Ok(template)
}

/// The metadata options template tokens for `input` are read with.
pub(crate) fn info_options(req: &RunRequest, input: &Path) -> crate::info::InfoOptions {
    crate::info::InfoOptions {
        keys_path: req.options.keys.clone(),
        parent_path: None,
        key: req.options.key.clone(),
        basis: Some(key_basis(req, input).to_path_buf()),
        seeddb: req.options.seeddb.clone(),
    }
}

/// Template tokens from the metadata of `source`, the file the operation
/// reads. Blocking: it reads the metadata.
fn template_tokens(
    req: &RunRequest,
    input: &Path,
    source: &Path,
    ext: &str,
) -> crate::util::TemplateTokens {
    let info = crate::info::read_info(source, &info_options(req, input)).ok();
    crate::util::TemplateTokens::new(info.as_ref(), source, ext)
}

/// The folder a resolved template joins: `options.output_dir`, else beside
/// `input`.
pub(crate) fn template_base(req: &RunRequest, input: &Path) -> PathBuf {
    req.options
        .output_dir
        .clone()
        .or_else(|| input.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Every input the request names: its own (`input` when `req.input` names
/// none) first, then each `options.inputs` path.
fn request_inputs(req: &RunRequest, input: &Path) -> Vec<PathBuf> {
    let mut inputs = vec![req.input.clone().unwrap_or_else(|| input.to_path_buf())];
    inputs.extend(
        req.options
            .inputs
            .iter()
            .flatten()
            .map(|entry| match entry {
                WupTitleInputOption::Path(path) | WupTitleInputOption::Object { path, .. } => {
                    path.clone()
                }
            }),
    );
    inputs
}

/// [`check_templated_set`] for one templated file output of `input`. The
/// op's own file input is left to the guard where the op writes, which
/// refuses an overwrite of it under its own message.
fn check_templated_output(req: &RunRequest, input: &Path, path: &Path) -> Result<()> {
    let inputs = request_inputs(req, input);
    let others: Vec<PathBuf> = inputs
        .iter()
        .filter(|other| other.is_dir() || **other != inputs[0])
        .cloned()
        .collect();
    check_templated_set(req, &others, [path])
}

/// The folder `template` names for a folder-output operation, `{ext}`
/// empty, resolved off the async runtime. A folder that is, holds, or lies
/// inside an input (its own, one the request lists, or one a templated
/// recursive run walked) is refused: writing there could replace it. A
/// folder `source` (a Wii U title folder) names `{basename}` by its whole
/// name, which `file_stem` would cut at a dot.
pub(crate) async fn template_output_dir(
    req: &RunRequest,
    template: &str,
    input: &Path,
    source: &Path,
) -> Result<PathBuf> {
    let (req, template, input, source) = (
        req.clone(),
        template.to_owned(),
        input.to_path_buf(),
        source.to_path_buf(),
    );
    tokio::task::spawn_blocking(move || -> Result<PathBuf> {
        let mut tokens = template_tokens(&req, &input, &source, "");
        if source.is_dir()
            && let Some(name) = source.file_name().and_then(|name| name.to_str())
        {
            tokens.basename = name.to_string();
        }
        let dir =
            template_base(&req, &input).join(crate::util::apply_template(&template, &tokens)?);
        let real_dir = real_layout(&dir);
        let request = request_inputs(&req, &input);
        let overlap = request
            .iter()
            .find(|input| paths_overlap(&dir, input) || location_under_root(input, &real_dir))
            .cloned()
            .or_else(|| {
                let batch = req.ctx.templated.as_deref()?;
                ancestor_in(&dir, &batch.input_ids).or_else(|| {
                    batch
                        .locations
                        .range(real_dir.clone()..)
                        .next()
                        .filter(|held| held.starts_with(&real_dir))
                        .cloned()
                })
            });
        if let Some(input) = overlap {
            return Err(invalid_arg(format!(
                "output_template resolves to {}, which overlaps the input {}",
                dir.display(),
                input.display()
            )));
        }
        check_templated_set(&req, &[], [dir.as_path()])?;
        Ok(dir)
    })
    .await?
}

/// With `output_template` set, stages `input` and names the output folder
/// from the staged member. The staged input comes back so the run reads it
/// without extracting the archive again.
pub(crate) async fn staged_template_dir(
    req: &RunRequest,
    input: &Path,
    operation: &str,
    cancel: &CancelToken,
) -> Result<Option<(PathBuf, Option<ResolvedInput>)>> {
    let Some(template) = output_template(req)? else {
        return Ok(None);
    };
    let resolved = stage_input(input, operation, cancel).await?;
    let dir = template_output_dir(req, template, input, staged_path(&resolved, input)).await?;
    Ok(Some((dir, resolved)))
}

/// Template tokens for one Switch title of a split or rebuild, as if
/// `source` held only `full` and its related titles; without `full`, the
/// `source` basename stands in.
pub(crate) fn nx_title_tokens(
    full: Option<crate::nintendo::nx::info::NxFullInfo>,
    source: &Path,
    ext: &str,
) -> crate::util::TemplateTokens {
    let info = full.map(|full| {
        crate::info::InfoResult::Nx(crate::nintendo::nx::info::NxInfo {
            full: Some(full),
            ..Default::default()
        })
    });
    crate::util::TemplateTokens::new(info.as_ref(), source, ext)
}

/// What a templated recursive run shares with its children, so a templated
/// name never replaces a walked input or another child's output.
pub(crate) struct TemplatedBatch {
    /// Identities of the walked folders, which no templated path may enter.
    folder_ids: HashSet<FileIdentity>,
    /// Identities of every walked input.
    input_ids: HashSet<FileIdentity>,
    /// Where every walked input sits and what it resolves to, so a
    /// templated folder holding one is found.
    locations: BTreeSet<PathBuf>,
    /// The names earlier children took, each with the input that took it;
    /// only kept when the policy writes over existing outputs.
    claimed: Option<std::sync::Mutex<HashMap<String, PathBuf>>>,
}

/// Whether `policy` writes over an existing output.
fn overwrites(policy: Result<ConflictPolicy>) -> bool {
    matches!(
        policy,
        Ok(ConflictPolicy::Overwrite | ConflictPolicy::OverwriteInvalid)
    )
}

/// The existing folder at or above `path`'s real layout, `path` included,
/// whose identity is one of `ids`.
fn ancestor_in(path: &Path, ids: &HashSet<FileIdentity>) -> Option<PathBuf> {
    if ids.is_empty() {
        return None;
    }
    real_layout(path)
        .ancestors()
        .find(|dir| FileIdentity::probe(dir).is_ok_and(|id| ids.contains(&id)))
        .map(Path::to_path_buf)
}

/// A comparable spelling of a target that may not exist yet: its real
/// layout, NFC-normalized and case-folded, as a case-insensitive volume
/// maps such spellings to one file.
fn output_key(path: &Path) -> String {
    use unicode_normalization::UnicodeNormalization;
    fold_name_case(
        &real_layout(path)
            .to_string_lossy()
            .nfc()
            .collect::<String>(),
    )
}

/// Refuses templated `paths` that would replace an input or one another.
/// Always: a path at or under a folder input (`inputs`, or one a templated
/// recursive run walked), and two paths naming one file. When the policy
/// writes over existing outputs, also a path that is one of `inputs`, a
/// walked input other than the request's own (its op guards that one), or
/// a name an earlier child of the run took; other policies leave those to
/// the normal conflict handling. The names this request takes are then
/// claimed for the run. Existing files compare by identity, so links and
/// aliased spellings count, and names by [`output_key`].
pub(crate) fn check_templated_set<'a>(
    req: &RunRequest,
    inputs: &[PathBuf],
    paths: impl IntoIterator<Item = &'a Path>,
) -> Result<()> {
    let batch = req.ctx.templated.as_deref();
    let overwrite = overwrites(conflict_policy(req));
    let ids = |dirs_only: bool| -> HashSet<FileIdentity> {
        inputs
            .iter()
            .filter(|input| !dirs_only || input.is_dir())
            .filter_map(|input| FileIdentity::probe(input).ok())
            .collect()
    };
    let (folder_ids, input_ids) = (ids(true), ids(false));
    let own = req
        .input
        .as_deref()
        .and_then(|input| FileIdentity::probe(input).ok());
    let mut claimed = batch
        .and_then(|batch| batch.claimed.as_ref())
        .map(|claimed| {
            claimed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        });
    let mut seen_ids = HashSet::new();
    let mut seen_keys = HashSet::new();
    for path in paths {
        if let Some(folder) = ancestor_in(path, &folder_ids)
            .or_else(|| batch.and_then(|batch| ancestor_in(path, &batch.folder_ids)))
        {
            return Err(invalid_arg(format!(
                "output_template resolves to {}, inside the input folder {}; writing there could replace the input",
                path.display(),
                folder.display()
            )));
        }
        let id = FileIdentity::probe(path).ok();
        if overwrite
            && id.as_ref().is_some_and(|id| {
                input_ids.contains(id)
                    || (own.as_ref() != Some(id)
                        && batch.is_some_and(|batch| batch.input_ids.contains(id)))
            })
        {
            return Err(invalid_arg(format!(
                "output_template resolves to the input {}; overwriting it would replace that input",
                path.display()
            )));
        }
        let key = output_key(path);
        if let Some(owner) = claimed
            .as_ref()
            .and_then(|claimed| claimed.get(&key))
            .filter(|owner| Some(owner.as_path()) != req.input.as_deref())
        {
            return Err(invalid_arg(format!(
                "output_template resolves to {}, which {} of this run already writes",
                path.display(),
                owner.display()
            )));
        }
        if id.is_some_and(|id| !seen_ids.insert(id)) || !seen_keys.insert(key) {
            return Err(invalid_arg(format!(
                "output_template resolves two titles to {}",
                path.display()
            )));
        }
    }
    if let Some(claimed) = &mut claimed {
        let owner = req.input.clone().unwrap_or_default();
        for key in seen_keys {
            claimed.entry(key).or_insert_with(|| owner.clone());
        }
    }
    Ok(())
}

pub(crate) fn opt_chd_codecs(req: &RunRequest) -> Result<Option<Vec<ChdCodec>>> {
    req.options
        .codecs
        .as_ref()
        .map(|names| {
            names
                .iter()
                .map(|name| name.parse::<ChdCodec>())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|err| invalid_arg(err.to_string()))
        })
        .transpose()
}

pub(crate) fn conflict_policy(req: &RunRequest) -> Result<ConflictPolicy> {
    let Some(value) = req.options.on_conflict.as_deref() else {
        return Ok(req.ctx.default_conflict.unwrap_or(ConflictPolicy::Error));
    };
    match value {
        "error" => Ok(ConflictPolicy::Error),
        "overwrite" => Ok(ConflictPolicy::Overwrite),
        "skip" => Ok(ConflictPolicy::Skip),
        "rename" => Ok(ConflictPolicy::Rename),
        "overwrite-invalid" | "overwrite_invalid" => Ok(ConflictPolicy::OverwriteInvalid),
        other => Err(invalid_arg(format!("invalid on_conflict value {other:?}"))),
    }
}

pub(crate) fn cso_format(value: &str) -> Result<CsoFormat> {
    match value {
        "cso" | "CSO" => Ok(CsoFormat::Cso),
        "zso" | "ZSO" => Ok(CsoFormat::Zso),
        "dax" | "DAX" => Err(invalid_arg(
            "DAX is decode-only and cannot be a compression target",
        )),
        other => Err(invalid_arg(format!("invalid CSO format {other:?}"))),
    }
}

pub(crate) fn disc_mode(value: Option<&str>) -> Result<Option<DiscMode>> {
    match value {
        None | Some("auto") => Ok(None),
        Some("cd") => Ok(Some(DiscMode::Cd)),
        Some("dvd") => Ok(Some(DiscMode::Dvd)),
        Some("ld") => Ok(Some(DiscMode::Ld)),
        Some(other) => Err(invalid_arg(format!("invalid CHD mode {other:?}"))),
    }
}

pub(crate) fn nx_mode(
    value: &str,
    block_size_exp: Option<u32>,
) -> Result<crate::nintendo::nx::NczMode> {
    match value {
        "solid" => Ok(crate::nintendo::nx::NczMode::Solid),
        "block" => Ok(crate::nintendo::nx::NczMode::Block {
            size_exp: block_size_exp
                .map(u8::try_from)
                .transpose()
                .map_err(|_| invalid_arg("options.block_size_exp must fit in u8"))?
                .unwrap_or(20),
        }),
        other => Err(invalid_arg(format!("invalid NX mode {other:?}"))),
    }
}

pub(crate) fn comparison_data(
    input: &Path,
    output: &Path,
    input_bytes: u64,
    output_bytes: u64,
) -> ComparisonData {
    let ratio_pct = (input_bytes > 0).then(|| {
        let saved = (1.0 - output_bytes as f64 / input_bytes as f64) * 100.0;
        (saved * 10.0).round() / 10.0
    });
    ComparisonData {
        input_bytes,
        output_bytes,
        ratio_pct,
        // A folder has no format, and its name can hold dots.
        input_format: if input.is_dir() {
            String::new()
        } else {
            path_ext(input).to_ascii_uppercase()
        },
        output_format: path_ext(output).to_ascii_uppercase(),
        output_sha1: None,
        verify: None,
    }
}

pub(crate) fn path_ext(path: &Path) -> &str {
    path.extension().and_then(|s| s.to_str()).unwrap_or("")
}

pub(crate) fn elapsed_ms(started: Instant) -> u64 {
    started.elapsed().as_millis().min(u64::MAX as u128) as u64
}

#[cfg(test)]
mod tests {
    use super::super::{run_json, run_json_with_progress};
    use super::*;
    use serde_json::json;
    use std::io::Write;

    fn write_iso(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, (0..4 * 2048).map(|i| i as u8).collect::<Vec<_>>()).unwrap();
        path
    }

    async fn write_cd_chd(dir: &Path) -> (PathBuf, Vec<u8>) {
        let chds = dir.join("chds");
        let payload = vec![0u8; 4 * 2352];
        std::fs::write(dir.join("cd.bin"), &payload).unwrap();
        let cue = dir.join("cd.cue");
        std::fs::write(
            &cue,
            "FILE \"cd.bin\" BINARY\r\n  TRACK 01 MODE1/2352\r\n    INDEX 01 00:00:00\r\n",
        )
        .unwrap();
        let compress = json!({
            "operation": "chd.compress",
            "input": cue,
            "options": { "mode": "cd", "output_dir": chds }
        });
        let res = run_json(&compress.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        (chds.join("cd.chd"), payload)
    }

    async fn write_dvd_chd(dir: &Path) -> (PathBuf, Vec<u8>) {
        let chds = dir.join("chds");
        let payload = crate::disc::chd::test_fixtures::mixed_iso(3);
        let iso = dir.join("dvd.iso");
        std::fs::write(&iso, &payload).unwrap();
        let compress = json!({
            "operation": "chd.compress",
            "input": iso,
            "options": { "mode": "dvd", "output_dir": chds }
        });
        let res = run_json(&compress.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        (chds.join("dvd.chd"), payload)
    }

    fn write_zip(archive: &Path, entries: &[(&str, &[u8])]) {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(archive).unwrap());
        let opts: zip::write::SimpleFileOptions =
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (member, data) in entries {
            zip.start_file(*member, opts).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    #[tokio::test]
    async fn chd_compress_checks_a_3k3y_member_with_the_key_beside_its_archive_or_given() {
        // A decrypted 3k3y dump whose region ends look encrypted: only a key
        // that finds no partial decrypt lets its watermark be zeroed.
        let plain = crate::sony::ps3::fs::tests::build_ps3_game_iso(None);
        let mut image = plain.clone();
        image[0xF70..0xF80].copy_from_slice(b"Encrypted 3K BLD");
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("Game.zip");
        write_zip(&zip, &[("Game.iso", &image)]);
        let sibling = dir.path().join("Game.dkey");
        let given = dir.path().join("keys/mine.dkey");
        std::fs::create_dir_all(given.parent().unwrap()).unwrap();
        std::fs::write(&given, "24".repeat(16)).unwrap();

        for (case, key, expected) in [
            ("no key", None, &image),
            ("sibling", None, &plain),
            ("--key", Some(&given), &plain),
        ] {
            if case == "sibling" {
                std::fs::write(&sibling, "24".repeat(16)).unwrap();
            } else {
                let _ = std::fs::remove_file(&sibling);
            }
            let chd = dir.path().join("Game.chd");
            let out = dir.path().join("out.iso");
            let compress = json!({
                "operation": "chd.compress", "input": zip, "output": chd,
                "options": { "key": key, "on_conflict": "overwrite", "skip_space_check": true }
            });
            let res = run_json(&compress.to_string(), CancelToken::new()).await;
            assert!(res.ok, "{case}: {res:?}");
            let extract = json!({
                "operation": "chd.extract", "input": chd, "output": out,
                "options": { "on_conflict": "overwrite", "skip_space_check": true }
            });
            let res = run_json(&extract.to_string(), CancelToken::new()).await;
            assert!(res.ok, "{case}: {res:?}");
            assert!(std::fs::read(&out).unwrap() == *expected, "{case}");
        }
    }

    #[tokio::test]
    async fn wup_compress_of_an_archive_finds_the_disc_key_beside_the_archive() {
        use crate::nintendo::wup::disc::SECTOR_SIZE;
        use crate::nintendo::wup::disc::partition_table::{
            DECRYPTED_AREA_SIGNATURE, PARTITION_TOC_OFFSET,
        };
        const KEY: [u8; 16] = [0x5C; 16];
        // An empty partition table: the key fits it, and the compress fails
        // later for want of a game partition.
        let mut toc = vec![0u8; SECTOR_SIZE];
        toc[..4].copy_from_slice(&DECRYPTED_AREA_SIGNATURE);
        crate::util::aes::aes128_cbc_encrypt_nopad(&KEY, &[0; 16], &mut toc).unwrap();
        let mut wud = vec![0u8; PARTITION_TOC_OFFSET as usize];
        wud.extend_from_slice(&toc);
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("Game.zip");
        write_zip(&zip, &[("Game.wud", &wud)]);
        let req = json!({
            "operation": "wup.compress",
            "input": zip,
            "output": dir.path().join("Game.wua"),
        })
        .to_string();
        let missing = "no Wii U disc key";

        let res = run_json(&req, CancelToken::new()).await;
        assert!(res.message.contains(missing), "{res:?}");
        std::fs::write(dir.path().join("Game.key"), KEY).unwrap();
        let res = run_json(&req, CancelToken::new()).await;
        assert!(!res.ok && !res.message.contains(missing), "{res:?}");
    }

    fn write_tar(archive: &Path, gz: bool, entries: &[(&str, &[u8])]) {
        let file = std::fs::File::create(archive).unwrap();
        let writer: Box<dyn std::io::Write> = if gz {
            Box::new(flate2::write::GzEncoder::new(
                file,
                flate2::Compression::fast(),
            )) as Box<dyn std::io::Write>
        } else {
            Box::new(file)
        };
        let mut builder = tar::Builder::new(writer);
        for (name, data) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append_data(&mut header, *name, *data).unwrap();
        }
        builder.into_inner().unwrap();
    }

    /// Cancels the token when the verify pass starts, after the conversion
    /// itself has finished.
    struct CancelOnVerify(CancelToken);

    impl ProgressReporter for CancelOnVerify {
        fn start(&self, _: u64, msg: &str) {
            if msg.starts_with("Verifying") {
                self.0.cancel();
            }
        }
        fn inc(&self, _: u64) {}
        fn finish(&self) {}
    }

    #[tokio::test]
    async fn verify_after_cancel_reports_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let input = write_iso(dir.path(), "game.iso");
        let cancel = CancelToken::new();
        let req = json!({
            "operation": "cso.compress",
            "input": input,
            "options": { "verify_after": true }
        });
        let res =
            run_json_with_progress(&req.to_string(), &CancelOnVerify(cancel.clone()), cancel).await;
        assert_eq!(res.status, RunStatus::Cancelled.as_i32(), "{res:?}");
    }

    /// A `.gdi` set needs the space of the track files it names, not the
    /// sheet's own few bytes.
    #[tokio::test]
    async fn required_bytes_sums_a_gdi_sets_tracks() {
        let dir = tempfile::tempdir().unwrap();
        for (name, len) in [
            ("track01.bin", 300 * 2352),
            ("track02.raw", 200 * 2352),
            ("track03.bin", 100 * 2048),
        ] {
            std::fs::write(dir.path().join(name), vec![0u8; len]).unwrap();
        }
        let gdi = dir.path().join("game.gdi");
        std::fs::write(
            &gdi,
            "3\n\
             1 0 4 2352 track01.bin 0\n\
             2 450 0 2352 track02.raw 0\n\
             3 45000 4 2048 track03.bin 0\n",
        )
        .unwrap();

        let op = find_op("chd.compress").expect("chd.compress op");
        let req = RunRequest {
            schema: None,
            operation: "chd.compress".to_string(),
            input: Some(gdi.clone()),
            output: None,
            config: None,
            preset: None,
            options: RunOptions::default(),
            ctx: crate::runner::models::RunContext::default(),
            dry_run: false,
        };
        let bytes = required_bytes(op, &req, &gdi, &CancelToken::new()).await;
        assert_eq!(bytes, (300 * 2352 + 200 * 2352 + 100 * 2048) as u64);
    }

    /// An encrypted CIA named `game.cia` in `dir`, built by encrypting a
    /// decrypted synthetic CIA through the encrypt path.
    #[cfg(feature = "embedded-keys")]
    async fn write_encrypted_cia(dir: &Path) -> PathBuf {
        use crate::nintendo::ctr::test_fixtures::{
            SYNTH_CIA_TITLE_ID, make_ncch_header_bytes, synth_cia_with_content,
        };
        use sha2::{Digest, Sha256};

        let content = make_ncch_header_bytes(SYNTH_CIA_TITLE_ID);
        let mut hash = [0u8; 32];
        hash.copy_from_slice(&Sha256::digest(&content));
        let (_plain_tmp, plain) = synth_cia_with_content(
            SYNTH_CIA_TITLE_ID,
            vec![(0, 0, content.clone(), hash)],
            content,
            false,
        );
        let encrypted = dir.join("game.cia");
        crate::nintendo::ctr::encrypt_rom(
            &plain,
            &encrypted,
            &crate::nintendo::ctr::seed::SeedSource::default(),
            &crate::util::NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();
        encrypted
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn ctr_compress_decrypt_matches_the_ctr_decrypt_output() {
        let dir = tempfile::tempdir().unwrap();
        let input = write_encrypted_cia(dir.path()).await;
        let decrypt = json!({ "operation": "ctr.decrypt", "input": input });
        let res = run_json(&decrypt.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let compress = json!({
            "operation": "ctr.compress",
            "input": input,
            "options": { "decrypt": true }
        });
        let res = run_json(&compress.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");

        let restored = dir.path().join("restored.cia");
        crate::nintendo::ctr::z3ds::decompress_rom(
            &dir.path().join("game.zcia"),
            &restored,
            &crate::util::NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(
            std::fs::read(&restored).unwrap(),
            std::fs::read(dir.path().join("game.decrypted.cia")).unwrap()
        );
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn ctr_compress_decrypt_allow_encrypted_compresses_an_undecryptable_rom_as_is() {
        use crate::nintendo::ctr::test_fixtures::{SYNTH_CIA_TITLE_ID, write_undecryptable_cia};
        let dir = tempfile::tempdir().unwrap();
        let input = write_undecryptable_cia(dir.path(), "game.cia", SYNTH_CIA_TITLE_ID);
        let refused = json!({
            "operation": "ctr.compress",
            "input": input,
            "options": { "decrypt": true }
        });
        let res = run_json(&refused.to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
        assert!(!dir.path().join("game.zcia").exists());

        let compress = json!({
            "operation": "ctr.compress",
            "input": input,
            "options": { "decrypt": true, "allow_encrypted": true }
        });
        let res = run_json(&compress.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let warned = warnings(&res);
        assert_eq!(warned.len(), 1, "{warned:?}");
        assert!(warned[0].contains("game.cia"), "{warned:?}");

        let restored = dir.path().join("restored.cia");
        crate::nintendo::ctr::z3ds::decompress_rom(
            &dir.path().join("game.zcia"),
            &restored,
            &crate::util::NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(
            std::fs::read(&restored).unwrap(),
            std::fs::read(&input).unwrap()
        );
    }

    #[cfg(not(feature = "embedded-keys"))]
    #[tokio::test]
    async fn ctr_compress_decrypt_without_keys_compresses_as_is_only_when_allowed() {
        use crate::nintendo::ctr::test_fixtures::{
            SYNTH_CIA_TITLE_ID, make_ncch_header_bytes, synth_cia_with_content,
        };
        let dir = tempfile::tempdir().unwrap();
        let content = make_ncch_header_bytes(SYNTH_CIA_TITLE_ID);
        let hash = <sha2::Sha256 as sha2::Digest>::digest(&content).into();
        let (_tmp, built) = synth_cia_with_content(
            SYNTH_CIA_TITLE_ID,
            vec![(0, 0, content.clone(), hash)],
            content,
            true,
        );
        let bytes = std::fs::read(built).unwrap();
        let input = dir.path().join("game.cia");
        std::fs::write(&input, &bytes).unwrap();

        let refused = json!({
            "operation": "ctr.compress",
            "input": input,
            "options": { "decrypt": true }
        });
        let res = run_json(&refused.to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
        assert!(!dir.path().join("game.zcia").exists());

        let compress = json!({
            "operation": "ctr.compress",
            "input": input,
            "options": { "decrypt": true, "allow_encrypted": true }
        });
        let res = run_json(&compress.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let warned = warnings(&res);
        assert_eq!(warned.len(), 1, "{warned:?}");
        assert!(warned[0].contains("game.cia"), "{warned:?}");

        let restored = dir.path().join("restored.cia");
        crate::nintendo::ctr::z3ds::decompress_rom(
            &dir.path().join("game.zcia"),
            &restored,
            &crate::util::NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&restored).unwrap(), bytes);
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn ctr_compress_without_decrypt_still_refuses_an_encrypted_cia() {
        let dir = tempfile::tempdir().unwrap();
        let input = write_encrypted_cia(dir.path()).await;
        let req = json!({ "operation": "ctr.compress", "input": input });

        let res = run_json(&req.to_string(), CancelToken::new()).await;

        assert!(
            !res.ok && res.message.contains("appears to be encrypted"),
            "{res:?}"
        );
        assert!(!dir.path().join("game.zcia").exists());
    }

    #[tokio::test]
    async fn x1z_compress_required_bytes_stops_counting_on_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = r#"<Package><Identity Name="ContosoRacer" Publisher="CN=Publisher"
            Version="1.0.0.0" ProcessorArchitecture="x64"/></Package>"#;
        std::fs::write(dir.path().join("AppxManifest.xml"), manifest).unwrap();
        std::fs::write(dir.path().join("level.bin"), vec![1u8; 1 << 20]).unwrap();
        let op = find_op("x1z.compress").expect("x1z.compress op");
        let req: RunRequest = serde_json::from_value(json!({
            "operation": "x1z.compress",
            "input": dir.path(),
        }))
        .unwrap();

        let cancel = CancelToken::new();
        assert_eq!(
            required_bytes(op, &req, dir.path(), &cancel).await,
            (1 << 20) + manifest.len() as u64
        );
        cancel.cancel();
        assert_eq!(
            required_bytes(op, &req, dir.path(), &cancel).await,
            file_len(dir.path())
        );
    }

    #[tokio::test]
    async fn ctr_compress_required_bytes_doubles_only_with_decrypt() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.cia");
        std::fs::write(&input, vec![0u8; 4096]).unwrap();
        let op = find_op("ctr.compress").expect("ctr.compress op");
        let mut req: RunRequest = serde_json::from_value(json!({
            "operation": "ctr.compress",
            "input": input,
        }))
        .unwrap();

        assert_eq!(
            required_bytes(op, &req, &input, &CancelToken::new()).await,
            file_len(&input)
        );
        req.options.decrypt = Some(false);
        assert_eq!(
            required_bytes(op, &req, &input, &CancelToken::new()).await,
            file_len(&input)
        );
        req.options.decrypt = Some(true);
        assert_eq!(
            required_bytes(op, &req, &input, &CancelToken::new()).await,
            2 * file_len(&input)
        );
    }

    /// A flipped hunk byte is a verified integrity failure: the CHD's payload
    /// is incompressible noise, so its hunks are stored raw and the flip
    /// survives decode to fail the map entry's CRC-16: a mismatch verdict,
    /// never a could-not-run.
    #[tokio::test]
    async fn comparison_verify_reports_a_flipped_hunk_byte_as_failed() {
        use crate::disc::chd::convert_iso_to_chd;
        let dir = tempfile::tempdir().unwrap();
        let mut iso = vec![0u8; 4 * 16 * 1024];
        let mut state = 0x1234_5678_9ABC_DEF0u64;
        for byte in iso.iter_mut() {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            *byte = state as u8;
        }
        let iso_path = dir.path().join("game.iso");
        std::fs::write(&iso_path, &iso).unwrap();
        let chd_path = dir.path().join("game.chd");
        convert_iso_to_chd(
            &crate::util::NoProgress,
            iso_path,
            chd_path.clone(),
            ChdOptions {
                hunk_size: None,
                codecs: None,
                level: None,
                force: false,
                ps3_key: None,
                decrypt: false,
            },
            CancelToken::new(),
        )
        .await
        .unwrap();
        let mut bytes = std::fs::read(&chd_path).unwrap();
        let mid = bytes.len() / 2;
        bytes[mid] ^= 0xFF;
        std::fs::write(&chd_path, &bytes).unwrap();

        let report = run_comparison_verify(
            &crate::util::NoProgress,
            &chd_path,
            OutputVerify::Chd,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert!(!report.ok, "{report:?}");
        assert_eq!(report.verdict, VerifyVerdict::Failed, "{report:?}");
        assert_eq!(report.message, "Verification failed");
    }

    /// A verify that cannot read its input at all never produces a verdict:
    /// the report says could-not-verify, not "Verification failed".
    #[tokio::test]
    async fn comparison_verify_reports_an_unreadable_output_as_could_not_verify() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.chd");
        let report = run_comparison_verify(
            &crate::util::NoProgress,
            &missing,
            OutputVerify::Chd,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert!(!report.ok, "{report:?}");
        assert_eq!(report.verdict, VerifyVerdict::Unverified, "{report:?}");
        assert!(
            report
                .message
                .starts_with(crate::runner::models::COULD_NOT_VERIFY),
            "{}",
            report.message
        );
    }

    /// A truncated RVZ is a failed verification, not a could-not-run: the
    /// fail-closed classifier reads truncation as the container being
    /// broken, so the comparison card never shows a green pass or a
    /// transient-looking unverified state for it.
    #[tokio::test]
    async fn comparison_verify_reports_a_truncated_rvz_as_failed() {
        use crate::nintendo::disc::rvz::RvzCompressOptions;
        use crate::nintendo::dol::test_fixtures::make_fake_gamecube_iso;
        let dir = tempfile::tempdir().unwrap();
        let iso = dir.path().join("game.iso");
        std::fs::write(&iso, make_fake_gamecube_iso(5 * 1024 * 1024 + 123)).unwrap();
        let rvz = dir.path().join("game.rvz");
        crate::nintendo::disc::rvz::compress_disc(
            &iso,
            &rvz,
            RvzCompressOptions::default(),
            &crate::util::NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();
        // The group table closes the file, so cutting the tail removes it
        // along with the last group's data: either way, not valid.
        let full = std::fs::read(&rvz).unwrap();
        std::fs::write(&rvz, &full[..full.len() - 4096]).unwrap();

        let report = run_comparison_verify(
            &crate::util::NoProgress,
            &rvz,
            OutputVerify::Rvz,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert!(!report.ok, "{report:?}");
        assert_eq!(report.verdict, VerifyVerdict::Failed, "{report:?}");
        assert_eq!(report.message, "Verification failed");
    }

    /// A flipped byte inside a CSO's compressed block data decodes to
    /// garbage the full pass rejects: a verified failure under the
    /// fail-closed classifier, never a could-not-run.
    #[tokio::test]
    async fn comparison_verify_reports_a_flipped_cso_block_as_failed() {
        use crate::cso::models::CsoFormat;
        use crate::cso::writer::write_cso_blocking;
        let dir = tempfile::tempdir().unwrap();
        let iso = dir.path().join("game.iso");
        let data: Vec<u8> = (0..8 * 2048usize).map(|i| (i / 7) as u8).collect();
        std::fs::write(&iso, &data).unwrap();
        let packed = dir.path().join("game.cso");
        write_cso_blocking(
            &iso,
            std::fs::File::create(&packed).unwrap(),
            CsoFormat::Cso,
            2048,
            0,
            &std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            &CancelToken::new(),
        )
        .unwrap();
        let mut bytes = std::fs::read(&packed).unwrap();
        // Past the header and index, inside compressed block data.
        let data_start = 0x18 + (8 + 1) * 4;
        let mid = data_start + (bytes.len() - data_start) / 2;
        bytes[mid] ^= 0xFF;
        std::fs::write(&packed, &bytes).unwrap();

        let report = run_comparison_verify(
            &crate::util::NoProgress,
            &packed,
            OutputVerify::Cso,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert!(!report.ok, "{report:?}");
        assert_eq!(report.verdict, VerifyVerdict::Failed, "{report:?}");
        assert_eq!(report.message, "Verification failed");
    }

    #[tokio::test]
    async fn read_only_batch_skips_space_preflight() {
        let dir = tempfile::tempdir().unwrap();
        // A sparse file claims far more than any test volume has free.
        std::fs::File::create(dir.path().join("game.cso"))
            .unwrap()
            .set_len(1 << 43)
            .unwrap();
        let req = json!({
            "operation": "cso.verify",
            "input": dir.path(),
            "options": { "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(!res.message.contains("free space"), "{}", res.message);
        assert_eq!(res.totals.unwrap().total_files, 1);
    }

    #[tokio::test]
    async fn dry_run_on_archive_does_not_extract() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("game.zip");
        write_zip(&archive, &[("member.iso", b"payload-bytes")]);
        // Corrupt the stored member so listing still works but extraction
        // fails its CRC check: a passing dry run proves nothing was extracted.
        let mut bytes = std::fs::read(&archive).unwrap();
        let at = bytes
            .windows(b"payload-bytes".len())
            .position(|w| w == b"payload-bytes")
            .unwrap();
        bytes[at..at + 13].copy_from_slice(b"XXXXXXXXXXXXX");
        std::fs::write(&archive, bytes).unwrap();

        let req = json!({ "operation": "cso.compress", "input": archive, "dry_run": true });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert_eq!(
            res.records[0].output_path,
            dir.path().join("member.cso").display().to_string()
        );

        let req = json!({ "operation": "cso.compress", "input": archive });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
    }

    #[tokio::test]
    async fn single_dry_run_returns_record_and_writes_report() {
        let dir = tempfile::tempdir().unwrap();
        let input = write_iso(dir.path(), "game.iso");
        std::fs::write(dir.path().join("game.cso"), b"x").unwrap();
        let report = dir.path().join("report.json");
        let req = json!({
            "operation": "cso.compress",
            "input": input,
            "dry_run": true,
            "options": { "on_conflict": "skip", "report": report }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let record = &res.records[0];
        assert_eq!(record.operation, "compress (dry run)");
        assert_eq!(record.status, FileStatus::Skipped);
        assert_eq!(record.error.as_deref(), Some("output exists"));
        assert_eq!(record.input_bytes, 4 * 2048);
        assert_eq!(
            record.output_path,
            dir.path().join("game.cso").display().to_string()
        );
        assert_eq!(res.totals.unwrap().skipped, 1);
        assert!(report.exists());
    }

    #[tokio::test]
    async fn verify_after_sets_sha1_and_verify() {
        let dir = tempfile::tempdir().unwrap();
        let input = write_iso(dir.path(), "game.iso");
        let req = json!({
            "operation": "cso.compress",
            "input": input,
            "options": { "verify_after": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        let comparison = &data["comparison"];
        assert_eq!(comparison["output_sha1"].as_str().unwrap().len(), 40);
        assert_eq!(comparison["verify"]["ok"], true);
        assert_eq!(comparison["verify"]["round_trip"], true);
        assert_eq!(comparison["verify"]["message"], "Verified");
    }

    #[tokio::test]
    async fn skip_space_check_bypasses_preflight() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.chd");
        // A sparse file claims far more than any test volume has free.
        std::fs::File::create(&input)
            .unwrap()
            .set_len(1 << 43)
            .unwrap();
        let req = json!({ "operation": "chd.to_cso", "input": input });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(!res.ok);
        assert!(
            res.message
                .ends_with("Skip the free space check to proceed anyway."),
            "{}",
            res.message
        );

        let req = json!({
            "operation": "chd.to_cso",
            "input": input,
            "options": { "skip_space_check": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(!res.ok);
        assert!(!res.message.contains("free space"), "{}", res.message);
    }

    #[tokio::test]
    async fn chd_dry_run_plan_has_media() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.cue");
        std::fs::write(&input, b"FILE \"game.bin\" BINARY\n").unwrap();
        let req = json!({ "operation": "chd.compress", "input": input, "dry_run": true });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        assert_eq!(data["media"], "CD");
    }

    #[tokio::test]
    async fn wup_to_wux_skips_continuation_and_wux_input() {
        let dir = tempfile::tempdir().unwrap();
        // A continuation part is converted together with its
        // game_part1.wud sibling, so a run over it alone skips.
        let part1 = dir.path().join("game_part1.wud");
        std::fs::write(&part1, b"part1").unwrap();
        let input = dir.path().join("game_part2.wud");
        std::fs::write(&input, b"continuation").unwrap();
        let req = json!({ "operation": "wup.to_wux", "input": input });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert_eq!(res.records[0].status, FileStatus::Skipped);
        assert_eq!(res.records[0].output_path, "");
        assert!(!dir.path().join("game_part2.wux").exists());

        // A WUX input is already the target format.
        let wux_input = dir.path().join("image.wux");
        crate::nintendo::wup::disc::wux_reader::write_wux_for_test(
            &wux_input,
            &[[0xAA; crate::nintendo::wup::disc::sector_stream::SECTOR_SIZE]],
        )
        .unwrap();
        let req = json!({ "operation": "wup.to_wux", "input": wux_input });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert_eq!(res.records[0].status, FileStatus::Skipped);
        assert_eq!(res.records[0].output_path, "");
    }

    #[test]
    fn prepare_output_dir_policies() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("title");
        let out = dir.path().join("out");
        let req = |policy: &str, dry_run: bool| RunRequest {
            schema: None,
            operation: "wup.decrypt".to_string(),
            input: Some(input.clone()),
            output: Some(out.clone()),
            config: None,
            preset: None,
            options: RunOptions {
                on_conflict: Some(policy.to_string()),
                ..RunOptions::default()
            },
            dry_run,
            ctx: Default::default(),
        };
        let prepared =
            prepare_output_dir(&req("error", false), &input, &out, "wup.decrypt").unwrap();
        assert_eq!(prepared.output.as_deref(), Some(out.as_path()));

        std::fs::create_dir(&out).unwrap();
        let prepared =
            prepare_output_dir(&req("error", false), &input, &out, "wup.decrypt").unwrap();
        assert!(prepared.output.is_some(), "empty dir is writable");

        std::fs::write(out.join("x"), b"x").unwrap();
        let err =
            prepare_output_dir(&req("error", false), &input, &out, "wup.decrypt").unwrap_err();
        assert!(err.to_string().starts_with("output directory is not empty"));
        let err =
            prepare_output_dir(&req("rename", false), &input, &out, "wup.decrypt").unwrap_err();
        assert!(
            err.to_string()
                .starts_with("rename is not supported for directory outputs")
        );
        let prepared =
            prepare_output_dir(&req("skip", false), &input, &out, "wup.decrypt").unwrap();
        assert!(prepared.output.is_none());
        let prepared = prepare_output_dir(
            &req("overwrite-invalid", false),
            &input,
            &out,
            "wup.decrypt",
        )
        .unwrap();
        assert!(prepared.output.is_none());
        let prepared =
            prepare_output_dir(&req("overwrite", false), &input, &out, "wup.decrypt").unwrap();
        assert!(prepared.output.is_some());

        let prepared =
            prepare_output_dir(&req("overwrite", true), &input, &out, "wup.decrypt").unwrap();
        assert_eq!(
            prepared.line.unwrap().decision,
            crate::util::PlanDecision::Overwrite
        );
        let prepared = prepare_output_dir(&req("skip", true), &input, &out, "wup.decrypt").unwrap();
        assert_eq!(
            prepared.line.unwrap().decision,
            crate::util::PlanDecision::Skip
        );
    }

    #[test]
    fn pack_required_bytes_counts_folder_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("games");
        std::fs::create_dir_all(folder.join("sub")).unwrap();
        std::fs::write(folder.join("a.nsp"), [0u8; 10]).unwrap();
        std::fs::write(folder.join("sub/b.nsp"), [0u8; 5]).unwrap();
        let file = dir.path().join("c.nsp");
        std::fs::write(&file, [0u8; 3]).unwrap();
        let req = RunRequest {
            schema: None,
            operation: "nx.pack".to_string(),
            input: Some(file.clone()),
            output: None,
            config: None,
            preset: None,
            options: RunOptions {
                inputs: Some(vec![
                    WupTitleInputOption::Path(folder),
                    WupTitleInputOption::Path(file.clone()),
                ]),
                ..RunOptions::default()
            },
            dry_run: false,
            ctx: Default::default(),
        };

        assert_eq!(pack_required_bytes(&req, &file), 18);
    }

    /// `overwrite` removes a file at a directory output's path, so an output
    /// that names the input itself, spells it differently but resolves to it,
    /// or sits inside a directory input (a link there included) is refused,
    /// on a dry run too, and the input survives.
    #[test]
    fn prepare_output_dir_never_removes_its_input() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.nsp");
        std::fs::write(&input, b"nsp").unwrap();
        let dotted = dir.path().join(".").join("game.nsp");
        let title = dir.path().join("title");
        std::fs::create_dir(&title).unwrap();
        let tmd = title.join("title.tmd");
        std::fs::write(&tmd, b"tmd").unwrap();
        #[cfg(unix)]
        let linked = {
            let link = title.join("outside.tik");
            std::os::unix::fs::symlink(&input, &link).unwrap();
            link
        };

        let mut cases: Vec<(&std::path::Path, &std::path::Path, &[u8])> =
            vec![(&input, &input, b"nsp"), (&input, &dotted, b"nsp")];
        #[cfg(unix)]
        cases.push((&title, &linked, b"nsp"));
        cases.push((&title, &tmd, b"tmd"));

        for dry_run in [false, true] {
            for (case_input, desired, content) in &cases {
                let req = RunRequest {
                    schema: None,
                    operation: "wup.decrypt".to_string(),
                    input: Some((*case_input).to_path_buf()),
                    output: Some((*desired).to_path_buf()),
                    config: None,
                    preset: None,
                    options: RunOptions {
                        on_conflict: Some("overwrite".to_string()),
                        ..RunOptions::default()
                    },
                    dry_run,
                    ctx: Default::default(),
                };
                let err = prepare_output_dir(&req, case_input, desired, "wup.decrypt")
                    .expect_err("the input must survive");
                assert!(
                    err.downcast_ref::<crate::runner::InvalidArgument>()
                        .is_some(),
                    "{err}"
                );
                assert_eq!(&std::fs::read(desired).unwrap(), content);
            }
        }
    }

    /// An Nx target with no header key is unverifiable: `overwrite-invalid`
    /// keeps the existing output rather than rewriting it, but (unlike a
    /// verified match) never claims it valid.
    #[tokio::test]
    async fn prepare_output_keeps_an_unverifiable_nx_output_without_claiming_it_valid() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("title.nsp");
        let desired = dir.path().join("title.nsz");
        std::fs::write(&input, b"input").unwrap();
        std::fs::write(&desired, b"stale nsz").unwrap();

        let req = RunRequest {
            schema: None,
            operation: "nx.compress".to_string(),
            input: Some(input.clone()),
            output: None,
            config: None,
            preset: None,
            options: RunOptions {
                on_conflict: Some("overwrite-invalid".to_string()),
                ..RunOptions::default()
            },
            dry_run: false,
            ctx: Default::default(),
        };
        let prepared = prepare_output(
            &crate::util::NoProgress,
            &req,
            &input,
            &desired,
            "nx.compress",
            OutputVerify::Nx(Box::default()),
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert!(prepared.output.is_none(), "kept, not rewritten");
        assert!(
            !prepared.kept_valid,
            "nobody checked it, so it is not claimed valid"
        );
        assert_eq!(std::fs::read(&desired).unwrap(), b"stale nsz");
    }

    /// `rewrite_invalid` is set only when an existing output verified
    /// invalid: a fresh output and a kept-valid output never announce a
    /// rewrite.
    #[tokio::test]
    async fn prepare_output_flags_a_rewrite_only_for_an_invalid_existing_output() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.bin");
        let desired = dir.path().join("game.out");
        std::fs::write(&input, b"payload").unwrap();
        let crc = crate::util::hash::CRC32.checksum(b"payload");
        let verify = || OutputVerify::Raw {
            crc,
            size: b"payload".len() as u64,
        };
        let req = RunRequest {
            schema: None,
            operation: "organize".to_string(),
            input: Some(input.clone()),
            output: None,
            config: None,
            preset: None,
            options: RunOptions {
                on_conflict: Some("overwrite-invalid".to_string()),
                ..RunOptions::default()
            },
            dry_run: false,
            ctx: Default::default(),
        };
        let prepare = || async {
            prepare_output_quiet(
                &crate::util::NoProgress,
                &req,
                &input,
                &desired,
                "copy",
                verify(),
                &CancelToken::new(),
                false,
                &|_| Vec::new(),
            )
            .await
            .unwrap()
        };

        // Nothing at the path: a fresh write, not a rewrite.
        let fresh = prepare().await;
        assert!(fresh.output.is_some());
        assert!(!fresh.rewrite_invalid, "a fresh output is no rewrite");
        // Its claim holds the path until the write it stands for is done.
        drop(fresh);

        // A valid output is kept.
        std::fs::write(&desired, b"payload").unwrap();
        let kept = prepare().await;
        assert!(kept.kept_valid && !kept.rewrite_invalid);

        // A corrupt output is rewritten and says so.
        std::fs::write(&desired, b"corrupt!").unwrap();
        let rewritten = prepare().await;
        assert!(rewritten.output.is_some());
        assert!(rewritten.rewrite_invalid, "an invalid output is rewritten");
    }

    /// A dry run over an existing output that nobody can check
    /// (`OutputVerify::None`) plans a plain skip (the real run keeps the
    /// file), and its record says "output exists", not a verified keep.
    #[tokio::test]
    async fn dry_run_with_unverifiable_output_plans_a_plain_skip() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("title.nsp");
        let desired = dir.path().join("title.nsz");
        std::fs::write(&input, b"input").unwrap();
        std::fs::write(&desired, b"existing").unwrap();

        let req = RunRequest {
            schema: None,
            operation: "nx.compress".to_string(),
            input: Some(input.clone()),
            output: None,
            config: None,
            preset: None,
            options: RunOptions {
                on_conflict: Some("overwrite-invalid".to_string()),
                ..RunOptions::default()
            },
            dry_run: true,
            ctx: Default::default(),
        };
        let prepared = prepare_output(
            &crate::util::NoProgress,
            &req,
            &input,
            &desired,
            "nx.compress",
            OutputVerify::None,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        let line = prepared.line.expect("dry run plans a line");
        assert_eq!(line.decision, crate::util::PlanDecision::Skip);

        let record = plan_record(&line);
        assert_eq!(record.status, FileStatus::Skipped);
        assert_eq!(record.error.as_deref(), Some("output exists"));
    }

    #[tokio::test]
    async fn archive_input_extracted() {
        let dir = tempfile::tempdir().unwrap();
        let iso = write_iso(dir.path(), "member.iso");
        let archive = dir.path().join("game.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        let opts: zip::write::SimpleFileOptions =
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zip.start_file("member.iso", opts).unwrap();
        zip.write_all(&std::fs::read(&iso).unwrap()).unwrap();
        zip.finish().unwrap();
        std::fs::remove_file(&iso).unwrap();

        let req = json!({ "operation": "cso.compress", "input": archive });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert!(dir.path().join("member.cso").exists());
        assert_eq!(res.records[0].input_path, archive.display().to_string());
    }

    #[tokio::test]
    async fn chd_to_cso_dry_run_derives_member_output_next_to_archive() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("disc.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        let opts: zip::write::SimpleFileOptions =
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zip.start_file("game.chd", opts).unwrap();
        zip.write_all(b"not a real chd").unwrap();
        zip.finish().unwrap();

        let req = json!({ "operation": "chd.to_cso", "input": archive, "dry_run": true });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        assert_eq!(data["input"].as_str(), archive.to_str());
        assert_eq!(
            data["output"].as_str(),
            dir.path().join("game.cso").to_str()
        );
        assert!(!dir.path().join("game.cso").exists());
    }

    #[tokio::test]
    async fn chd_extract_dry_run_names_target_by_flavour() {
        let dir = tempfile::tempdir().unwrap();
        let (dvd_chd, _) = write_dvd_chd(dir.path()).await;
        let (cd_chd, _) = write_cd_chd(dir.path()).await;

        for (chd, mode, expected) in [(&dvd_chd, "dvd", "dvd.iso"), (&cd_chd, "cd", "cd.cue")] {
            let plan = json!({
                "operation": "chd.extract",
                "input": chd,
                "dry_run": true
            });
            let res = run_json(&plan.to_string(), CancelToken::new()).await;
            assert!(res.ok, "{mode}: {res:?}");
            let data = serde_json::to_value(res.data.unwrap()).unwrap();
            assert_eq!(
                data["output"].as_str(),
                chd.with_file_name(expected).to_str(),
                "{mode}"
            );
        }

        // An archive member has no basis on disk, so the flavour has to come
        // off the staged member: this dry run does extract it.
        let zips = dir.path().join("zips");
        std::fs::create_dir(&zips).unwrap();
        let archive = zips.join("disc.zip");
        write_zip(&archive, &[("cd.chd", &std::fs::read(&cd_chd).unwrap())]);
        let plan = json!({ "operation": "chd.extract", "input": archive, "dry_run": true });
        let res = run_json(&plan.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        assert_eq!(data["output"].as_str(), zips.join("cd.cue").to_str());
        assert!(!zips.join("cd.cue").exists());
    }

    #[tokio::test]
    async fn chd_extract_settles_explicit_output_before_planning() {
        let dir = tempfile::tempdir().unwrap();
        let (chd_path, payload) = write_cd_chd(dir.path()).await;
        let chds = chd_path.parent().unwrap();

        let output = chds.join("out");
        let extract = json!({
            "operation": "chd.extract",
            "input": chd_path,
            "output": output
        });
        let res = run_json(&extract.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert_eq!(
            res.records[0].output_path,
            output.with_extension("cue").display().to_string()
        );
        assert!(output.with_extension("cue").exists());
        assert_eq!(
            std::fs::read(output.with_extension("bin")).unwrap(),
            payload
        );
        assert!(!output.exists());

        let invalid_output = chds.join("x.iso");
        let plan = json!({
            "operation": "chd.extract",
            "input": chd_path,
            "output": invalid_output,
            "dry_run": true
        });
        let res = run_json(&plan.to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
        assert_eq!(res.status, RunStatus::InvalidArgument.as_i32(), "{res:?}");
        assert!(!invalid_output.exists());
        assert!(!invalid_output.with_extension("cue").exists());
        assert!(!invalid_output.with_extension("bin").exists());

        let output_dir = chds.join("folder");
        std::fs::create_dir(&output_dir).unwrap();
        let extract = json!({
            "operation": "chd.extract",
            "input": chd_path,
            "output": output_dir
        });
        let res = run_json(&extract.to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
        assert_eq!(res.status, RunStatus::InvalidArgument.as_i32(), "{res:?}");
        assert!(!output_dir.with_extension("cue").exists());
        assert!(!output_dir.with_extension("bin").exists());
    }

    #[tokio::test]
    async fn chd_extract_template_preserves_dotted_names_and_directories() {
        let dir = tempfile::tempdir().unwrap();
        let (chd_path, payload) = write_cd_chd(dir.path()).await;
        let dotted_input = chd_path.with_file_name("Game v1.1.chd");
        std::fs::rename(&chd_path, &dotted_input).unwrap();
        let output_dir = dir.path().join("extracted");
        let existing_dir = output_dir.join("Game v1.1");
        std::fs::create_dir_all(&existing_dir).unwrap();

        let extract = json!({
            "operation": "chd.extract",
            "input": dotted_input,
            "options": {
                "output_dir": output_dir,
                "output_template": "{basename}",
                "on_conflict": "error"
            }
        });
        let res = run_json(&extract.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let cue_path = output_dir.join("Game v1.1.cue");
        assert_eq!(res.records[0].output_path, cue_path.display().to_string());
        let sheet = crate::disc::cue::CueParser::new(&cue_path)
            .parse()
            .await
            .unwrap();
        assert_eq!(sheet.files[0].filename, "Game v1.1.bin");
        assert_eq!(
            std::fs::read(cue_path.with_extension("bin")).unwrap(),
            payload
        );
    }

    #[tokio::test]
    async fn chd_extract_dvd_ignores_unrelated_bin() {
        let dir = tempfile::tempdir().unwrap();
        let (chd_path, payload) = write_dvd_chd(dir.path()).await;
        let chds = chd_path.parent().unwrap();

        let output = chds.join("x.iso");
        let unrelated_bin = output.with_extension("bin");
        let existing_bin = b"keep this unrelated bin";
        std::fs::write(&unrelated_bin, existing_bin).unwrap();
        let extract = json!({
            "operation": "chd.extract",
            "input": chd_path,
            "output": output,
            "options": { "on_conflict": "error" }
        });
        let res = run_json(&extract.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert_eq!(std::fs::read(&output).unwrap(), payload);
        assert_eq!(std::fs::read(&unrelated_bin).unwrap(), existing_bin);
    }

    #[tokio::test]
    async fn chd_extract_refuses_input_as_output() {
        let dir = tempfile::tempdir().unwrap();
        let (dvd_chd, _) = write_dvd_chd(dir.path()).await;
        let dvd_bytes = std::fs::read(&dvd_chd).unwrap();
        let misnamed_dvd = dir.path().join("game.iso");
        std::fs::copy(&dvd_chd, &misnamed_dvd).unwrap();
        let (cd_chd, _) = write_cd_chd(dir.path()).await;
        let cd_bytes = std::fs::read(&cd_chd).unwrap();
        let misnamed_cd = dir.path().join("game.bin");
        std::fs::copy(&cd_chd, &misnamed_cd).unwrap();
        let archive = dir.path().join("games.zip");
        write_zip(&archive, &[("dvd.chd", &dvd_bytes)]);
        let archive_bytes = std::fs::read(&archive).unwrap();

        for (input, output, original) in [
            (&misnamed_dvd, Some(&misnamed_dvd), dvd_bytes.as_slice()),
            (&misnamed_dvd, None, dvd_bytes.as_slice()),
            (&misnamed_cd, None, cd_bytes.as_slice()),
            (&archive, Some(&archive), archive_bytes.as_slice()),
        ] {
            let extract = json!({
                "operation": "chd.extract",
                "input": input,
                "output": output,
                "options": { "on_conflict": "overwrite" }
            });
            let res = run_json(&extract.to_string(), CancelToken::new()).await;
            assert!(!res.ok, "{res:?}");
            assert_eq!(res.status, RunStatus::InvalidArgument.as_i32(), "{res:?}");
            assert_eq!(std::fs::read(input).unwrap().as_slice(), original);
        }
    }

    #[tokio::test]
    async fn chd_extract_conflict_policy_covers_sidecar_bin() {
        let dir = tempfile::tempdir().unwrap();
        let (chd_path, payload) = write_cd_chd(dir.path()).await;
        let chds = chd_path.parent().unwrap();

        let existing_bin = b"keep this bin unchanged";
        let bin_path = chds.join("cd.bin");
        std::fs::write(&bin_path, existing_bin).unwrap();
        let request = |policy, dry_run| {
            json!({
                "operation": "chd.extract",
                "input": chd_path,
                "dry_run": dry_run,
                "options": { "on_conflict": policy }
            })
        };

        let plan = run_json(&request("overwrite", true).to_string(), CancelToken::new()).await;
        assert!(plan.ok, "{plan:?}");
        let Some(RunData::Plan(line)) = plan.data else {
            panic!("expected extraction plan");
        };
        assert_eq!(line.decision, PlanDecision::Overwrite);
        assert!(!chds.join("cd.cue").exists());
        assert_eq!(std::fs::read(&bin_path).unwrap(), existing_bin);

        let errored = run_json(&request("error", false).to_string(), CancelToken::new()).await;
        assert!(!errored.ok, "{errored:?}");
        assert!(
            errored.message.contains(bin_path.to_str().unwrap()),
            "{errored:?}"
        );
        assert!(!chds.join("cd.cue").exists());
        assert_eq!(std::fs::read(&bin_path).unwrap(), existing_bin);

        for policy in ["skip", "overwrite-invalid"] {
            let skipped = run_json(&request(policy, false).to_string(), CancelToken::new()).await;
            assert!(skipped.ok, "{policy}: {skipped:?}");
            assert_eq!(skipped.records[0].status, FileStatus::Skipped);
            assert!(
                skipped.message.contains(bin_path.to_str().unwrap()),
                "{policy}: {skipped:?}"
            );
            assert_eq!(
                skipped.records[0].output_path,
                chds.join("cd.cue").display().to_string()
            );
            assert!(!chds.join("cd.cue").exists());
            assert_eq!(std::fs::read(&bin_path).unwrap(), existing_bin);
        }

        let renamed = run_json(&request("rename", false).to_string(), CancelToken::new()).await;
        assert!(renamed.ok, "{renamed:?}");
        let renamed_cue = chds.join("cd (1).cue");
        let sheet = crate::disc::cue::CueParser::new(&renamed_cue)
            .parse()
            .await
            .unwrap();
        assert_eq!(sheet.files[0].filename, "cd (1).bin");
        assert_eq!(
            std::fs::read(renamed_cue.with_extension("bin")).unwrap(),
            payload
        );
        assert!(!chds.join("cd.cue").exists());
        assert_eq!(std::fs::read(&bin_path).unwrap(), existing_bin);
    }

    #[tokio::test]
    async fn chd_extract_conflict_policy_covers_track_bins() {
        let dir = tempfile::tempdir().unwrap();
        let (chd_path, _) = write_cd_chd(dir.path()).await;
        let chds = chd_path.parent().unwrap();

        let existing_bin = b"keep this track bin unchanged";
        let bin_path = chds.join("cd (Track 2).bin");
        std::fs::write(&bin_path, existing_bin).unwrap();
        let extract = json!({
            "operation": "chd.extract",
            "input": chd_path,
            "options": { "on_conflict": "error" }
        });
        let res = run_json(&extract.to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
        assert!(res.message.contains(bin_path.to_str().unwrap()), "{res:?}");
        assert!(!chds.join("cd.cue").exists());
        assert_eq!(std::fs::read(&bin_path).unwrap(), existing_bin);
    }

    #[tokio::test]
    async fn batch_conflict_error_skips_instead_of_failing() {
        let dir = tempfile::tempdir().unwrap();
        write_iso(dir.path(), "game.iso");
        std::fs::write(dir.path().join("game.cso"), b"x").unwrap();
        let req = json!({
            "operation": "cso.compress",
            "input": dir.path(),
            "options": { "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let totals = res.totals.unwrap();
        assert_eq!((totals.ok, totals.skipped, totals.failed), (0, 1, 0));
        assert_eq!(res.records[0].status, FileStatus::Skipped);
    }

    #[tokio::test]
    async fn batch_totals_count_bytes_of_converted_files_only() {
        let dir = tempfile::tempdir().unwrap();
        let converted_iso = write_iso(dir.path(), "a.iso");
        let skipped_iso = write_iso(dir.path(), "b.iso");
        std::fs::write(dir.path().join("b.cso"), b"x").unwrap();
        let req = json!({
            "operation": "cso.compress",
            "input": dir.path(),
            "options": { "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let totals = res.totals.unwrap();
        assert_eq!((totals.ok, totals.skipped, totals.failed), (1, 1, 0));
        assert_eq!(
            totals.total_input_bytes,
            std::fs::metadata(&converted_iso).unwrap().len()
        );
        let skipped_row = res
            .records
            .iter()
            .find(|record| record.status == FileStatus::Skipped)
            .unwrap();
        assert_eq!(
            skipped_row.input_bytes,
            std::fs::metadata(&skipped_iso).unwrap().len()
        );
        let ok_row = res
            .records
            .iter()
            .find(|record| record.status == FileStatus::Ok)
            .unwrap();
        assert_eq!(totals.total_output_bytes, ok_row.output_bytes);
    }

    #[test]
    fn totals_for_records_sums_bytes_of_ok_rows_only() {
        let row = |status, input_bytes, output_bytes| {
            ReportRecord::new(ReportRecordInput {
                input_path: "game.iso".to_string(),
                output_path: "game.cso".to_string(),
                operation: "cso.compress".to_string(),
                status,
                input_bytes,
                output_bytes,
                elapsed_ms: 0,
                error: None,
            })
        };
        let records = [
            row(FileStatus::Ok, 2048, 1024),
            row(FileStatus::Skipped, 4096, 0),
            row(FileStatus::Failed, 8192, 0),
        ];
        let totals = totals_for_records(&records, 0);
        assert_eq!(
            (totals.total_files, totals.ok, totals.skipped, totals.failed),
            (3, 1, 1, 1)
        );
        assert_eq!(totals.total_input_bytes, 2048);
        assert_eq!(totals.total_output_bytes, 1024);
    }

    #[tokio::test]
    async fn hash_recursive_on_a_file_hashes_that_file() {
        let dir = tempfile::tempdir().unwrap();
        let input = write_iso(dir.path(), "game.iso");
        let req = json!({
            "operation": "hash",
            "input": input,
            "options": { "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        assert!(data["crc32"].is_string(), "{data}");
    }

    #[tokio::test]
    async fn cdn_to_cia_existing_output_plans_and_skips() {
        let dir = tempfile::tempdir().unwrap();
        let title = dir.path().join("title_a");
        std::fs::create_dir(&title).unwrap();
        let cia = dir.path().join("title_a.cia");
        std::fs::write(&cia, b"existing").unwrap();
        let req = |dry_run: bool| {
            json!({
                "operation": "ctr.cdn_to_cia",
                "input": title,
                "dry_run": dry_run,
                "options": { "on_conflict": "skip" }
            })
        };

        let res = run_json(&req(true).to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        assert_eq!(data["decision"], "Skip");
        assert_eq!(data["output"].as_str(), cia.to_str());
        assert_eq!(res.records[0].status, FileStatus::Skipped);

        // The conversion is never entered, so an empty CDN directory is not
        // an error: the runner settles the conflict itself.
        let res = run_json(&req(false).to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert!(res.message.starts_with("Skipped existing"), "{res:?}");
        assert_eq!(res.records[0].status, FileStatus::Skipped);
    }

    #[tokio::test]
    async fn cdn_to_cia_recursive_plans_each_subdirectory() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["title_a", "title_b", ".Trashes"] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
        }
        let req = json!({
            "operation": "ctr.cdn_to_cia",
            "input": dir.path(),
            "dry_run": true,
            "options": { "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        let outputs: Vec<&str> = data["plans"]
            .as_array()
            .unwrap()
            .iter()
            .map(|plan| plan["output"].as_str().unwrap())
            .collect();
        assert_eq!(
            outputs,
            [
                dir.path().join("title_a.cia").to_str().unwrap(),
                dir.path().join("title_b.cia").to_str().unwrap(),
            ]
        );
        assert!(
            res.records
                .iter()
                .all(|record| record.operation == "cdn-to-cia (dry run)"),
            "{:?}",
            res.records
        );
    }

    #[tokio::test]
    async fn hash_recursive_returns_rows() {
        let dir = tempfile::tempdir().unwrap();
        write_iso(dir.path(), "a.iso");
        write_iso(dir.path(), "b.iso");
        let req = json!({
            "operation": "hash",
            "input": dir.path(),
            "options": { "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        let rows = data.as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r["digests"]["crc32"].is_string()));
    }

    #[tokio::test]
    async fn recursive_hash_covers_every_file_like_the_cli() {
        let dir = tempfile::tempdir().unwrap();
        let iso = write_iso(dir.path(), "game.iso");
        std::fs::write(dir.path().join("notes.bin"), b"sidecar").unwrap();
        std::fs::create_dir_all(dir.path().join("sub")).unwrap();
        let iso_bytes = std::fs::read(&iso).unwrap();
        write_zip(&dir.path().join("sub/x.zip"), &[("y.iso", &iso_bytes)]);
        let req = json!({
            "operation": "hash",
            "input": dir.path(),
            "options": { "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        let rows = data.as_array().unwrap();
        let mut paths: Vec<&str> = rows.iter().map(|r| r["path"].as_str().unwrap()).collect();
        paths.sort();
        assert_eq!(
            paths,
            [
                dir.path().join("game.iso").to_str().unwrap(),
                dir.path().join("notes.bin").to_str().unwrap(),
                dir.path().join("sub/x.zip").to_str().unwrap(),
            ]
        );
        let crc = |row: &serde_json::Value| row["digests"]["crc32"].clone();
        let zip_row = rows
            .iter()
            .find(|r| r["path"].as_str().unwrap().ends_with("x.zip"))
            .unwrap();
        let iso_row = rows
            .iter()
            .find(|r| r["path"].as_str().unwrap().ends_with("game.iso"))
            .unwrap();
        // The archive row reports the member's digests, not the zip's.
        assert_eq!(crc(zip_row), crc(iso_row));
    }

    #[test]
    fn console_of_maps_each_family_to_its_key_console() {
        use crate::keys::console::Console;
        for (op, console) in [
            ("ctr.decrypt", Some(Console::N3ds)),
            ("ntr.encrypt", Some(Console::Nds)),
            ("rvl.compress", Some(Console::Wii)),
            ("rvz.decompress", Some(Console::Wii)),
            ("wup.compress", Some(Console::WiiU)),
            ("ps4.to_zar", Some(Console::Ps4)),
            ("psp.to_iso", Some(Console::Psp)),
            ("psx.to_pbp", Some(Console::Psp)),
            ("xenon.convert", Some(Console::Xbox360)),
            ("nx.decrypt", None),
            ("vita.extract", None),
            ("dol.compress", None),
            ("chd.compress", None),
            ("dat.verify", None),
            ("info", None),
            ("organize", None),
            ("hash", None),
            ("trim", None),
            ("untrim", None),
        ] {
            assert_eq!(console_of(op), console, "{op}");
        }
    }

    #[tokio::test]
    async fn a_malformed_explicit_keys_file_fails_the_op_naming_it() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.nds");
        std::fs::write(&input, [0u8; 0x200]).unwrap();
        let keys = dir.path().join("notes.txt");
        std::fs::write(&keys, "colour\n").unwrap();

        let req = json!({
            "operation": "ntr.decrypt",
            "input": input,
            "options": { "keys": keys }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
        assert!(res.message.contains(&keys.display().to_string()), "{res:?}");
    }

    #[tokio::test]
    async fn a_switch_only_keys_file_is_ignored_with_a_warning_by_other_ops() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.pkg");
        std::fs::write(&input, [0u8; 0x200]).unwrap();
        let keys = dir.path().join("prod.keys");
        std::fs::write(&keys, format!("master_key_00 = {}\n", "00".repeat(16))).unwrap();

        for (operation, warned) in [("vita.extract", true), ("info", false)] {
            let req =
                json!({ "operation": operation, "input": input, "options": { "keys": keys } });
            let res = run_json(&req.to_string(), CancelToken::new()).await;
            assert!(!res.message.contains("holds only Switch keys"), "{res:?}");
            assert_eq!(
                warnings(&res).iter().any(|w| w.contains("prod.keys")),
                warned,
                "{operation}: {res:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_missing_keys_file_still_fails_the_op() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.pkg");
        std::fs::write(&input, [0u8; 0x200]).unwrap();
        let keys = dir.path().join("missing.keys");

        let req =
            json!({ "operation": "vita.extract", "input": input, "options": { "keys": keys } });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
        assert!(res.message.contains(&keys.display().to_string()), "{res:?}");
    }

    #[tokio::test]
    async fn the_info_op_takes_a_disc_key_given_as_keys_with_a_warning() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.pkg");
        std::fs::write(&input, [0u8; 0x200]).unwrap();
        let keys = dir.path().join("game.dkey");
        std::fs::write(&keys, "00".repeat(16)).unwrap();

        let req = json!({ "operation": "info", "input": input, "options": { "keys": keys } });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(!res.message.contains("pass a disc key"), "{res:?}");
        let warned = warnings(&res);
        assert!(warned.iter().any(|w| w.contains("use --key")), "{res:?}");
        // Moved to the key slot before key preparation, which then has no
        // keys file left to ignore.
        assert!(warned.iter().all(|w| !w.contains("ignoring")), "{res:?}");
    }

    #[tokio::test]
    async fn an_unknown_key_file_on_a_console_op_is_ignored_with_a_warning_naming_it() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.nds");
        std::fs::write(&input, [0u8; 0x200]).unwrap();
        let keys = dir.path().join("notes.txt");
        std::fs::write(&keys, "colour = 00\n").unwrap();

        let ignored = |res: &RunResponse| {
            warnings(res)
                .iter()
                .filter(|w| w.contains(&keys.display().to_string()) && w.contains("ignoring"))
                .count()
        };
        let req =
            json!({ "operation": "ntr.decrypt", "input": input, "options": { "keys": keys } });
        // Every run warns, and a recursive one once for all its files.
        for _ in 0..2 {
            let res = run_json(&req.to_string(), CancelToken::new()).await;
            assert_eq!(ignored(&res), 1, "{res:?}");
        }
        std::fs::write(dir.path().join("other.nds"), [0u8; 0x200]).unwrap();
        let req = json!({
            "operation": "ntr.decrypt",
            "input": dir.path(),
            "options": { "keys": keys, "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert_eq!(ignored(&res), 1, "{res:?}");
    }

    #[tokio::test]
    async fn hash_of_an_archive_member_bypasses_the_path_cache() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("game.zip");
        write_zip(&archive, &[("game.iso", b"x")]);
        let algos = vec![crate::util::HashAlgo::Crc32];
        let cache = std::sync::Arc::new(crate::util::HashCache::open_at(
            Some(dir.path().join("cache.sqlite")),
            false,
        ));
        // A poisoned entry under the archive's own path: the digests of the
        // zip bytes, which a path-keyed lookup would serve.
        let archive_digests = crate::util::hash_file(
            &archive,
            &algos,
            &crate::util::NoProgress,
            &CancelToken::new(),
        )
        .unwrap();
        cache.store_raw(&archive, &archive_digests);

        let mut req: crate::runner::models::RunRequest =
            serde_json::from_value(json!({ "operation": "hash", "input": archive })).unwrap();
        req.ctx.hash_cache = Some(cache);
        let res = crate::runner::run_request(req, &crate::util::NoProgress, CancelToken::new())
            .await
            .unwrap();
        let Some(RunData::Hash(digests)) = res.data else {
            panic!("expected hash data, got {:?}", res.data);
        };
        let member_file = dir.path().join("game.iso");
        std::fs::write(&member_file, b"x").unwrap();
        let member_digests = crate::util::hash_file(
            &member_file,
            &algos,
            &crate::util::NoProgress,
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(digests.crc32, member_digests.crc32);
        assert_ne!(digests.crc32, archive_digests.crc32);
    }

    #[tokio::test]
    async fn migrate_archive_member_is_gated_before_staging() {
        let dir = tempfile::tempdir().unwrap();
        // A member longer than the header probe whose last byte is corrupt:
        // reading the header succeeds, but extracting it would fail its CRC
        // check, so a "not a legacy image" answer proves nothing was staged.
        let payload = vec![0x41u8; 2048];
        write_zip(&dir.path().join("set.zip"), &[("game.iso", &payload)]);
        let input = dir.path().join("set.zip");
        let mut bytes = std::fs::read(&input).unwrap();
        let at = bytes
            .windows(payload.len())
            .position(|window| window == payload.as_slice())
            .unwrap();
        bytes[at + payload.len() - 1] = 0x42;
        std::fs::write(&input, bytes).unwrap();
        let req = |dry_run: bool| {
            json!({
                "operation": "dol.migrate",
                "input": input,
                "dry_run": dry_run
            })
        };

        // The dry run reports the non-legacy member as a failure instead of
        // planning a write, and nothing is extracted to temp.
        let res = run_json(&req(true).to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
        assert!(
            res.message.contains("not a GCZ, WIA, or NKit image"),
            "{res:?}"
        );

        let res = run_json(&req(false).to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
        assert!(
            res.message.contains("not a GCZ, WIA, or NKit image"),
            "{res:?}"
        );

        // A member with a legacy container signature is planned as usual.
        let mut gcz = 0xB10B_C001u32.to_le_bytes().to_vec();
        gcz.extend(std::iter::repeat_n(0u8, 64));
        write_zip(&dir.path().join("legacy.zip"), &[("game.gcz", &gcz)]);
        let req = json!({
            "operation": "dol.migrate",
            "input": dir.path().join("legacy.zip"),
            "dry_run": true
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert!(res.data.is_some(), "{res:?}");
    }

    #[tokio::test]
    async fn chd_migrate_archive_member_gates_non_chd_and_newer_versions() {
        let dir = tempfile::tempdir().unwrap();
        let mut chd_head = b"MComprHD".to_vec();
        chd_head.extend_from_slice(&124u32.to_be_bytes());
        chd_head.extend_from_slice(&6u32.to_be_bytes());
        write_zip(&dir.path().join("v6.zip"), &[("game.chd", &chd_head)]);
        write_zip(&dir.path().join("junk.zip"), &[("game.chd", &[0x41u8; 64])]);
        let mut v0 = b"MComprHD".to_vec();
        v0.extend_from_slice(&124u32.to_be_bytes());
        v0.extend_from_slice(&0u32.to_be_bytes());
        write_zip(&dir.path().join("v0.zip"), &[("game.chd", &v0)]);
        // A plain v5 CHD is refused in a dry run like an archived one.
        let mut v5 = b"MComprHD".to_vec();
        v5.extend_from_slice(&124u32.to_be_bytes());
        v5.extend_from_slice(&5u32.to_be_bytes());
        std::fs::write(dir.path().join("plain.chd"), &v5).unwrap();
        let run = |name: &str| {
            let req = json!({
                "operation": "chd.migrate",
                "input": dir.path().join(name),
                "dry_run": true
            });
            async move { run_json(&req.to_string(), CancelToken::new()).await }
        };
        let res = run("v6.zip").await;
        assert!(
            !res.ok && res.message.contains("unsupported CHD version"),
            "{res:?}"
        );
        let res = run("junk.zip").await;
        assert!(!res.ok && res.message.contains("not a CHD"), "{res:?}");
        let res = run("v0.zip").await;
        assert!(
            !res.ok && res.message.contains("unsupported CHD version"),
            "{res:?}"
        );
        let res = run("plain.chd").await;
        assert!(
            !res.ok && res.message.contains("already version 5"),
            "{res:?}"
        );
    }

    #[tokio::test]
    async fn chd_migrate_archive_member_is_version_gated_before_staging() {
        let dir = tempfile::tempdir().unwrap();
        let mut chd_head = b"MComprHD".to_vec();
        chd_head.extend_from_slice(&4u32.to_be_bytes());
        chd_head.extend_from_slice(&5u32.to_be_bytes());
        write_zip(&dir.path().join("v5.zip"), &[("game.chd", &chd_head)]);
        let req = json!({
            "operation": "chd.migrate",
            "input": dir.path().join("v5.zip"),
            "dry_run": true
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
        assert!(res.message.contains("already"), "{res:?}");
    }

    #[tokio::test]
    async fn verify_handlers_stage_an_archive_member() {
        let dir = tempfile::tempdir().unwrap();
        let (chd, _) = write_cd_chd(dir.path()).await;
        let archive = dir.path().join("disc.zip");
        write_zip(&archive, &[("disc.chd", &std::fs::read(&chd).unwrap())]);
        let req = json!({ "operation": "chd.verify", "input": archive });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");

        // The staged member is what verification reads: a corrupt member
        // inside an archive fails the verify instead of the archive passing.
        let mut bytes = std::fs::read(&chd).unwrap();
        let offset = crate::disc::chd::models::CHD_HEADER_SHA1_OFFSET as usize;
        bytes[offset] ^= 0xFF;
        let bad = dir.path().join("bad.zip");
        write_zip(&bad, &[("bad.chd", &bytes)]);
        let req = json!({ "operation": "chd.verify", "input": bad });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
    }

    #[tokio::test]
    async fn chd_verify_dry_run_never_rewrites_the_header() {
        let dir = tempfile::tempdir().unwrap();
        let (chd, _) = write_cd_chd(dir.path()).await;
        // Corrupt the stored overall SHA-1 so a fix run rewrites the header.
        let mut bytes = std::fs::read(&chd).unwrap();
        let offset = crate::disc::chd::models::CHD_HEADER_SHA1_OFFSET as usize;
        bytes[offset] ^= 0xFF;
        std::fs::write(&chd, &bytes).unwrap();
        let original = std::fs::read(&chd).unwrap();

        let req = json!({
            "operation": "chd.verify",
            "input": chd,
            "dry_run": true,
            "options": { "fix": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        // The read-only verify still runs, reports the mismatch, and the
        // header stays untouched.
        assert!(!res.ok, "{res:?}");
        assert_eq!(std::fs::read(&chd).unwrap(), original);

        let req = json!({
            "operation": "chd.verify",
            "input": chd,
            "options": { "fix": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert_ne!(std::fs::read(&chd).unwrap(), original);
    }

    /// A recursive `chd.verify --fix` rewrites files in place, so only plain
    /// `.chd` files are collected; an archive holding a `.chd` member is not
    /// an input of its own.
    #[tokio::test]
    async fn chd_verify_fix_recursive_walks_plain_files_only() {
        let dir = tempfile::tempdir().unwrap();
        let (chd, _) = write_cd_chd(dir.path()).await;
        write_zip(&dir.path().join("b.zip"), &[("b.chd", b"chd")]);

        let req = json!({
            "operation": "chd.verify",
            "input": dir.path(),
            "dry_run": true,
            "options": { "recursive": true, "fix": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        // chd.verify has no plan line, so the batch synthesizes one record
        // per processed input.
        assert_eq!(res.records.len(), 1, "{res:?}");
        assert_eq!(res.records[0].input_path, chd.display().to_string());
        assert_eq!(res.records[0].status, FileStatus::Ok);
        assert_eq!(res.totals.as_ref().map(|t| t.ok), Some(1));
    }

    #[tokio::test]
    async fn batch_dry_run_opens_archives() {
        let dir = tempfile::tempdir().unwrap();
        write_iso(dir.path(), "a.iso");
        std::fs::create_dir_all(dir.path().join("sub")).unwrap();
        write_zip(
            &dir.path().join("sub/b.zip"),
            &[("readme.txt", b"notes"), ("b.iso", b"disc")],
        );
        write_zip(&dir.path().join("docs.zip"), &[("readme.txt", b"notes")]);
        let req = json!({
            "operation": "cso.compress",
            "input": dir.path(),
            "dry_run": true,
            "options": { "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        let plans = data["plans"].as_array().unwrap();
        assert_eq!(plans.len(), 2, "{plans:?}");
        assert_eq!(
            plans[0]["input"].as_str(),
            dir.path().join("a.iso").to_str()
        );
        assert_eq!(
            plans[1]["input"].as_str(),
            dir.path().join("sub/b.zip").to_str()
        );
        assert_eq!(
            plans[1]["output"].as_str(),
            dir.path().join("sub/b.cso").to_str()
        );
    }

    /// An archive the walk could not list, and whose name claims no
    /// scanned extension, comes back as a skipped row so it stays in the
    /// tally instead of failing the run.
    #[tokio::test]
    async fn batch_reports_an_unreadable_archive_as_skipped() {
        let dir = tempfile::tempdir().unwrap();
        write_iso(dir.path(), "a.iso");
        std::fs::write(dir.path().join("docs.zip"), b"not an archive").unwrap();
        let req = json!({
            "operation": "cso.compress",
            "input": dir.path(),
            "dry_run": true,
            "options": { "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert_eq!(res.records.len(), 2, "{:?}", res.records);
        let skipped = res
            .records
            .iter()
            .find(|record| record.status == FileStatus::Skipped)
            .expect("the unreadable archive gets a skipped row");
        assert_eq!(
            skipped.input_path,
            dir.path().join("docs.zip").to_str().unwrap()
        );
        assert!(skipped.error.is_some());
        let planned = res
            .records
            .iter()
            .find(|record| record.status != FileStatus::Skipped)
            .expect("the plain image plans");
        assert_eq!(
            planned.input_path,
            dir.path().join("a.iso").to_str().unwrap()
        );
    }

    #[tokio::test]
    async fn batch_reports_an_unreadable_archive_as_failed_for_verify() {
        let dir = tempfile::tempdir().unwrap();
        let (chd, _) = write_cd_chd(dir.path()).await;
        std::fs::write(dir.path().join("docs.zip"), b"not an archive").unwrap();
        let req = json!({
            "operation": "chd.verify",
            "input": dir.path(),
            "options": { "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
        assert_eq!(res.records.len(), 2, "{res:?}");
        let failed = res
            .records
            .iter()
            .find(|record| record.input_path == dir.path().join("docs.zip").display().to_string())
            .unwrap();
        assert_eq!(failed.status, FileStatus::Failed, "{res:?}");
        assert!(
            failed
                .error
                .as_deref()
                .is_some_and(|error| !error.is_empty())
        );
        assert!(
            res.records.iter().any(|record| {
                record.input_path == chd.display().to_string() && record.status == FileStatus::Ok
            }),
            "{res:?}"
        );
    }

    #[tokio::test]
    async fn unreadable_skip_does_not_make_failed_conversions_partial() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("bad.cso"), b"not a container").unwrap();
        std::fs::write(dir.path().join("docs.zip"), b"not an archive").unwrap();
        let req = json!({
            "operation": "cso.decompress",
            "input": dir.path(),
            "options": { "recursive": true, "skip_space_check": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert_eq!(res.status, RunStatus::Failed.as_i32(), "{res:?}");
        assert_eq!(
            res.totals
                .as_ref()
                .map(|totals| (totals.failed, totals.skipped)),
            Some((1, 1))
        );
    }

    #[tokio::test]
    async fn nx_split_recursive_derives_split_dirs() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/game.nsp"), b"nsp").unwrap();
        let req = |output_dir: Option<&str>| {
            json!({
                "operation": "nx.split",
                "input": dir.path(),
                "dry_run": true,
                "options": { "recursive": true, "output_dir": output_dir }
            })
        };

        let res = run_json(&req(Some("out")).to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        let plans = data["plans"].as_array().unwrap();
        assert_eq!(plans.len(), 1, "{plans:?}");
        assert_eq!(plans[0]["output"].as_str(), Some("out/sub/game_split"));

        let res = run_json(&req(None).to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        let plans = data["plans"].as_array().unwrap();
        assert_eq!(plans.len(), 1, "{plans:?}");
        assert_eq!(
            plans[0]["output"].as_str(),
            dir.path().join("sub/game_split").to_str()
        );
    }

    #[tokio::test]
    async fn xenon_convert_recursive_derives_god_dirs() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/game.iso"), b"iso").unwrap();
        let req = |output_dir: Option<&str>| {
            json!({
                "operation": "xenon.convert",
                "input": dir.path(),
                "dry_run": true,
                "options": { "recursive": true, "output_dir": output_dir }
            })
        };

        let res = run_json(&req(None).to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        let plans = data["plans"].as_array().unwrap();
        assert_eq!(plans.len(), 1, "{plans:?}");
        assert_eq!(
            plans[0]["output"].as_str(),
            dir.path().join("sub/game_god").to_str()
        );

        let res = run_json(&req(Some("out")).to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        let plans = data["plans"].as_array().unwrap();
        assert_eq!(plans[0]["output"].as_str(), Some("out/sub/game_god"));
    }

    #[tokio::test]
    async fn xenon_convert_recursive_rejects_title() {
        let dir = tempfile::tempdir().unwrap();
        write_iso(dir.path(), "game.iso");
        let req = json!({
            "operation": "xenon.convert",
            "input": dir.path(),
            "options": { "recursive": true, "title": "Title" }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
        assert_eq!(res.status, RunStatus::InvalidArgument.as_i32(), "{res:?}");
    }

    /// Every file of a batch would get the same name or title ID, so neither
    /// goes with `recursive`.
    #[tokio::test]
    async fn gba_to_cia_recursive_rejects_title_and_title_id() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.gba"), b"gba").unwrap();
        for (option, value) in [("title", "Title"), ("title_id", "0004000000123400")] {
            let req = json!({
                "operation": "ctr.gba_to_cia",
                "input": dir.path(),
                "dry_run": true,
                "options": { "recursive": true, option: value }
            });
            let res = run_json(&req.to_string(), CancelToken::new()).await;
            assert_eq!(res.status, RunStatus::InvalidArgument.as_i32(), "{res:?}");
        }
    }

    #[tokio::test]
    async fn gba_to_cia_dry_run_rejects_bad_options() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.gba");
        std::fs::write(&input, b"gba").unwrap();
        for options in [
            json!({ "save_type": "flash" }),
            json!({ "title": " " }),
            json!({ "title_id": "0004000000123401" }),
            json!({ "rtc": true, "save_type": "sram" }),
        ] {
            let req = json!({
                "operation": "ctr.gba_to_cia",
                "input": input,
                "dry_run": true,
                "options": options
            });
            let res = run_json(&req.to_string(), CancelToken::new()).await;
            assert_eq!(res.status, RunStatus::InvalidArgument.as_i32(), "{res:?}");
        }
    }

    /// A skipped duplicate names the input that claimed the output first.
    fn assert_duplicate_skip(res: &RunResponse, loser: &std::path::Path, winner: &str) {
        assert!(res.ok, "{res:?}");
        let record = res
            .records
            .iter()
            .find(|record| record.input_path == loser.display().to_string())
            .unwrap_or_else(|| panic!("no record for {loser:?}: {res:?}"));
        assert_eq!(record.status, FileStatus::Skipped, "{res:?}");
        let error = record.error.as_deref().unwrap_or_default();
        assert!(error.contains(winner), "{error}");
        assert!(error.contains("same output"), "{error}");
    }

    #[tokio::test]
    async fn batch_dedupes_two_archives_holding_the_same_member() {
        let dir = tempfile::tempdir().unwrap();
        write_zip(&dir.path().join("a.zip"), &[("game.iso", b"x")]);
        write_tar(&dir.path().join("b.tar.gz"), true, &[("game.iso", b"x")]);
        let req = json!({
            "operation": "cso.compress",
            "input": dir.path(),
            "dry_run": true,
            "options": { "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert_duplicate_skip(&res, &dir.path().join("b.tar.gz"), "a.zip");
        assert_eq!(res.records.len(), 2, "{res:?}");
        assert_eq!(res.totals.as_ref().map(|t| t.skipped), Some(1));
    }

    #[tokio::test]
    async fn batch_dedupes_plain_file_and_archive_member_on_one_output() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.cue"), b"cue").unwrap();
        write_zip(&dir.path().join("a.zip"), &[("game.iso", b"iso")]);
        let req = json!({
            "operation": "chd.compress",
            "input": dir.path(),
            "dry_run": true,
            "options": { "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert_eq!(res.records.len(), 2, "{res:?}");
        // game.cue and the zip's game.iso member both derive game.chd; the
        // plain file wins although the archive is walked first.
        let zip_record = res
            .records
            .iter()
            .find(|record| record.input_path == dir.path().join("a.zip").display().to_string())
            .unwrap();
        assert_eq!(zip_record.status, FileStatus::Skipped);
        assert!(
            zip_record
                .error
                .as_deref()
                .is_some_and(|e| e.contains("game.cue") && e.contains("same output")),
            "{res:?}"
        );
    }

    #[tokio::test]
    async fn batch_dedupes_directory_outputs_of_folder_ops() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.nsp"), b"nsp").unwrap();
        write_zip(&dir.path().join("game.zip"), &[("other.nsp", b"nsp")]);
        let req = json!({
            "operation": "nx.split",
            "input": dir.path(),
            "dry_run": true,
            "options": { "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert_eq!(res.records.len(), 2, "{res:?}");
        assert_duplicate_skip(&res, &dir.path().join("game.zip"), "game.nsp");
        // The plan exists only for the winner.
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        assert_eq!(data["plans"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn batch_dedupes_outputs_that_differ_only_in_case() {
        let dir = tempfile::tempdir().unwrap();
        write_zip(&dir.path().join("a.zip"), &[("Game.ISO", b"x")]);
        write_zip(&dir.path().join("b.zip"), &[("game.iso", b"x")]);
        let req = json!({
            "operation": "cso.compress",
            "input": dir.path(),
            "dry_run": true,
            "options": { "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert_eq!(res.records.len(), 2, "{res:?}");
        assert_duplicate_skip(&res, &dir.path().join("b.zip"), "a.zip");
    }

    /// A writing operation that recurses must say which output a child
    /// claims, or duplicate detection silently skips it. `cue.merge` writes
    /// to an explicit output only; `ctr.cdn_to_cia`, `wup.cdn_to_wua`,
    /// `rvl.cdn_to_wad`, and `nx.merge` recurse through their own directory
    /// walks.
    #[test]
    fn recursive_writing_rows_declare_their_output() {
        for op in OPS {
            let recurses = op.batch_exts.is_some()
                || matches!(
                    op.name,
                    "ctr.cdn_to_cia" | "wup.cdn_to_wua" | "rvl.cdn_to_wad" | "nx.merge"
                );
            if op.writes_output && recurses && op.name != "cue.merge" {
                assert!(
                    op.derive_output.is_some() || op.batch_output_dir.is_some(),
                    "{} declares neither derive_output nor batch_output_dir",
                    op.name
                );
            }
        }
    }

    /// A row's `derive_output` must name what its handler writes, or the
    /// duplicate check compares the wrong paths. Ops whose dry run needs real
    /// image content (keys, headers) cannot plan a sample file and are not
    /// compared; enough rows are for the guard to mean something.
    #[tokio::test]
    async fn derive_output_matches_what_the_handler_plans() {
        let dir = tempfile::tempdir().unwrap();
        let mut compared = 0;
        for op in OPS {
            let (Some(derive), Some(ext)) = (
                op.derive_output,
                op.batch_exts.and_then(|exts| exts.first()).copied(),
            ) else {
                continue;
            };
            let sample = dir
                .path()
                .join(format!("sample_{}.{ext}", op.name.replace('.', "_")));
            std::fs::write(&sample, vec![0u8; 4096]).unwrap();
            let req = json!({
                "operation": op.name,
                "input": sample,
                "dry_run": true,
                "options": { "on_conflict": "overwrite" }
            });
            let res = run_json(&req.to_string(), CancelToken::new()).await;
            let Some(RunData::Plan(line)) = res.data else {
                continue;
            };
            assert_eq!(
                line.output,
                derive(&RunOptions::default(), &sample),
                "{}",
                op.name
            );
            compared += 1;
        }
        assert!(compared >= 10, "only {compared} rows were comparable");
    }

    /// A child that fails holds nothing: the later valid input is not
    /// skipped as a duplicate of it.
    #[tokio::test]
    async fn batch_failed_child_releases_its_output_claim() {
        let dir = tempfile::tempdir().unwrap();
        // Game.gcz is not a legacy container and fails; Game.iso carries a
        // GCZ signature (extensions are never trusted) and plans fine. Both
        // derive Game.rvz and Game.gcz is walked first.
        std::fs::write(dir.path().join("Game.gcz"), b"plain bytes, no signature").unwrap();
        let mut legacy = 0xB10B_C001u32.to_le_bytes().to_vec();
        legacy.extend(std::iter::repeat_n(0u8, 64));
        std::fs::write(dir.path().join("Game.iso"), &legacy).unwrap();
        let req = json!({
            "operation": "dol.migrate",
            "input": dir.path(),
            "dry_run": true,
            "options": { "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        let status = |name: &str| {
            res.records
                .iter()
                .find(|record| record.input_path.ends_with(name))
                .map(|record| record.status)
        };
        assert_eq!(status("Game.gcz"), Some(FileStatus::Failed), "{res:?}");
        assert_eq!(status("Game.iso"), Some(FileStatus::Ok), "{res:?}");
    }

    /// A plain file that fails does not own the output an archive derives,
    /// even when the archive is walked first.
    #[tokio::test]
    async fn batch_failed_plain_file_leaves_its_output_to_an_archive() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.gcz"), b"plain bytes, no signature").unwrap();
        let mut legacy = 0xB10B_C001u32.to_le_bytes().to_vec();
        legacy.extend(std::iter::repeat_n(0u8, 64));
        write_zip(&dir.path().join("aaa.zip"), &[("game.iso", &legacy)]);
        let req = json!({
            "operation": "dol.migrate",
            "input": dir.path(),
            "dry_run": true,
            "options": { "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        let status = |name: &str| {
            res.records
                .iter()
                .find(|record| record.input_path.ends_with(name))
                .map(|record| record.status)
        };
        assert_eq!(status("game.gcz"), Some(FileStatus::Failed), "{res:?}");
        assert_eq!(status("aaa.zip"), Some(FileStatus::Ok), "{res:?}");
    }

    /// The space check counts the restored size, nothing for a ROM the run
    /// skips or refuses, and the file itself for an archive.
    #[tokio::test]
    async fn untrim_requires_the_restored_size() {
        let dir = tempfile::tempdir().unwrap();
        let trimmed = crate::trim::test_fixtures::gba_rom(5000, 5000, 0xFF);
        let full = crate::trim::test_fixtures::gba_rom(8192, 5000, 0xFF);
        let incomplete = crate::trim::test_fixtures::ds_rom(5000, 5000, 0xFF, 6000, 12);
        let archive = dir.path().join("game.zip");
        write_zip(&archive, &[("game.gba", &trimmed)]);
        let input = dir.path().join("game.gba");
        let op = find_op("untrim").unwrap();
        let req: RunRequest =
            serde_json::from_value(json!({ "operation": "untrim", "input": input })).unwrap();

        for (rom, required) in [(&trimmed, 8192), (&full, 0), (&incomplete, 0)] {
            std::fs::write(&input, rom).unwrap();
            assert_eq!(
                required_bytes(op, &req, &input, &CancelToken::new()).await,
                required
            );
        }
        assert_eq!(
            required_bytes(op, &req, &archive, &CancelToken::new()).await,
            file_len(&archive)
        );
    }

    /// The space check counts what the title holds: the cartridge a trimmed ROM
    /// came from, and the repeated copies of a small one.
    #[tokio::test]
    async fn gba_to_cia_requires_the_size_in_the_title() {
        const MIB: u64 = 1024 * 1024;
        let dir = tempfile::tempdir().unwrap();
        let small = crate::trim::test_fixtures::gba_rom(5000, 5000, 0xFF);
        let trimmed = crate::trim::test_fixtures::footered(&small, 0xFF, 8 * MIB - 5000);
        let archive = dir.path().join("game.zip");
        write_zip(&archive, &[("game.gba", &small)]);
        let input = dir.path().join("game.gba");
        let op = find_op("ctr.gba_to_cia").unwrap();
        let req: RunRequest =
            serde_json::from_value(json!({ "operation": "ctr.gba_to_cia", "input": input }))
                .unwrap();

        for (rom, in_title) in [(&small, 4 * MIB), (&trimmed, 8 * MIB)] {
            std::fs::write(&input, rom).unwrap();
            let required = required_bytes(op, &req, &input, &CancelToken::new()).await;
            assert!((in_title..in_title + MIB).contains(&required), "{required}");
        }
        let required = required_bytes(op, &req, &archive, &CancelToken::new()).await;
        assert!(required >= 4 * MIB, "{required}");
    }

    #[tokio::test]
    async fn disc_convert_already_target_requires_no_output_space() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.iso");
        std::fs::write(
            &input,
            crate::nintendo::dol::test_fixtures::make_fake_gamecube_iso(0x20000),
        )
        .unwrap();
        let mut req: RunRequest = serde_json::from_value(json!({
            "operation": "dol.convert", "input": input, "options": { "format": "iso" }
        }))
        .unwrap();
        let op = find_op("dol.convert").unwrap();
        assert_eq!(
            required_bytes(op, &req, &input, &CancelToken::new()).await,
            0
        );
        req.options.block_size = Some(crate::nintendo::disc::gcz::DEFAULT_BLOCK_SIZE);
        assert_eq!(
            required_bytes(op, &req, &input, &CancelToken::new()).await,
            file_len(&input)
        );
        req.options.block_size = None;
        req.output = Some(dir.path().join("copy.iso"));
        assert_eq!(
            required_bytes(op, &req, &input, &CancelToken::new()).await,
            file_len(&input)
        );
        // A member of a real archive is never skipped, so it needs space.
        req.output = None;
        let archive = dir.path().join("archive.zip");
        write_zip(&archive, &[("game.iso", &std::fs::read(&input).unwrap())]);
        req.input = Some(archive);
        assert_eq!(
            required_bytes(op, &req, &input, &CancelToken::new()).await,
            file_len(&input)
        );
    }

    #[tokio::test]
    async fn disc_convert_archive_in_target_format_is_extracted() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("archive.zip");
        let bytes = crate::nintendo::dol::test_fixtures::make_fake_gamecube_iso(0x20000);
        write_zip(&input, &[("game.iso", &bytes)]);
        let req = json!({
            "operation": "dol.convert", "input": input,
            "options": { "format": "iso", "skip_space_check": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert_eq!(res.records[0].status, FileStatus::Ok);
        assert_eq!(std::fs::read(dir.path().join("game.iso")).unwrap(), bytes);
        assert!(input.is_file());
    }

    #[tokio::test]
    async fn disc_convert_batch_never_overwrites_another_walked_input() {
        let dir = tempfile::tempdir().unwrap();
        let iso = dir.path().join("game.iso");
        let rvz = dir.path().join("game.rvz");
        let bytes = crate::nintendo::dol::test_fixtures::make_fake_gamecube_iso(0x20000);
        std::fs::write(&iso, &bytes).unwrap();
        crate::nintendo::disc::rvz::compress_disc(
            &iso,
            &rvz,
            RvzCompressOptions::default(),
            &crate::util::NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();
        let compressed = std::fs::read(&rvz).unwrap();
        let req = json!({
            "operation": "dol.convert", "input": dir.path(),
            "options": { "recursive": true, "format": "rvz", "on_conflict": "overwrite" }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert_eq!(res.records.len(), 2, "{res:?}");
        let source = res
            .records
            .iter()
            .find(|r| r.input_path.ends_with("game.iso"))
            .unwrap();
        assert_eq!(source.status, FileStatus::Skipped);
        let target = res
            .records
            .iter()
            .find(|r| r.input_path.ends_with("game.rvz"))
            .unwrap();
        assert_eq!(target.status, FileStatus::Skipped);
        assert_eq!(std::fs::read(&rvz).unwrap(), compressed);
        assert_eq!(std::fs::read(&iso).unwrap(), bytes);
    }

    /// `ctr.convert` maps .3ds to .cia and .cia to .3ds: converting the
    /// first would overwrite the second, which is still to be read.
    #[tokio::test]
    async fn batch_never_overwrites_another_walked_input() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.3ds"), b"3ds").unwrap();
        std::fs::write(dir.path().join("game.cia"), b"cia").unwrap();
        let req = json!({
            "operation": "ctr.convert",
            "input": dir.path(),
            "dry_run": true,
            "options": { "recursive": true, "on_conflict": "overwrite" }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert_eq!(res.records.len(), 2, "{res:?}");
        assert!(
            res.records
                .iter()
                .all(|record| record.status == FileStatus::Skipped
                    && record
                        .error
                        .as_deref()
                        .is_some_and(|error| error.contains("another input"))),
            "{res:?}"
        );
        for record in &res.records {
            let blocking = if record.input_path.ends_with("game.3ds") {
                "game.cia"
            } else {
                "game.3ds"
            };
            assert!(
                record
                    .error
                    .as_deref()
                    .unwrap()
                    .contains(dir.path().join(blocking).to_str().unwrap()),
                "{record:?}"
            );
        }

        // With an output directory the outputs land elsewhere, so both convert.
        let out = tempfile::tempdir().unwrap();
        let req = json!({
            "operation": "ctr.convert",
            "input": dir.path(),
            "dry_run": true,
            "options": {
                "recursive": true,
                "on_conflict": "overwrite",
                "output_dir": out.path()
            }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert_eq!(res.records.len(), 2, "{res:?}");
        assert!(
            res.records
                .iter()
                .all(|record| record.status != FileStatus::Skipped),
            "{res:?}"
        );

        // Only `overwrite` is guarded: other policies keep or verify the
        // existing output themselves.
        let req = json!({
            "operation": "ctr.convert",
            "input": dir.path(),
            "dry_run": true,
            "options": { "recursive": true, "on_conflict": "overwrite-invalid" }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(
            res.records.iter().all(|record| !record
                .error
                .as_deref()
                .is_some_and(|error| error.contains("another input"))),
            "{res:?}"
        );
    }

    #[tokio::test]
    async fn batch_guards_an_output_dir_spelled_differently_from_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("x")).unwrap();
        std::fs::write(root.join("game.3ds"), b"3ds").unwrap();
        std::fs::write(root.join("game.cia"), b"cia").unwrap();
        for output_dir in [root.join("./"), dir.path().join("x/..")] {
            let req = json!({
                "operation": "ctr.convert",
                "input": root,
                "dry_run": true,
                "options": {
                    "recursive": true, "on_conflict": "overwrite", "output_dir": output_dir
                }
            });
            let res = run_json(&req.to_string(), CancelToken::new()).await;
            assert!(res.ok, "{res:?}");
            assert_eq!(res.records.len(), 2, "{res:?}");
            assert!(
                res.records
                    .iter()
                    .all(|record| record.status == FileStatus::Skipped),
                "{res:?}"
            );
        }
    }

    #[tokio::test]
    async fn batch_guards_a_differently_spelled_output_dir_inside_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("x")).unwrap();
        std::fs::create_dir(root.join("out")).unwrap();
        std::fs::write(root.join("game.3ds"), b"3ds").unwrap();
        std::fs::write(root.join("out/game.cia"), b"cia").unwrap();
        let req = json!({
            "operation": "ctr.convert",
            "input": root,
            "dry_run": true,
            "options": {
                "recursive": true, "on_conflict": "overwrite", "output_dir": dir.path().join("x/../out")
            }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert_eq!(res.records.len(), 2, "{res:?}");
        let writer = res
            .records
            .iter()
            .find(|record| record.input_path.ends_with("game.3ds"))
            .unwrap();
        assert_eq!(writer.status, FileStatus::Skipped, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        let plans = data["plans"].as_array().unwrap();
        assert_eq!(plans.len(), 1, "{data:?}");
        assert_eq!(
            plans[0]["output"].as_str(),
            dir.path().join("x/../out/out/game.3ds").to_str()
        );
    }

    #[tokio::test]
    async fn batch_guards_an_output_dir_that_is_an_ancestor_of_the_root() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("x")).unwrap();
        let root = dir.path().join("x/../a");
        std::fs::create_dir_all(root.join("a")).unwrap();
        let writer = root.join("a/game.cia");
        let blocking = root.join("game.3ds");
        std::fs::write(&writer, b"cia").unwrap();
        std::fs::write(&blocking, b"3ds").unwrap();
        let req = json!({
            "operation": "ctr.convert",
            "input": root,
            "dry_run": true,
            "options": {
                "recursive": true, "on_conflict": "overwrite", "output_dir": dir.path()
            }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert_eq!(res.records.len(), 2, "{res:?}");
        let record = res
            .records
            .iter()
            .find(|record| record.input_path == writer.to_str().unwrap())
            .unwrap();
        assert_eq!(record.status, FileStatus::Skipped, "{res:?}");
        assert!(
            record
                .error
                .as_deref()
                .unwrap()
                .contains(blocking.to_str().unwrap()),
            "{record:?}"
        );
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        let plans = data["plans"].as_array().unwrap();
        assert_eq!(plans.len(), 1, "{data:?}");
        assert_eq!(plans[0]["input"].as_str(), blocking.to_str());
        assert_eq!(
            plans[0]["output"].as_str(),
            dir.path().join("game.cia").to_str()
        );
        assert_eq!(std::fs::read(&blocking).unwrap(), b"3ds");
    }

    /// A rerun under `overwrite` regenerates a walked output: the child that
    /// reads game.decrypted.cia plans first, so game.cia may then write over
    /// it.
    #[tokio::test]
    async fn batch_orders_a_writer_after_the_child_reading_its_destination() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.cia"), b"cia").unwrap();
        std::fs::write(dir.path().join("game.decrypted.cia"), b"cia").unwrap();
        let req = json!({
            "operation": "ctr.decrypt",
            "input": dir.path(),
            "dry_run": true,
            "options": { "recursive": true, "on_conflict": "overwrite" }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert_eq!(res.records.len(), 2, "{res:?}");
        assert!(
            res.records
                .iter()
                .all(|record| record.status == FileStatus::Ok),
            "{res:?}"
        );
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        let plans = data["plans"].as_array().unwrap();
        assert_eq!(plans.len(), 2, "{data:?}");
        assert!(
            plans[0]["input"]
                .as_str()
                .is_some_and(|input| input.ends_with("game.decrypted.cia")),
            "{data:?}"
        );
        assert_eq!(
            plans[1]["input"].as_str(),
            Some(dir.path().join("game.cia").to_str().unwrap()),
            "{data:?}"
        );
        assert_eq!(plans[1]["decision"], "Overwrite", "{data:?}");
    }

    /// `ctr.convert` on game.cci, game.cia and game.3ds: the cia/3ds pair is
    /// a cycle, so game.cia is never read and game.cci, which would write
    /// over it, is skipped too.
    #[tokio::test]
    async fn batch_skips_a_writer_whose_destination_child_was_skipped() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.cci"), b"cci").unwrap();
        std::fs::write(dir.path().join("game.cia"), b"cia").unwrap();
        std::fs::write(dir.path().join("game.3ds"), b"3ds").unwrap();
        let req = json!({
            "operation": "ctr.convert",
            "input": dir.path(),
            "dry_run": true,
            "options": { "recursive": true, "on_conflict": "overwrite" }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert_eq!(res.records.len(), 3, "{res:?}");
        assert_eq!(res.totals.as_ref().map(|t| t.skipped), Some(3));
        assert_eq!(
            res.records
                .iter()
                .map(|record| {
                    Path::new(&record.input_path)
                        .file_name()
                        .unwrap()
                        .to_str()
                        .unwrap()
                })
                .collect::<Vec<_>>(),
            ["game.3ds", "game.cci", "game.cia"],
            "{res:?}"
        );
        assert!(
            res.records
                .iter()
                .all(|record| record.status == FileStatus::Skipped
                    && record.output_path.is_empty()
                    && record
                        .error
                        .as_deref()
                        .is_some_and(|error| !error.is_empty())),
            "{res:?}"
        );
    }

    /// A cross-format writer must not replace an original even when the
    /// destination's own child already tried to read it and failed.
    #[tokio::test]
    async fn batch_skips_a_cross_format_writer_whose_destination_child_failed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.cia"), b"garbage").unwrap();
        std::fs::write(dir.path().join("game.cci"), b"garbage").unwrap();
        let req = json!({
            "operation": "ctr.convert",
            "input": dir.path(),
            "options": { "recursive": true, "on_conflict": "overwrite" }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert_eq!(res.records.len(), 2, "{res:?}");
        let cia = res
            .records
            .iter()
            .find(|record| record.input_path.ends_with("game.cia"));
        let cci = res
            .records
            .iter()
            .find(|record| record.input_path.ends_with("game.cci"));
        let (Some(cia), Some(cci)) = (cia, cci) else {
            panic!("expected one record per input: {res:?}");
        };
        assert_eq!(cia.status, FileStatus::Failed, "{res:?}");
        assert_eq!(cci.status, FileStatus::Skipped, "{res:?}");
        assert_eq!(
            std::fs::read(dir.path().join("game.cia")).unwrap(),
            b"garbage",
            "the original input must stay intact"
        );
    }

    /// An archive member's conversion must not overwrite a plain input
    /// of another format, even after that plain input was read.
    #[tokio::test]
    async fn batch_skips_an_archive_child_that_would_overwrite_a_plain_input() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.3ds"), b"3ds").unwrap();
        write_zip(&dir.path().join("a.zip"), &[("game.cia", b"cia")]);
        let req = json!({
            "operation": "ctr.convert",
            "input": dir.path(),
            "dry_run": true,
            "options": { "recursive": true, "on_conflict": "overwrite" }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert_eq!(res.records.len(), 2, "{res:?}");
        let archive = res
            .records
            .iter()
            .find(|record| record.input_path.ends_with("a.zip"))
            .unwrap();
        assert_eq!(archive.status, FileStatus::Skipped, "{res:?}");
        assert_eq!(res.totals.as_ref().map(|t| t.skipped), Some(1), "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        let plans = data["plans"].as_array().unwrap();
        assert_eq!(plans.len(), 1, "{data:?}");
        assert_eq!(
            plans[0]["input"].as_str(),
            Some(dir.path().join("game.3ds").to_str().unwrap()),
            "{data:?}"
        );
    }

    #[tokio::test]
    async fn batch_keeps_a_cross_format_original_after_planning_its_reader() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.cci"), b"cci").unwrap();
        std::fs::write(dir.path().join("game.cia"), b"signed cia").unwrap();
        let req = json!({
            "operation": "ctr.convert",
            "input": dir.path(),
            "dry_run": true,
            "options": { "recursive": true, "on_conflict": "overwrite" }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert_eq!(res.records.len(), 2, "{res:?}");
        let status = |name: &str| {
            res.records
                .iter()
                .find(|record| record.input_path.ends_with(name))
                .map(|record| record.status)
        };
        assert_eq!(status("game.cia"), Some(FileStatus::Ok), "{res:?}");
        assert_eq!(status("game.cci"), Some(FileStatus::Skipped), "{res:?}");
        assert_eq!(
            std::fs::read(dir.path().join("game.cia")).unwrap(),
            b"signed cia"
        );
    }

    #[tokio::test]
    async fn batch_runs_a_same_format_writer_whose_destination_child_failed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.cia"), b"garbage").unwrap();
        std::fs::write(dir.path().join("game.decrypted.cia"), b"garbage").unwrap();
        let req = json!({
            "operation": "ctr.decrypt",
            "input": dir.path(),
            "options": { "recursive": true, "on_conflict": "overwrite", "skip_space_check": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert_eq!(res.records.len(), 2, "{res:?}");
        assert!(
            res.records
                .iter()
                .all(|record| record.status == FileStatus::Failed),
            "{res:?}"
        );
        assert_eq!(
            std::fs::read(dir.path().join("game.decrypted.cia")).unwrap(),
            b"garbage"
        );
    }

    #[tokio::test]
    async fn batch_rename_policy_does_not_dedupe_outputs() {
        let dir = tempfile::tempdir().unwrap();
        write_zip(&dir.path().join("a.zip"), &[("game.iso", b"x")]);
        write_zip(&dir.path().join("b.zip"), &[("game.iso", b"x")]);
        let req = json!({
            "operation": "cso.compress",
            "input": dir.path(),
            "dry_run": true,
            "options": { "recursive": true, "on_conflict": "rename" }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert_eq!(res.totals.as_ref().map(|t| (t.ok, t.skipped)), Some((2, 0)));
    }

    #[tokio::test]
    async fn batch_unlistable_archive_claims_no_output() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.7z"), b"not an archive").unwrap();
        write_iso(dir.path(), "game.iso");
        let req = json!({
            "operation": "cso.compress",
            "input": dir.path(),
            "dry_run": true,
            "options": { "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        let iso = res
            .records
            .iter()
            .find(|record| record.input_path.ends_with("game.iso"))
            .unwrap();
        assert_eq!(iso.status, FileStatus::Ok, "{res:?}");
    }

    #[tokio::test]
    async fn batch_twin_skip_covers_case_differences() {
        let dir = tempfile::tempdir().unwrap();
        write_iso(dir.path(), "game.iso");
        write_zip(&dir.path().join("GAME.zip"), &[("GAME.ISO", b"x")]);
        let req = json!({
            "operation": "cso.compress",
            "input": dir.path(),
            "dry_run": true,
            "options": { "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert_eq!(res.records.len(), 1, "{res:?}");
        assert_eq!(
            res.records[0].input_path,
            dir.path().join("game.iso").display().to_string()
        );
    }

    #[tokio::test]
    async fn single_file_recursive_still_names_batch_output_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let nsp = dir.path().join("game.nsp");
        std::fs::write(&nsp, b"nsp").unwrap();
        let req = |output_dir: Option<&str>| {
            json!({
                "operation": "nx.split",
                "input": nsp,
                "dry_run": true,
                "options": { "recursive": true, "output_dir": output_dir }
            })
        };

        let res = run_json(&req(None).to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        assert_eq!(
            data["output"].as_str(),
            dir.path().join("game_split").to_str()
        );

        // With an output directory the batch naming keeps the file name.
        let res = run_json(&req(Some("out")).to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        assert_eq!(data["output"].as_str(), Some("out/game_split"));

        // A template names each title's file, so the batch names no split
        // folder; without keys the dry run plans the template base.
        let req = json!({
            "operation": "nx.split",
            "input": nsp,
            "dry_run": true,
            "options": {
                "recursive": true,
                "output_template": "{titleId}.{ext}",
                "keys": dir.path().join("missing.keys")
            }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        assert_eq!(data["plans"][0]["output"].as_str(), dir.path().to_str());
        assert!(data["plans"][0]["missing_keys"].is_string(), "{data}");

        // An explicit output wins over the derived name.
        let req = json!({
            "operation": "nx.split",
            "input": nsp,
            "output": "custom_dir",
            "dry_run": true,
            "options": { "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        assert_eq!(data["output"].as_str(), Some("custom_dir"));

        // xenon.convert names its GoD directory the batch way for one file,
        // and refuses a title exactly like a folder run does.
        let iso = write_iso(dir.path(), "game.iso");
        let req = |title: Option<&str>| {
            json!({
                "operation": "xenon.convert",
                "input": iso,
                "dry_run": true,
                "options": { "recursive": true, "title": title }
            })
        };
        let res = run_json(&req(None).to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        assert_eq!(
            data["output"].as_str(),
            dir.path().join("game_god").to_str()
        );
        let res = run_json(&req(Some("Title")).to_string(), CancelToken::new()).await;
        assert_eq!(res.status, RunStatus::InvalidArgument.as_i32(), "{res:?}");

        // A non-directory-output op keeps the single-file fallback exactly
        // as it was: the input is processed as itself.
        let iso = write_iso(dir.path(), "disc.iso");
        let req = json!({
            "operation": "cso.compress",
            "input": iso,
            "options": { "recursive": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert!(dir.path().join("disc.cso").exists(), "{res:?}");
    }

    /// A CD cue set: a 300-sector MODE2/2352 bin and the sheet naming it.
    fn write_cue_set(dir: &Path, name: &str) -> (PathBuf, PathBuf) {
        std::fs::create_dir_all(dir).unwrap();
        let bin = dir.join(format!("{name} (Track 1).bin"));
        std::fs::write(&bin, vec![0u8; 2352 * 300]).unwrap();
        let cue = dir.join(format!("{name}.cue"));
        std::fs::write(
            &cue,
            format!(
                "FILE \"{name} (Track 1).bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n"
            ),
        )
        .unwrap();
        (cue, bin)
    }

    fn warnings(res: &RunResponse) -> Vec<&str> {
        res.events
            .iter()
            .filter_map(|event| match event {
                crate::runner::models::ProgressEvent::Warn { message } => Some(message.as_str()),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn delete_source_batch_removes_each_set_then_its_emptied_folder() {
        let dir = tempfile::tempdir().unwrap();
        let lib = dir.path().join("lib");
        let (cue, bin) = write_cue_set(&lib.join("Game A"), "Game A");
        std::fs::write(lib.join("Game A/.DS_Store"), b"junk").unwrap();
        let (a, shared) = write_cue_set(&lib.join("Pair"), "A");
        std::fs::copy(&a, lib.join("Pair/B.cue")).unwrap();
        let out = dir.path().join("out");
        let req = json!({
            "operation": "chd.compress",
            "input": lib,
            "options": { "recursive": true, "delete_source": true, "output_dir": out }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert!(out.join("Game A/Game A.chd").is_file(), "{res:?}");
        assert!(out.join("Pair/B.chd").is_file(), "{res:?}");
        assert!(!cue.exists() && !bin.exists());
        // A.cue went first and kept the bin B.cue still reads; B took it.
        assert!(
            warnings(&res)
                .iter()
                .any(|warning| warning.contains("A (Track 1).bin")
                    && warning.contains("another scanned unit references it")),
            "{:?}",
            warnings(&res)
        );
        assert!(!shared.exists());
        assert!(!lib.join("Game A").exists() && !lib.join("Pair").exists());
        assert!(lib.is_dir());
    }

    #[tokio::test]
    async fn delete_source_keeps_the_sources_of_failed_and_skipped_items() {
        let dir = tempfile::tempdir().unwrap();
        let run = |input: &Path, operation: &str, options: serde_json::Value| {
            let mut options = options;
            options["delete_source"] = json!(true);
            json!({ "operation": operation, "input": input, "options": options }).to_string()
        };

        let broken = dir.path().join("Broken/Broken.cue");
        std::fs::create_dir_all(broken.parent().unwrap()).unwrap();
        std::fs::write(
            &broken,
            "FILE \"Missing.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n",
        )
        .unwrap();
        let res = run_json(&run(&broken, "chd.compress", json!({})), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
        assert!(broken.exists());

        let (cue, bin) = write_cue_set(&dir.path().join("Done"), "Done");
        std::fs::write(dir.path().join("Done/Done.chd"), b"old").unwrap();
        let res = run_json(
            &run(&cue, "chd.compress", json!({ "on_conflict": "skip" })),
            CancelToken::new(),
        )
        .await;
        assert!(res.ok, "{res:?}");
        assert_eq!(res.records[0].status, FileStatus::Skipped, "{res:?}");
        assert!(cue.exists() && bin.exists());

        let wux = dir.path().join("Wii U/Game.wud");
        std::fs::create_dir_all(wux.parent().unwrap()).unwrap();
        let mut header = b"WUX0".to_vec();
        header.extend([0x2E, 0xD0, 0x99, 0x10]);
        header.resize(0x40, 0);
        std::fs::write(&wux, header).unwrap();
        let res = run_json(&run(&wux, "wup.to_wux", json!({})), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert_eq!(res.records[0].status, FileStatus::Skipped, "{res:?}");
        assert!(wux.exists());
    }

    #[tokio::test]
    async fn delete_source_dry_run_deletes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let lib = dir.path().join("lib");
        let (cue, bin) = write_cue_set(&lib.join("Game"), "Game");
        let req = json!({
            "operation": "chd.compress",
            "input": lib,
            "dry_run": true,
            "options": { "recursive": true, "delete_source": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert!(cue.exists() && bin.exists());

        // The continuation goes with its first part, so the batch skips it
        // instead of failing on a part that a real run already deleted.
        let wiiu = dir.path().join("wiiu");
        std::fs::create_dir_all(&wiiu).unwrap();
        for part in ["game_part1.wud", "game_part2.wud"] {
            std::fs::write(wiiu.join(part), vec![0u8; 0x8000]).unwrap();
        }
        let req = json!({
            "operation": "wup.to_wux",
            "input": wiiu,
            "dry_run": true,
            "options": { "recursive": true, "delete_source": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let second = res
            .records
            .iter()
            .find(|record| record.input_path.ends_with("game_part2.wud"))
            .expect("a row for the continuation");
        assert_eq!(second.status, FileStatus::Skipped, "{second:?}");
        assert_eq!(
            second.error.as_deref(),
            Some("would be deleted with the source set it belongs to")
        );
        assert!(wiiu.join("game_part1.wud").exists() && wiiu.join("game_part2.wud").exists());
    }

    #[tokio::test]
    async fn delete_source_under_verify_after_needs_a_passing_output_check() {
        let dir = tempfile::tempdir().unwrap();
        let (cue, bin) = write_cue_set(&dir.path().join("Game"), "Game");
        let req = json!({
            "operation": "chd.compress",
            "input": cue,
            "options": {
                "delete_source": true,
                "verify_after": true,
                "output_dir": dir.path().join("out")
            }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert!(!cue.exists() && !bin.exists());
        assert!(!dir.path().join("Game").exists());

        std::fs::create_dir_all(dir.path().join("psp")).unwrap();
        let iso = write_iso(&dir.path().join("psp"), "game.iso");
        let compress = json!({ "operation": "cso.compress", "input": iso });
        let res = run_json(&compress.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let cso = iso.with_extension("cso");
        let req = json!({
            "operation": "cso.decompress",
            "input": cso,
            "options": {
                "delete_source": true,
                "verify_after": true,
                "output_dir": dir.path().join("isos")
            }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert_eq!(res.status, RunStatus::Failed.as_i32(), "{res:?}");
        assert_eq!(res.records[0].status, FileStatus::Failed);
        assert_eq!(
            res.records[0].error.as_deref(),
            Some("source kept: no output check for this format")
        );
        assert!(cso.exists());
        assert!(dir.path().join("isos/game.iso").exists());
    }

    #[tokio::test]
    async fn delete_source_is_rejected_where_the_output_does_not_replace_the_input() {
        let dir = tempfile::tempdir().unwrap();
        let iso = write_iso(dir.path(), "game.iso");
        let req = json!({
            "operation": "chd.extract",
            "input": iso,
            "options": { "delete_source": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert_eq!(res.status, RunStatus::InvalidArgument.as_i32(), "{res:?}");
        assert!(
            res.message.contains("delete_source is not supported"),
            "{res:?}"
        );

        let wud = dir.path().join("game.wud");
        std::fs::write(&wud, vec![0u8; 0x8000]).unwrap();
        let req = json!({
            "operation": "wup.to-wux",
            "input": wud,
            "dry_run": true,
            "options": { "delete_source": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert!(wud.exists());
    }

    /// The output-name collision `delete_source` guards: a second source
    /// written onto the output of one already deleted would leave neither.
    #[tokio::test]
    async fn delete_source_never_writes_a_second_source_onto_a_deleted_ones_output() {
        let dir = tempfile::tempdir().unwrap();
        let lib = dir.path().join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        let first = write_iso(&lib, "A.iso");
        let second = lib.join("B.iso");
        std::fs::write(&second, vec![0xAB; 4 * 2048]).unwrap();
        let out = dir.path().join("out");
        let req = json!({
            "operation": "cso.compress",
            "input": lib,
            "options": {
                "recursive": true,
                "delete_source": true,
                "on_conflict": "overwrite",
                "output_template": "Same.cso",
                "output_dir": out
            }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(!first.exists() && second.exists(), "{res:?}");
        let row = res
            .records
            .iter()
            .find(|record| record.input_path.ends_with("B.iso"))
            .expect("a row for the second source");
        assert_eq!(row.status, FileStatus::Failed, "{row:?}");
        assert!(
            row.error
                .as_deref()
                .is_some_and(|error| error.starts_with("output_template resolves to ")
                    && error.contains("A.iso of this run already writes")),
            "{row:?}"
        );
        let restore = json!({
            "operation": "cso.decompress",
            "input": out.join("Same.cso"),
            "output": dir.path().join("restored.iso")
        });
        let res = run_json(&restore.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert_eq!(
            std::fs::read(dir.path().join("restored.iso")).unwrap(),
            (0..4 * 2048).map(|i| i as u8).collect::<Vec<_>>()
        );

        // Two single runs, the way the GUI queues files, collide the same way.
        let first = write_iso(dir.path(), "C.iso");
        let second = dir.path().join("D.iso");
        std::fs::write(&second, vec![0xCD; 4 * 2048]).unwrap();
        let output = dir.path().join("single/Same.cso");
        let single = |input: &Path| {
            json!({
                "operation": "cso.compress",
                "input": input,
                "output": output,
                "options": { "delete_source": true, "on_conflict": "overwrite" }
            })
            .to_string()
        };
        let res = run_json(&single(&first), CancelToken::new()).await;
        assert!(res.ok && !first.exists(), "{res:?}");
        let written = std::fs::read(&output).unwrap();
        let res = run_json(&single(&second), CancelToken::new()).await;
        assert_eq!(res.status, RunStatus::Failed.as_i32(), "{res:?}");
        assert!(res.message.starts_with("source kept: "), "{res:?}");
        assert!(second.exists());
        assert_eq!(std::fs::read(&output).unwrap(), written);

        // A run that keeps its source must not replace that only copy either.
        let keep = json!({
            "operation": "cso.compress",
            "input": second,
            "output": output,
            "options": { "on_conflict": "overwrite" }
        });
        let res = run_json(&keep.to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
        assert!(
            !res.message.starts_with("source kept: ")
                && res.message.contains("is the only copy of"),
            "{res:?}"
        );
        assert_eq!(std::fs::read(&output).unwrap(), written);

        // A dry run reports the refusal the real run gives.
        let delete: serde_json::Value = serde_json::from_str(&single(&second)).unwrap();
        for (mut req, kept) in [(delete, true), (keep, false)] {
            req["dry_run"] = json!(true);
            let res = run_json(&req.to_string(), CancelToken::new()).await;
            assert_eq!(res.status, RunStatus::Failed.as_i32(), "{res:?}");
            assert_eq!(res.message.starts_with("source kept: "), kept, "{res:?}");
            assert!(res.message.contains("is the only copy of"), "{res:?}");
        }
        assert!(second.exists());
    }

    /// The only copy of a deleted source, as an earlier `delete_source` run
    /// leaves it.
    fn only_copy(dir: &Path, output: &Path) {
        std::fs::create_dir_all(output.parent().unwrap()).unwrap();
        std::fs::write(output, b"only copy").unwrap();
        crate::runner::release::claim_output(&dir.join("Deleted.iso"), output, true)
            .unwrap()
            .commit();
    }

    /// Writers that resolve their output outside a conversion claim it too.
    #[tokio::test]
    async fn cdn_to_cia_never_replaces_the_only_copy_of_a_deleted_source() {
        let dir = tempfile::tempdir().unwrap();
        let cdn = dir.path().join("title");
        std::fs::create_dir_all(&cdn).unwrap();
        let cia = dir.path().join("out/title.cia");
        only_copy(dir.path(), &cia);
        let req = json!({
            "operation": "ctr.cdn_to_cia",
            "input": cdn,
            "output": cia,
            "options": { "on_conflict": "overwrite" }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(
            !res.ok && res.message.contains("is the only copy of"),
            "{res:?}"
        );
        assert_eq!(std::fs::read(&cia).unwrap(), b"only copy");
    }

    /// A dry run checks only a path its real run would write: a skip onto
    /// an only copy plans the skip the real run makes.
    #[tokio::test]
    async fn a_dry_run_skipping_an_only_copy_plans_the_skip() {
        let dir = tempfile::tempdir().unwrap();
        let iso = write_iso(dir.path(), "game.iso");
        let cso = dir.path().join("out/game.cso");
        only_copy(dir.path(), &cso);
        let req = json!({
            "operation": "cso.compress",
            "input": iso,
            "output": cso,
            "dry_run": true,
            "options": { "on_conflict": "skip" }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert_eq!(res.records[0].status, FileStatus::Skipped, "{res:?}");
    }

    /// A new file saved where a deleted source was is not that source: it
    /// never overwrites the output left as its only copy.
    #[tokio::test]
    async fn delete_source_never_lets_a_new_file_at_a_deleted_path_replace_its_output() {
        let dir = tempfile::tempdir().unwrap();
        let iso = write_iso(dir.path(), "C.iso");
        let output = dir.path().join("out/C.cso");
        let req = json!({
            "operation": "cso.compress",
            "input": iso,
            "output": output,
            "options": { "delete_source": true, "on_conflict": "overwrite" }
        })
        .to_string();
        let res = run_json(&req, CancelToken::new()).await;
        assert!(res.ok && !iso.exists(), "{res:?}");
        let written = std::fs::read(&output).unwrap();
        std::fs::write(&iso, vec![0xEE; 4 * 2048]).unwrap();
        let res = run_json(&req, CancelToken::new()).await;
        assert_eq!(res.status, RunStatus::Failed.as_i32(), "{res:?}");
        assert!(
            res.message.starts_with("source kept: ") && res.message.contains("is the only copy of"),
            "{res:?}"
        );
        assert!(iso.exists());
        assert_eq!(std::fs::read(&output).unwrap(), written);
    }

    /// A folder output claims nothing, but never writes over a held output
    /// inside it.
    #[tokio::test]
    async fn nx_split_never_writes_into_a_folder_holding_an_only_copy() {
        let dir = tempfile::tempdir().unwrap();
        let nsp = dir.path().join("game.nsp");
        std::fs::write(&nsp, b"nsp").unwrap();
        let out = dir.path().join("split");
        let held = out.join("Game.nsp");
        only_copy(dir.path(), &held);
        let req = json!({
            "operation": "nx.split",
            "input": nsp,
            "output": out,
            "dry_run": true,
            "options": { "on_conflict": "overwrite" }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(
            !res.ok && res.message.contains("is the only copy of"),
            "{res:?}"
        );
        assert_eq!(std::fs::read(&held).unwrap(), b"only copy");
    }

    /// A delete run that failed, or kept its source, leaves the output it
    /// claimed free for the next source.
    #[tokio::test]
    async fn delete_source_frees_the_output_of_a_run_that_kept_its_source() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("out/Same.chd");
        let compress = |input: &Path| {
            json!({
                "operation": "chd.compress",
                "input": input,
                "output": output,
                "options": { "delete_source": true }
            })
            .to_string()
        };
        let broken = dir.path().join("Broken.cue");
        std::fs::write(
            &broken,
            "FILE \"Missing.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n",
        )
        .unwrap();
        let res = run_json(&compress(&broken), CancelToken::new()).await;
        assert!(!res.ok && broken.exists(), "{res:?}");
        let (cue, bin) = write_cue_set(&dir.path().join("Game"), "Game");
        let res = run_json(&compress(&cue), CancelToken::new()).await;
        assert!(res.ok && !cue.exists() && !bin.exists(), "{res:?}");

        let first = write_iso(dir.path(), "a.iso");
        let second = dir.path().join("b.iso");
        std::fs::write(&second, vec![0xAB; 4 * 2048]).unwrap();
        for iso in [&first, &second] {
            let req = json!({ "operation": "cso.compress", "input": iso });
            assert!(run_json(&req.to_string(), CancelToken::new()).await.ok);
        }
        let restored = dir.path().join("isos/game.iso");
        let decompress = |input: PathBuf, options: serde_json::Value| {
            json!({
                "operation": "cso.decompress",
                "input": input,
                "output": restored,
                "options": options
            })
            .to_string()
        };
        let kept = json!({ "delete_source": true, "verify_after": true });
        let res = run_json(
            &decompress(first.with_extension("cso"), kept),
            CancelToken::new(),
        )
        .await;
        assert_eq!(res.status, RunStatus::Failed.as_i32(), "{res:?}");
        assert!(first.with_extension("cso").exists());
        let replace = json!({ "delete_source": true, "on_conflict": "overwrite" });
        let res = run_json(
            &decompress(second.with_extension("cso"), replace),
            CancelToken::new(),
        )
        .await;
        assert!(res.ok && !second.with_extension("cso").exists(), "{res:?}");
        assert_eq!(std::fs::read(&restored).unwrap(), vec![0xAB; 4 * 2048]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn delete_source_fails_the_record_when_a_source_cannot_be_removed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Game");
        let (cue, bin) = write_cue_set(&game, "Game");
        std::fs::set_permissions(&game, std::fs::Permissions::from_mode(0o555)).unwrap();
        let req = json!({
            "operation": "chd.compress",
            "input": cue,
            "options": { "delete_source": true, "output_dir": dir.path().join("out") }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        std::fs::set_permissions(&game, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(res.status, RunStatus::Failed.as_i32(), "{res:?}");
        assert_eq!(res.records[0].status, FileStatus::Failed);
        assert!(
            res.records[0]
                .error
                .as_deref()
                .is_some_and(|error| error.starts_with("source not removed: ")),
            "{res:?}"
        );
        assert!(cue.exists() && bin.exists());
        assert!(dir.path().join("out/Game.chd").is_file());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn delete_source_batch_runs_past_an_unreadable_folder_below_its_depth() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let lib = dir.path().join("lib");
        let (cue, bin) = write_cue_set(&lib, "Game");
        let locked = lib.join("Locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let req = json!({
            "operation": "chd.compress",
            "input": lib,
            "options": {
                "recursive": true,
                "max_depth": 1,
                "delete_source": true,
                "output_dir": dir.path().join("out")
            }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(res.ok, "{res:?}");
        assert!(!cue.exists() && !bin.exists(), "{res:?}");
    }

    #[tokio::test]
    async fn delete_source_skips_a_split_part_its_first_part_already_took() {
        let dir = tempfile::tempdir().unwrap();
        let req = json!({
            "operation": "wup.to_wux",
            "input": dir.path().join("game_part2.wud"),
            "options": { "delete_source": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        assert_eq!(res.records[0].status, FileStatus::Skipped);
        assert_eq!(
            res.records[0].error.as_deref(),
            Some("deleted with the source set it belongs to")
        );
    }

    #[tokio::test]
    async fn delete_source_batch_skips_a_track_its_sheet_took() {
        let dir = tempfile::tempdir().unwrap();
        let lib = dir.path().join("lib");
        let game = lib.join("Game");
        std::fs::create_dir_all(&game).unwrap();
        let cue = game.join("Game.cue");
        let iso = game.join("Game.iso");
        std::fs::write(&iso, vec![0u8; 4 * 2352]).unwrap();
        std::fs::write(
            &cue,
            "FILE \"Game.iso\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n",
        )
        .unwrap();
        let req = json!({
            "operation": "chd.compress",
            "input": lib,
            "options": {
                "recursive": true,
                "delete_source": true,
                "output_dir": dir.path().join("out")
            }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
        let row = res
            .records
            .iter()
            .find(|record| record.input_path.ends_with("Game.iso"))
            .expect("a row for the track");
        assert_eq!(row.status, FileStatus::Skipped, "{row:?}");
        assert_eq!(
            row.error.as_deref(),
            Some("deleted with the source set it belongs to")
        );
        assert!(!cue.exists() && !iso.exists() && !game.exists());
    }

    #[tokio::test]
    async fn delete_source_dry_run_keeps_what_verify_after_would_keep() {
        let dir = tempfile::tempdir().unwrap();
        let cso = dir.path().join("game.cso");
        std::fs::write(&cso, b"x").unwrap();
        let req = json!({
            "operation": "cso.decompress",
            "input": cso,
            "dry_run": true,
            "options": { "delete_source": true, "verify_after": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert_eq!(res.status, RunStatus::Failed.as_i32(), "{res:?}");
        assert_eq!(res.records[0].status, FileStatus::Failed);
        assert_eq!(
            res.records[0].error.as_deref(),
            Some("source kept: no output check for this format")
        );
        assert!(
            warnings(&res)
                .iter()
                .any(|warning| warning.ends_with("no output check for this format")),
            "{res:?}"
        );
    }

    /// Zip the flat files of each `(folder, dir)` under that folder (an empty
    /// folder puts them at the archive root), plus loose `(name, bytes)` entries.
    #[cfg(feature = "embedded-keys")]
    fn zip_cdn(zip_path: &Path, titles: &[(&str, &Path)], extra: &[(&str, &[u8])]) {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(zip_path).unwrap());
        let opts: zip::write::SimpleFileOptions =
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (folder, dir) in titles {
            for entry in std::fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let name = entry.file_name().to_string_lossy().into_owned();
                let name = if folder.is_empty() {
                    name
                } else {
                    format!("{folder}/{name}")
                };
                zip.start_file(name, opts).unwrap();
                zip.write_all(&std::fs::read(entry.path()).unwrap())
                    .unwrap();
            }
        }
        for (name, bytes) in extra {
            zip.start_file(*name, opts).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    #[cfg(feature = "embedded-keys")]
    fn cdn_title_zip(zip_path: &Path, title_id: u64, extra: &[(&str, &[u8])]) {
        let src = tempfile::tempdir().unwrap();
        crate::nintendo::ctr::test_fixtures::write_encrypted_cdn_title(
            src.path(),
            title_id,
            0,
            true,
        );
        zip_cdn(zip_path, &[("", src.path())], extra);
    }

    #[cfg(feature = "embedded-keys")]
    async fn run_cdn_to_cia(
        input: &Path,
        dry_run: bool,
        options: serde_json::Value,
    ) -> RunResponse {
        let req = json!({
            "operation": "ctr.cdn_to_cia",
            "input": input,
            "dry_run": dry_run,
            "options": options
        });
        run_json(&req.to_string(), CancelToken::new()).await
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_cia_converts_the_title_in_an_archive() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("Cool Game.zip");
        cdn_title_zip(&zip, 0x0004_0000_0001_1100, &[]);

        let res = run_cdn_to_cia(&zip, false, json!({})).await;
        assert!(res.ok, "{res:?}");
        let cia = dir.path().join("Cool Game.cia");
        assert!(std::fs::metadata(&cia).unwrap().len() > 0);
        assert!(zip.exists());
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_cia_archive_with_decrypt_and_compress_writes_a_zcia() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("Cool Game.zip");
        cdn_title_zip(&zip, 0x0004_0000_0001_1200, &[]);

        let res = run_cdn_to_cia(&zip, false, json!({ "decrypt": true, "compress": true })).await;
        assert!(res.ok, "{res:?}");
        assert!(dir.path().join("Cool Game.zcia").exists());
        assert!(!dir.path().join("Cool Game.cia").exists());
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_cia_archive_with_two_titles_fails_naming_the_archive() {
        use crate::nintendo::ctr::test_fixtures::write_encrypted_cdn_title;

        let dir = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        let (a, b) = (src.path().join("a"), src.path().join("b"));
        write_encrypted_cdn_title(&a, 0x0004_0000_0001_1300, 0, true);
        write_encrypted_cdn_title(&b, 0x0004_0000_0001_1400, 0, true);
        let zip = dir.path().join("Two Titles.zip");
        zip_cdn(&zip, &[("A", &a), ("B", &b)], &[]);

        let res = run_cdn_to_cia(&zip, false, json!({})).await;
        assert!(!res.ok, "{res:?}");
        assert!(res.message.contains("Two Titles.zip"), "{res:?}");
        assert!(!dir.path().join("Two Titles.cia").exists());
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_cia_archive_without_a_title_fails_naming_the_archive() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("Not A Title.zip");
        zip_cdn(&zip, &[], &[("readme.txt", b"hello")]);

        let res = run_cdn_to_cia(&zip, false, json!({})).await;
        assert!(!res.ok, "{res:?}");
        assert!(res.message.contains("Not A Title.zip"), "{res:?}");
        assert!(!dir.path().join("Not A Title.cia").exists());
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_cia_recursive_converts_folders_and_archives_and_records_a_bad_archive() {
        let dir = tempfile::tempdir().unwrap();
        crate::nintendo::ctr::test_fixtures::write_encrypted_cdn_title(
            &dir.path().join("A"),
            0x0004_0000_0001_1500,
            0,
            true,
        );
        cdn_title_zip(&dir.path().join("B.zip"), 0x0004_0000_0001_1600, &[]);
        zip_cdn(
            &dir.path().join("junk.zip"),
            &[],
            &[("readme.txt", b"hello")],
        );

        let res = run_cdn_to_cia(dir.path(), false, json!({ "recursive": true })).await;
        for stem in ["A", "B"] {
            let cia = dir.path().join(format!("{stem}.cia"));
            assert!(
                std::fs::metadata(&cia).is_ok_and(|meta| meta.len() > 0),
                "{stem}: {res:?}"
            );
        }
        assert!(!dir.path().join("junk.cia").exists());
        let failed: Vec<_> = res
            .records
            .iter()
            .filter(|record| record.status == FileStatus::Failed)
            .collect();
        assert_eq!(failed.len(), 1, "{:?}", res.records);
        assert!(failed[0].input_path.ends_with("junk.zip"), "{failed:?}");
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_cia_cleanup_removes_an_archive_holding_only_the_title() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("Cool Game.zip");
        cdn_title_zip(&zip, 0x0004_0000_0001_1700, &[]);

        let res = run_cdn_to_cia(&zip, false, json!({ "cleanup": true })).await;
        assert!(res.ok, "{res:?}");
        assert!(dir.path().join("Cool Game.cia").exists());
        assert!(!zip.exists());
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_cia_cleanup_keeps_an_archive_with_extra_entries() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("Cool Game.zip");
        cdn_title_zip(&zip, 0x0004_0000_0001_1800, &[("readme.txt", b"hello")]);

        let res = run_cdn_to_cia(&zip, false, json!({ "cleanup": true })).await;
        assert!(res.ok, "{res:?}");
        assert!(dir.path().join("Cool Game.cia").exists());
        assert!(zip.exists());
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_cia_archive_dry_run_plans_the_stem_output_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("Cool Game.zip");
        cdn_title_zip(&zip, 0x0004_0000_0001_1900, &[]);

        let res = run_cdn_to_cia(&zip, true, json!({})).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        assert_eq!(
            data["output"].as_str(),
            dir.path().join("Cool Game.cia").to_str()
        );
        assert!(!dir.path().join("Cool Game.cia").exists());
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_cia_converts_a_tar_gz_archive() {
        use crate::nintendo::ctr::test_fixtures::write_encrypted_cdn_title;

        let dir = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        write_encrypted_cdn_title(src.path(), 0x0004_0000_0001_2000, 0, true);
        let files: Vec<(String, Vec<u8>)> = std::fs::read_dir(src.path())
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    std::fs::read(entry.path()).unwrap(),
                )
            })
            .collect();
        let entries: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
            .collect();
        let archive = dir.path().join("Game.tar.gz");
        write_tar(&archive, true, &entries);

        let res = run_cdn_to_cia(&archive, false, json!({})).await;
        assert!(res.ok, "{res:?}");
        let cia = dir.path().join("Game.cia");
        assert!(std::fs::metadata(&cia).is_ok_and(|meta| meta.len() > 0));
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_cia_recursive_converts_one_of_a_folder_and_archive_with_the_same_output() {
        let dir = tempfile::tempdir().unwrap();
        crate::nintendo::ctr::test_fixtures::write_encrypted_cdn_title(
            &dir.path().join("Game"),
            0x0004_0000_0001_2100,
            0,
            true,
        );
        cdn_title_zip(&dir.path().join("Game.zip"), 0x0004_0000_0001_2200, &[]);

        let res = run_cdn_to_cia(dir.path(), false, json!({ "recursive": true })).await;
        assert!(res.ok, "{res:?}");
        assert!(
            std::fs::metadata(dir.path().join("Game.cia")).is_ok_and(|meta| meta.len() > 0),
            "{res:?}"
        );
        assert_eq!(res.records.len(), 2, "{res:?}");
        let skipped: Vec<_> = res
            .records
            .iter()
            .filter(|record| record.status == FileStatus::Skipped)
            .collect();
        assert_eq!(skipped.len(), 1, "{res:?}");
        assert!(
            skipped[0]
                .error
                .as_deref()
                .is_some_and(|error| error.contains("same output")),
            "{res:?}"
        );
        assert_eq!(
            res.records
                .iter()
                .filter(|record| record.status == FileStatus::Ok)
                .count(),
            1,
            "{res:?}"
        );
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_cia_forges_a_missing_ticket_for_an_archive_and_leaves_it_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        crate::nintendo::ctr::test_fixtures::write_encrypted_cdn_title(
            src.path(),
            0x0004_0000_0001_2300,
            0,
            false,
        );
        let zip = dir.path().join("No Ticket.zip");
        zip_cdn(&zip, &[("", src.path())], &[]);
        let before = std::fs::read(&zip).unwrap();

        let res = run_cdn_to_cia(&zip, false, json!({ "ensure_ticket_exists": true })).await;
        assert!(res.ok, "{res:?}");
        let cia = dir.path().join("No Ticket.cia");
        assert!(std::fs::metadata(&cia).is_ok_and(|meta| meta.len() > 0));
        assert_eq!(std::fs::read(&zip).unwrap(), before);
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_cia_archive_honours_output_dir() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("Cool Game.zip");
        cdn_title_zip(&zip, 0x0004_0000_0001_2400, &[]);
        let out = dir.path().join("out");

        let res = run_cdn_to_cia(&zip, false, json!({ "output_dir": out })).await;
        assert!(res.ok, "{res:?}");
        assert!(std::fs::metadata(out.join("Cool Game.cia")).is_ok_and(|meta| meta.len() > 0));
        assert!(!dir.path().join("Cool Game.cia").exists());
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_cia_recursive_cleanup_removes_only_title_only_archives() {
        let dir = tempfile::tempdir().unwrap();
        let only = dir.path().join("A.zip");
        let more = dir.path().join("B.zip");
        cdn_title_zip(&only, 0x0004_0000_0001_2500, &[]);
        cdn_title_zip(&more, 0x0004_0000_0001_2600, &[("readme.txt", b"hello")]);

        let res = run_cdn_to_cia(
            dir.path(),
            false,
            json!({ "recursive": true, "cleanup": true }),
        )
        .await;
        assert!(res.ok, "{res:?}");
        assert!(dir.path().join("A.cia").exists());
        assert!(dir.path().join("B.cia").exists());
        assert!(!only.exists());
        assert!(more.exists());
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_cia_cleanup_keeps_the_archive_when_the_conversion_fails() {
        let dir = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        crate::nintendo::ctr::test_fixtures::write_encrypted_cdn_title(
            src.path(),
            0x0004_0000_0001_2700,
            0,
            false,
        );
        let zip = dir.path().join("No Ticket.zip");
        zip_cdn(&zip, &[("", src.path())], &[]);

        let res = run_cdn_to_cia(&zip, false, json!({ "cleanup": true })).await;
        assert!(!res.ok, "{res:?}");
        assert!(res.message.contains("No Ticket.zip"), "{res:?}");
        assert!(zip.exists());
        assert!(!dir.path().join("No Ticket.cia").exists());
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_cia_refuses_to_write_over_its_input_archive() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("Cool Game.zip");
        cdn_title_zip(&zip, 0x0004_0000_0001_2800, &[]);
        let before = std::fs::read(&zip).unwrap();

        let req = json!({
            "operation": "ctr.cdn_to_cia",
            "input": zip,
            "output": zip,
            "options": { "cleanup": true, "on_conflict": "overwrite" }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
        assert_eq!(std::fs::read(&zip).unwrap(), before);
    }

    /// No multi-volume rar holding a CDN title can be built here, so the
    /// keep decision is checked on the names that make a set.
    #[test]
    fn cdn_cleanup_keeps_every_multi_volume_rar() {
        let dir = tempfile::tempdir().unwrap();
        let touch = |name: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, b"x").unwrap();
            path
        };
        let first = touch("set.part1.rar");
        let later = touch("set.part2.rar");
        let old = touch("old.rar");
        touch("old.r00");
        let single = touch("single.rar");
        let zip = touch("game.zip");

        for kept in [&first, &later, &old] {
            assert!(split_rar_note(kept).is_some(), "{}", kept.display());
        }
        assert!(split_rar_note(&single).is_none());
        assert!(split_rar_note(&zip).is_none());
    }

    #[cfg(feature = "embedded-keys")]
    const WUP_TITLE_ID: u64 = 0x0005_0000_1010_1000;

    #[cfg(feature = "embedded-keys")]
    fn wup_title_dir(
        dir: &Path,
        title_id: u64,
        ticket: crate::nintendo::wup::test_fixtures::WupTicketMode,
    ) {
        crate::nintendo::wup::test_fixtures::write_wup_cdn_title(dir, title_id, ticket, true);
    }

    #[cfg(feature = "embedded-keys")]
    fn wup_title_zip(zip_path: &Path, title_id: u64, extra: &[(&str, &[u8])]) {
        let src = tempfile::tempdir().unwrap();
        wup_title_dir(
            src.path(),
            title_id,
            crate::nintendo::wup::test_fixtures::WupTicketMode::Ticket,
        );
        zip_cdn(zip_path, &[("", src.path())], extra);
    }

    /// The `.wua` holds the title's one file, byte for byte.
    #[cfg(feature = "embedded-keys")]
    fn assert_wua_holds_the_title(wua: &Path, title_id: u64) {
        assert!(
            std::fs::metadata(wua).is_ok_and(|meta| meta.len() > 0),
            "{wua:?}"
        );
        let mut reader = crate::zar::ZarReader::open(std::fs::File::open(wua).unwrap()).unwrap();
        let index = reader
            .lookup(&format!(
                "{title_id:016x}_v{}/content/hello.bin",
                crate::nintendo::wup::test_fixtures::TEST_TITLE_VERSION
            ))
            .unwrap();
        let mut bytes = Vec::new();
        reader.read_file(index, &mut bytes).unwrap();
        assert_eq!(bytes, (0u8..32).collect::<Vec<_>>());
    }

    #[cfg(feature = "embedded-keys")]
    async fn run_cdn_to_wua(
        input: &Path,
        dry_run: bool,
        options: serde_json::Value,
    ) -> RunResponse {
        let req = json!({
            "operation": "wup.cdn_to_wua",
            "input": input,
            "dry_run": dry_run,
            "options": options
        });
        run_json(&req.to_string(), CancelToken::new()).await
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_wua_converts_a_folder_with_the_raw_cdn_names() {
        use crate::nintendo::wup::test_fixtures::WupTicketMode;

        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Cool Game");
        wup_title_dir(&folder, WUP_TITLE_ID, WupTicketMode::Ticket);

        let res = run_cdn_to_wua(&folder, false, json!({})).await;
        assert!(res.ok, "{res:?}");
        assert_wua_holds_the_title(&dir.path().join("Cool Game.wua"), WUP_TITLE_ID);
        assert!(folder.join("tmd").exists());
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_wua_converts_the_title_in_an_archive() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("Cool Game.zip");
        wup_title_zip(&zip, WUP_TITLE_ID, &[]);

        let res = run_cdn_to_wua(&zip, false, json!({})).await;
        assert!(res.ok, "{res:?}");
        assert_wua_holds_the_title(&dir.path().join("Cool Game.wua"), WUP_TITLE_ID);
        assert!(zip.exists());
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_wua_converts_a_ticketless_folder_with_the_derived_key() {
        use crate::nintendo::wup::test_fixtures::WupTicketMode;

        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("No Ticket");
        wup_title_dir(&folder, WUP_TITLE_ID, WupTicketMode::NoTicketDerivedKey);

        let res = run_cdn_to_wua(&folder, false, json!({})).await;
        assert!(res.ok, "{res:?}");
        assert_wua_holds_the_title(&dir.path().join("No Ticket.wua"), WUP_TITLE_ID);
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_wua_recursive_converts_folders_and_archives_and_records_a_bad_archive() {
        use crate::nintendo::wup::test_fixtures::WupTicketMode;

        let dir = tempfile::tempdir().unwrap();
        wup_title_dir(&dir.path().join("A"), WUP_TITLE_ID, WupTicketMode::Ticket);
        wup_title_zip(&dir.path().join("B.zip"), WUP_TITLE_ID + 0x100, &[]);
        zip_cdn(
            &dir.path().join("junk.zip"),
            &[],
            &[("readme.txt", b"hello")],
        );

        let res = run_cdn_to_wua(dir.path(), false, json!({ "recursive": true })).await;
        assert_wua_holds_the_title(&dir.path().join("A.wua"), WUP_TITLE_ID);
        assert_wua_holds_the_title(&dir.path().join("B.wua"), WUP_TITLE_ID + 0x100);
        assert!(!dir.path().join("junk.wua").exists());
        let failed: Vec<_> = res
            .records
            .iter()
            .filter(|record| record.status == FileStatus::Failed)
            .collect();
        assert_eq!(failed.len(), 1, "{:?}", res.records);
        assert!(failed[0].input_path.ends_with("junk.zip"), "{failed:?}");
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_wua_honours_output_dir() {
        use crate::nintendo::wup::test_fixtures::WupTicketMode;

        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Cool Game");
        wup_title_dir(&folder, WUP_TITLE_ID, WupTicketMode::Ticket);
        let out = dir.path().join("out");

        let res = run_cdn_to_wua(&folder, false, json!({ "output_dir": out })).await;
        assert!(res.ok, "{res:?}");
        assert_wua_holds_the_title(&out.join("Cool Game.wua"), WUP_TITLE_ID);
        assert!(!dir.path().join("Cool Game.wua").exists());
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_wua_dry_run_plans_the_output_and_writes_nothing() {
        use crate::nintendo::wup::test_fixtures::WupTicketMode;

        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Cool Game");
        wup_title_dir(&folder, WUP_TITLE_ID, WupTicketMode::Ticket);

        let res = run_cdn_to_wua(&folder, true, json!({})).await;
        assert!(res.ok, "{res:?}");
        let data = serde_json::to_value(res.data.unwrap()).unwrap();
        assert_eq!(
            data["output"].as_str(),
            dir.path().join("Cool Game.wua").to_str()
        );
        assert!(!dir.path().join("Cool Game.wua").exists());
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_wua_cleanup_removes_a_clean_folder_and_a_clean_archive() {
        use crate::nintendo::wup::test_fixtures::WupTicketMode;

        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Folder Game");
        wup_title_dir(&folder, WUP_TITLE_ID, WupTicketMode::Ticket);
        let zip = dir.path().join("Zip Game.zip");
        wup_title_zip(&zip, WUP_TITLE_ID + 0x100, &[]);

        for input in [&folder, &zip] {
            let res = run_cdn_to_wua(input, false, json!({ "cleanup": true })).await;
            assert!(res.ok, "{res:?}");
        }
        assert_wua_holds_the_title(&dir.path().join("Folder Game.wua"), WUP_TITLE_ID);
        assert_wua_holds_the_title(&dir.path().join("Zip Game.wua"), WUP_TITLE_ID + 0x100);
        assert!(!folder.exists());
        assert!(!zip.exists());
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_wua_cleanup_keeps_a_folder_and_an_archive_with_extra_files() {
        use crate::nintendo::wup::test_fixtures::WupTicketMode;

        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Folder Game");
        wup_title_dir(&folder, WUP_TITLE_ID, WupTicketMode::Ticket);
        std::fs::write(folder.join("notes.txt"), b"hello").unwrap();
        let zip = dir.path().join("Zip Game.zip");
        wup_title_zip(&zip, WUP_TITLE_ID + 0x100, &[("readme.txt", b"hello")]);

        for input in [&folder, &zip] {
            let res = run_cdn_to_wua(input, false, json!({ "cleanup": true })).await;
            assert!(res.ok, "{res:?}");
        }
        assert_wua_holds_the_title(&dir.path().join("Folder Game.wua"), WUP_TITLE_ID);
        assert_wua_holds_the_title(&dir.path().join("Zip Game.wua"), WUP_TITLE_ID + 0x100);
        assert!(folder.join("notes.txt").exists());
        assert!(zip.exists());
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_wua_refuses_to_write_over_its_input_archive() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("Cool Game.zip");
        wup_title_zip(&zip, WUP_TITLE_ID, &[]);
        let before = std::fs::read(&zip).unwrap();

        let req = json!({
            "operation": "wup.cdn_to_wua",
            "input": zip,
            "output": zip,
            "options": { "cleanup": true, "on_conflict": "overwrite" }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
        assert!(!res.message.contains("unknown operation"), "{res:?}");
        assert_eq!(std::fs::read(&zip).unwrap(), before);
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_wua_fails_naming_an_archive_that_holds_a_3ds_title() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("Three DS.zip");
        cdn_title_zip(&zip, 0x0004_0000_0001_3000, &[]);

        let res = run_cdn_to_wua(&zip, false, json!({})).await;
        assert!(!res.ok, "{res:?}");
        assert!(res.message.contains("Three DS.zip"), "{res:?}");
        assert!(!dir.path().join("Three DS.wua").exists());
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_wua_converts_a_folder_with_the_canonical_names() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Cool Game");
        crate::nintendo::wup::test_fixtures::write_wup_cdn_title(
            &folder,
            WUP_TITLE_ID,
            crate::nintendo::wup::test_fixtures::WupTicketMode::Ticket,
            false,
        );

        let res = run_cdn_to_wua(&folder, false, json!({})).await;
        assert!(res.ok, "{res:?}");
        assert_wua_holds_the_title(&dir.path().join("Cool Game.wua"), WUP_TITLE_ID);
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_wua_converts_a_zip_with_the_canonical_names() {
        let dir = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        crate::nintendo::wup::test_fixtures::write_wup_cdn_title(
            src.path(),
            WUP_TITLE_ID,
            crate::nintendo::wup::test_fixtures::WupTicketMode::Ticket,
            false,
        );
        let zip = dir.path().join("Cool Game.zip");
        zip_cdn(&zip, &[("", src.path())], &[]);

        let res = run_cdn_to_wua(&zip, false, json!({})).await;
        assert!(res.ok, "{res:?}");
        assert_wua_holds_the_title(&dir.path().join("Cool Game.wua"), WUP_TITLE_ID);
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_wua_output_passes_wup_verify() {
        use crate::nintendo::wup::test_fixtures::WupTicketMode;

        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Cool Game");
        wup_title_dir(&folder, WUP_TITLE_ID, WupTicketMode::Ticket);
        let res = run_cdn_to_wua(&folder, false, json!({})).await;
        assert!(res.ok, "{res:?}");

        let wua = dir.path().join("Cool Game.wua");
        let req = json!({ "operation": "wup.verify", "input": wua });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(res.ok, "{res:?}");
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_wua_fails_naming_a_folder_that_holds_a_3ds_title() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Three DS");
        crate::nintendo::ctr::test_fixtures::write_encrypted_cdn_title(
            &folder,
            0x0004_0000_0001_3100,
            0,
            true,
        );

        let res = run_cdn_to_wua(&folder, false, json!({})).await;
        assert!(!res.ok, "{res:?}");
        assert!(res.message.contains("Three DS"), "{res:?}");
        assert!(!dir.path().join("Three DS.wua").exists());
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_cia_fails_naming_an_archive_that_holds_a_wii_u_title() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("Wii U Game.zip");
        wup_title_zip(&zip, WUP_TITLE_ID, &[]);

        let res = run_cdn_to_cia(&zip, false, json!({})).await;
        assert!(!res.ok, "{res:?}");
        assert!(res.message.contains("Wii U Game.zip"), "{res:?}");
        assert!(!dir.path().join("Wii U Game.cia").exists());
        assert!(!dir.path().join("Wii U Game.zcia").exists());
    }

    /// Title folders under `root` that each hold one file their WUA does
    /// not pack: an older TMD, a bare twin of a `.app` content, and the
    /// hashes of a content the TMD does not list.
    #[cfg(feature = "embedded-keys")]
    fn wup_titles_with_an_unpacked_file(root: &Path) -> [(PathBuf, u64); 3] {
        use crate::nintendo::wup::test_fixtures::{WupTicketMode, write_wup_cdn_title};

        let old_tmd = root.join("Old TMD");
        write_wup_cdn_title(&old_tmd, WUP_TITLE_ID, WupTicketMode::Ticket, true);
        std::fs::copy(old_tmd.join("tmd"), old_tmd.join("tmd.31")).unwrap();
        let twin = root.join("Twin");
        write_wup_cdn_title(&twin, WUP_TITLE_ID + 0x100, WupTicketMode::Ticket, false);
        std::fs::copy(twin.join("00000001.app"), twin.join("00000001")).unwrap();
        let hashes = root.join("Unlisted Hashes");
        write_wup_cdn_title(&hashes, WUP_TITLE_ID + 0x200, WupTicketMode::Ticket, true);
        std::fs::write(hashes.join("00000002.h3"), [0u8; 20]).unwrap();
        [
            (old_tmd, WUP_TITLE_ID),
            (twin, WUP_TITLE_ID + 0x100),
            (hashes, WUP_TITLE_ID + 0x200),
        ]
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_wua_cleanup_keeps_a_folder_with_a_file_the_wua_does_not_pack() {
        let dir = tempfile::tempdir().unwrap();
        for (folder, title_id) in wup_titles_with_an_unpacked_file(dir.path()) {
            let before = std::fs::read_dir(&folder).unwrap().count();
            let res = run_cdn_to_wua(&folder, false, json!({ "cleanup": true })).await;
            assert!(res.ok, "{res:?}");
            assert_wua_holds_the_title(&folder.with_extension("wua"), title_id);
            assert_eq!(
                std::fs::read_dir(&folder).unwrap().count(),
                before,
                "{folder:?}"
            );
        }
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_wua_cleanup_keeps_an_archive_with_a_file_the_wua_does_not_pack() {
        let src = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        for (folder, title_id) in wup_titles_with_an_unpacked_file(src.path()) {
            let name = folder.file_name().unwrap().to_str().unwrap();
            let zip = dir.path().join(format!("{name}.zip"));
            zip_cdn(&zip, &[("", &folder)], &[]);
            let res = run_cdn_to_wua(&zip, false, json!({ "cleanup": true })).await;
            assert!(res.ok, "{res:?}");
            assert_wua_holds_the_title(&zip.with_extension("wua"), title_id);
            assert!(zip.exists(), "{zip:?}");
        }
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_wua_fails_on_an_incomplete_dump_and_cleanup_keeps_it() {
        use crate::nintendo::wup::test_fixtures::WupTicketMode;

        let dir = tempfile::tempdir().unwrap();
        let short = dir.path().join("Short");
        wup_title_dir(&short, WUP_TITLE_ID, WupTicketMode::Ticket);
        std::fs::OpenOptions::new()
            .write(true)
            .open(short.join("00000001"))
            .unwrap()
            .set_len(16)
            .unwrap();
        let zip = dir.path().join("Short Zip.zip");
        zip_cdn(&zip, &[("", &short)], &[]);
        let missing = dir.path().join("Missing");
        wup_title_dir(&missing, WUP_TITLE_ID, WupTicketMode::Ticket);
        std::fs::remove_file(missing.join("00000001")).unwrap();

        for (input, detail) in [
            (&short, "content 00000001 is 16 bytes but the TMD lists"),
            (&zip, "content 00000001 is 16 bytes but the TMD lists"),
            (&missing, "content 00000001 is missing"),
        ] {
            let res = run_cdn_to_wua(input, false, json!({ "cleanup": true })).await;
            assert!(!res.ok, "{res:?}");
            let name = input.file_name().unwrap().to_str().unwrap();
            assert!(res.message.contains(name), "{res:?}");
            assert!(res.message.contains(detail), "{res:?}");
            assert!(res.message.contains("the dump is incomplete"), "{res:?}");
            assert!(input.exists(), "{input:?}");
            assert!(!input.with_extension("wua").exists(), "{input:?}");
        }
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_wua_fails_on_a_content_that_does_not_match_its_hash_and_cleanup_keeps_it() {
        use crate::nintendo::wup::test_fixtures::WupTicketMode;

        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Corrupt");
        wup_title_dir(&folder, WUP_TITLE_ID, WupTicketMode::Ticket);
        // The zero-filled tail a preallocating downloader leaves when cut off.
        let content = folder.join("00000001");
        let mut bytes = std::fs::read(&content).unwrap();
        let half = bytes.len() / 2;
        bytes[half..].fill(0);
        std::fs::write(&content, bytes).unwrap();
        let zip = dir.path().join("Corrupt Zip.zip");
        zip_cdn(&zip, &[("", &folder)], &[]);

        for input in [&folder, &zip] {
            let res = run_cdn_to_wua(input, false, json!({ "cleanup": true })).await;
            assert!(!res.ok, "{res:?}");
            let name = input.file_name().unwrap().to_str().unwrap();
            assert!(res.message.contains(name), "{res:?}");
            assert!(
                res.message
                    .contains("content 00000001 does not match its TMD hash: the dump is corrupt"),
                "{res:?}"
            );
            assert!(input.exists(), "{input:?}");
            assert!(!input.with_extension("wua").exists(), "{input:?}");
        }
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_wua_names_a_wrong_derived_key_before_any_hash() {
        use crate::nintendo::wup::test_fixtures::WupTicketMode;

        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Wrong Key");
        wup_title_dir(&folder, WUP_TITLE_ID, WupTicketMode::NoTicketOtherKey);

        let res = run_cdn_to_wua(&folder, false, json!({ "cleanup": true })).await;
        assert!(!res.ok, "{res:?}");
        assert!(res.message.contains("Wrong Key"), "{res:?}");
        assert!(
            res.message
                .contains("the key derived from the title ID does not decrypt it"),
            "{res:?}"
        );
        assert!(folder.exists());
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn wup_compress_fails_on_a_truncated_nus_content_and_keeps_the_folder() {
        use crate::nintendo::wup::test_fixtures::WupTicketMode;

        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Short");
        wup_title_dir(&folder, WUP_TITLE_ID, WupTicketMode::Ticket);
        std::fs::OpenOptions::new()
            .write(true)
            .open(folder.join("00000001"))
            .unwrap()
            .set_len(16)
            .unwrap();
        let before = std::fs::read_dir(&folder).unwrap().count();

        let req = json!({
            "operation": "wup.compress",
            "input": folder,
            "options": { "delete_source": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
        assert!(res.message.contains("Short"), "{res:?}");
        assert!(
            res.message
                .contains("content 00000001 is 16 bytes but the TMD lists"),
            "{res:?}"
        );
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), before);
        assert!(!dir.path().join("Short.wua").exists());
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn wup_compress_with_delete_source_fails_on_a_corrupt_nus_content_and_keeps_the_folder() {
        use crate::nintendo::wup::test_fixtures::WupTicketMode;

        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Corrupt");
        wup_title_dir(&folder, WUP_TITLE_ID, WupTicketMode::Ticket);
        let content = folder.join("00000001");
        let mut bytes = std::fs::read(&content).unwrap();
        let half = bytes.len() / 2;
        bytes[half..].fill(0);
        std::fs::write(&content, bytes).unwrap();
        let before = std::fs::read_dir(&folder).unwrap().count();

        let req = json!({
            "operation": "wup.compress",
            "input": folder,
            "options": { "delete_source": true }
        });
        let res = run_json(&req.to_string(), CancelToken::new()).await;
        assert!(!res.ok, "{res:?}");
        assert!(res.message.contains("Corrupt"), "{res:?}");
        assert!(
            res.message
                .contains("content 00000001 does not match its TMD hash: the dump is corrupt"),
            "{res:?}"
        );
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), before);
        assert!(!dir.path().join("Corrupt.wua").exists());
    }
}
