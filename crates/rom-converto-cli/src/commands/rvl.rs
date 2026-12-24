use crate::commands::info_command::InfoCommand;
use crate::commands::{BatchArgs, ConflictArgs, KeysArgs, OutputArgs, SourceArgs};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

use crate::commands::support::{
    ALL_IMAGE_EXTS, DispatchCtx, print_rvz_structure, require_dir, require_input,
    resolve_migrate_opts, save_rvl_image, verify_gate,
};
use crate::util::{ensure_input_exists, resolve_policy};
use crate::{batch, config, info_print};
use anyhow::Result;
use rom_converto_lib::keys::console::{Console, prepare};
use rom_converto_lib::nintendo::disc::convert::DiscFormat;
use rom_converto_lib::nintendo::disc::legacy::ALL_MIGRATE_FORMATS;
use rom_converto_lib::nintendo::disc::rvz::RvzCompressOptions;
use rom_converto_lib::nintendo::rvl::verify::{RvlVerifyOptions, verify_rvl};
use rom_converto_lib::runner::models::RunOptions;
use rom_converto_lib::util::{CancelToken, oversized_rvz_chunk};

/// Commands specific to RVL (Wii) disc images
#[derive(Subcommand, Debug, Eq, PartialEq)]
pub enum RvlCommands {
    Compress(CompressDiscCommand),
    CdnToWad(CdnToWadCommand),
    Convert(ConvertDiscCommand),
    Migrate(MigrateDiscCommand),
    Decompress(DecompressDiscCommand),
    Verify(VerifyDiscCommand),
    Info(InfoCommand),
}

/// Migrate a legacy Wii disc image (WIA, GCZ, or NKit) to RVZ
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Migrate a legacy Wii disc image (WIA, GCZ, or NKit) to RVZ\n\n\
Supported input: .wia (all compression methods including bzip2/LZMA/LZMA2), .gcz, .nkit.iso, and \
.nkit.gcz, detected by content so renamed files work. The container is integrity-checked first \
(WIA SHA-1 chain, GCZ block checksums, NKit whole-file CRC32), then the original disc is \
reconstructed on the fly (Wii hash tree rebuild and re-encryption included) and compressed to RVZ.\n\n\
Output defaults to the input path with the extension replaced by .rvz.",
    after_long_help = "EXAMPLES:\n  Single file:     rom-converto rvl migrate game.wia\n  Explicit output: rom-converto rvl migrate game.gcz game.rvz\n  Whole directory: rom-converto rvl migrate -R ./roms\n"
)]
pub struct MigrateDiscCommand {
    /// Input disc image path (.wia, .gcz, .nkit.iso, .nkit.gcz), or a directory with --recursive
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output RVZ path, defaults to the input path with extension replaced by .rvz (ignored with --recursive)
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Output RVZ path, defaults to the input path with extension replaced by .rvz (ignored with --recursive)
    #[arg(
        short = 'o',
        long = "output",
        value_name = "OUTPUT",
        conflicts_with = "output"
    )]
    pub output_flag: Option<PathBuf>,

    #[command(flatten)]
    pub out: OutputArgs,

    /// Zstandard compression level (signed, negative levels allowed).
    /// Defaults to 22 (archive quality)
    #[arg(
        long,
        short = 'l',
        allow_hyphen_values = true,
        value_parser = clap::value_parser!(i32).range(-22..=22)
    )]
    pub level: Option<i32>,

    /// RVZ chunk size in bytes. Must be a power of two between 32 KiB
    /// and 2 MiB. Defaults to 128 KiB
    #[arg(long)]
    pub chunk_size: Option<u32>,

    /// Skip the pre-conversion integrity pass
    #[arg(long, default_value_t = false)]
    pub skip_verify: bool,

    /// Decode every WIA group during verification instead of only the
    /// SHA-1 header chain
    #[arg(long, default_value_t = false)]
    pub deep: bool,

    /// Overwrite the output file if it already exists
    #[arg(long, short = 'f', default_value_t = false)]
    pub force: bool,

    /// Migrate every WIA, GCZ and NKit image found in the INPUT directory (detected by content)
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    #[command(flatten)]
    pub keys: KeysArgs,
}

/// Verify a Wii disc image
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Verify a Wii disc image\n\n\
Fast mode (default) checks the RVZ container's stored SHA-1 hashes (file header, disc struct, partition table). It is a no-op for plain .iso / .wbfs input, which carries no container hashes.\n\n\
--full decrypts every partition cluster and recomputes the H0/H1/H2 hash tree, comparing it to the on-disc hash regions to detect tampering or bit rot. This decrypts and hashes the entire disc and can be slow.\n\n\
Legacy Wii containers (WIA, GCZ, NKit) are decoded on the fly and checked the same way.",
    after_long_help = "EXAMPLES:\n  Single file:     rom-converto rvl verify game.iso\n  Legacy input:    rom-converto rvl verify game.wia\n  Full check:      rom-converto rvl verify game.rvz --full\n  Whole directory: rom-converto rvl verify -R ./roms\n"
)]
pub struct VerifyDiscCommand {
    /// Input disc image path (.iso, .wbfs, .rvz, .wia, .gcz, .nkit.iso, .nkit.gcz), or a directory with --recursive
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Deep verification: recompute the Wii H0/H1/H2 partition hash tree
    #[arg(long, default_value_t = false)]
    pub full: bool,

    /// Verify every .iso, .wbfs and .rvz found in the INPUT directory and its subdirectories
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    /// Maximum directory depth when --recursive is set. 1 = top level only. Omit for unlimited
    #[arg(long = "max-depth", value_name = "N", requires = "recursive")]
    pub max_depth: Option<usize>,

    #[command(flatten)]
    pub keys: KeysArgs,
}

/// Compress a Wii disc image to RVZ
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Compress a Wii disc image to RVZ\n\n\
Supported input: .iso, or .wbfs (single file or split .wbf1.. parts), streamed directly.\nOutput defaults to the same path with the extension replaced by .rvz.",
    after_long_help = "EXAMPLES:\n  Single file:     rom-converto rvl compress game.iso\n  Explicit output: rom-converto rvl compress game.wbfs game.rvz\n  Whole directory: rom-converto rvl compress -R ./roms --output-dir ./rvz\n"
)]
pub struct CompressDiscCommand {
    /// Input disc image path (.iso or .wbfs), or a directory with --recursive
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output RVZ path, defaults to the input path with extension replaced by .rvz (ignored with --recursive)
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Output RVZ path, defaults to the input path with extension replaced by .rvz (ignored with --recursive)
    #[arg(
        short = 'o',
        long = "output",
        value_name = "OUTPUT",
        conflicts_with = "output"
    )]
    pub output_flag: Option<PathBuf>,

    #[command(flatten)]
    pub out: OutputArgs,

    /// Zstandard compression level (signed, negative levels allowed). Defaults to 22 (archive quality). Lower values trade ratio for speed; Dolphin's documented suggestion is 5
    #[arg(
        long,
        short = 'l',
        allow_hyphen_values = true,
        value_parser = clap::value_parser!(i32).range(-22..=22)
    )]
    pub level: Option<i32>,

    /// Chunk size in bytes. Must be a power of two between 32 KiB and 2 MiB. Defaults to 128 KiB (matches Dolphin's RVZ default)
    #[arg(long)]
    pub chunk_size: Option<u32>,

    #[command(flatten)]
    pub conflict: ConflictArgs,

    /// Compress every .iso and .wbfs found in the INPUT directory and its subdirectories
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    #[command(flatten)]
    pub batch: BatchArgs,

    #[command(flatten)]
    pub source: SourceArgs,

    #[command(flatten)]
    pub keys: KeysArgs,
}

/// Convert a Wii CDN title to an installable .wad
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Convert a Wii CDN title to an installable .wad\n\nThe input is a folder holding the title's TMD (tmd or tmd.<N>), an optional ticket (cetk or cetk.<N>) and its encrypted contents, or a zip, 7z, tar, or rar archive holding one such title. Every title needs the Wii common key, either embedded in the build or given with --keys. A title without a cetk gets a generated, fakesigned ticket.",
    after_long_help = "EXAMPLES:\n  Single folder:   rom-converto rvl cdn-to-wad ./cdn-content\n  Explicit output: rom-converto rvl cdn-to-wad ./cdn-content game.wad\n  Archive:         rom-converto rvl cdn-to-wad ./game.zip\n  Whole folder:    rom-converto rvl cdn-to-wad -R ./cdn-dumps --output-dir ./wad\n"
)]
pub struct CdnToWadCommand {
    /// Path to the CDN title folder, or a zip, 7z, tar, or rar archive holding one CDN title
    #[arg(value_name = "CDN_DIR")]
    pub cdn_dir: PathBuf,

    /// Output .wad file path, defaults to the folder or archive name with .wad extension
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Output .wad file path, defaults to the folder or archive name with .wad extension
    #[arg(
        short = 'o',
        long = "output",
        value_name = "OUTPUT",
        conflicts_with = "output"
    )]
    pub output_flag: Option<PathBuf>,

    /// Write output into this directory using the derived filename. Created if missing. Works with --recursive
    #[arg(long = "output-dir", value_name = "DIR", conflicts_with_all = ["output", "output_flag"])]
    pub output_dir: Option<PathBuf>,

    #[arg(
        long = "output-template", value_name = "TEMPLATE", conflicts_with_all = ["output", "output_flag"],
        help = output_template_help!(joined)
    )]
    pub output_template: Option<String>,

    /// Clean up after conversion by removing the original CDN files. A folder or archive is removed only when it holds nothing but the title; a multi-volume rar set is always kept
    #[arg(long, short = 'C', default_value = "false")]
    pub cleanup: bool,

    /// Convert each title folder and each CDN title archive (zip, 7z, tar, rar) directly inside CDN_DIR to its own .wad file
    #[arg(long, short = 'R', default_value = "false")]
    pub recursive: bool,

    #[command(flatten)]
    pub conflict: ConflictArgs,

    #[command(flatten)]
    pub keys: KeysArgs,
}

/// Convert a Wii disc image to ISO, WBFS, GCZ, WIA, or RVZ
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Convert a Wii disc image to ISO, WBFS, GCZ, WIA, or RVZ\n\nSupported input: .iso, .wbfs, .rvz, .gcz, .wia, .nkit.iso, and .nkit.gcz. Output defaults to the input path with the target extension; the .nkit suffix is removed. The default target is ISO. Plain inputs already in the target format are skipped unless an output path, an encoding option, or --remove-partitions is given.",
    after_long_help = "EXAMPLES:\n  Restore ISO:     rom-converto rvl convert game.wia\n  Write WBFS:      rom-converto rvl convert game.rvz --format wbfs\n  Compress WIA:    rom-converto rvl convert game.iso --format wia --compression lzma2\n  Drop the update: rom-converto rvl convert game.iso --format rvz --remove-partitions update\n  Whole directory: rom-converto rvl convert -R ./roms --format rvz --output-dir ./rvz\n"
)]
pub struct ConvertDiscCommand {
    /// Input disc image path, or a directory with --recursive
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output path (ignored with --recursive)
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Output path (ignored with --recursive)
    #[arg(
        short = 'o',
        long = "output",
        value_name = "OUTPUT",
        conflicts_with = "output"
    )]
    pub output_flag: Option<PathBuf>,

    /// Target format (defaults to iso)
    #[arg(long, value_parser = ["iso", "wbfs", "gcz", "wia", "rvz"])]
    pub format: Option<String>,

    /// RVZ Zstandard level (-22 through 22, default 22), or WIA level (default 6)
    #[arg(long, short = 'l', allow_hyphen_values = true)]
    pub level: Option<i32>,

    /// RVZ chunk size in bytes, power of two between 32 KiB and 2 MiB (defaults to 128 KiB)
    #[arg(long)]
    pub chunk_size: Option<u32>,

    /// GCZ block size in bytes, power of two between 32 KiB and 2 MiB (defaults to 128 KiB)
    #[arg(long)]
    pub block_size: Option<u32>,

    /// WIA codec (defaults to lzma2); WIA always uses 2 MiB chunks
    #[arg(long, value_parser = ["none", "bzip2", "lzma", "lzma2"])]
    pub compression: Option<String>,

    /// Skip the integrity pass on GCZ, WIA, and NKit inputs
    #[arg(long)]
    pub skip_verify: bool,

    /// Leave out the system update partition, the channel partition, or both (update,channel). Game data stays where it is and custom partitions are kept. This cannot be undone, and the output does not match Redump. ISO output stays full size
    #[arg(long, value_name = "PARTITIONS", value_delimiter = ',', value_parser = ["update", "channel"])]
    pub remove_partitions: Option<Vec<String>>,

    #[command(flatten)]
    pub out: OutputArgs,

    #[command(flatten)]
    pub conflict: ConflictArgs,

    /// Convert every .iso, .wbfs, .rvz, .gcz and .wia found in the INPUT directory and its subdirectories
    #[arg(long, short = 'R')]
    pub recursive: bool,

    #[command(flatten)]
    pub batch: BatchArgs,

    #[command(flatten)]
    pub keys: KeysArgs,
}

/// Decompress a Wii disc image to ISO or WBFS
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Decompress an RVZ, GCZ, WIA, WBFS, or NKit Wii disc image to ISO or WBFS\n\nA .wbfs output path writes a scrubbed WBFS container; otherwise output is a raw ISO. Defaults to .iso, removing the .nkit suffix.",
    after_long_help = "EXAMPLES:\n  Single file:     rom-converto rvl decompress game.rvz\n  Explicit output: rom-converto rvl decompress game.rvz game.wbfs\n  Whole directory: rom-converto rvl decompress -R ./rvz --output-dir ./roms\n"
)]
pub struct DecompressDiscCommand {
    /// Input disc image path (.rvz, .gcz, .wia, .wbfs, .nkit.iso, .nkit.gcz), or a directory with --recursive
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output path. A .wbfs extension writes a WBFS container; otherwise a raw .iso (ignored with --recursive)
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Output path. A .wbfs extension writes a WBFS container; otherwise a raw .iso (ignored with --recursive)
    #[arg(
        short = 'o',
        long = "output",
        value_name = "OUTPUT",
        conflicts_with = "output"
    )]
    pub output_flag: Option<PathBuf>,

    #[command(flatten)]
    pub out: OutputArgs,

    /// Skip the integrity pass on GCZ, WIA, and NKit inputs
    #[arg(long)]
    pub skip_verify: bool,

    #[command(flatten)]
    pub conflict: ConflictArgs,

    /// Decompress every .rvz, .gcz, .wia and .wbfs found in the INPUT directory and its subdirectories
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    #[command(flatten)]
    pub batch: BatchArgs,

    #[command(flatten)]
    pub source: SourceArgs,

    #[command(flatten)]
    pub keys: KeysArgs,
}

/// Runs one `rvl` subcommand.
pub async fn run(command: RvlCommands, ctx: DispatchCtx<'_>) -> Result<()> {
    let DispatchCtx {
        progress,
        total_progress,
        effective,
        dry_run,
        skip_space_check,
        cancel,
        cache,
        config,
        preset,
        ..
    } = ctx;
    let run = batch::BatchRun {
        progress: &progress,
        total_progress: &total_progress,
        cache,
        cancel: &cancel,
        config,
        preset,
        dry_run,
    };
    match command {
        RvlCommands::CdnToWad(cmd) => {
            let eff = &effective.rvl;
            require_input(&cmd.cdn_dir, cmd.recursive)?;
            let mut options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir: cmd.output_dir,
                output_template: cmd.output_template,
                max_depth: None,
                report: None,
                policy: resolve_policy(
                    cmd.conflict.on_conflict,
                    cmd.conflict.force,
                    config::policy_fallback(&eff.on_conflict)?,
                ),
                skip_space_check,
            });
            options.cleanup = Some(cmd.cleanup);
            options.keys = cmd.keys.keys;
            batch::run(
                &run,
                "rvl.cdn_to_wad",
                cmd.cdn_dir,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
        }
        RvlCommands::Convert(cmd) => {
            let eff = &effective.rvl;
            require_input(&cmd.input, cmd.recursive)?;
            let output = cmd.output_flag.or(cmd.output);
            let format = cmd
                .format
                .as_deref()
                .and_then(|format| format.parse().ok())
                .or_else(|| output.as_deref().and_then(DiscFormat::from_extension))
                .unwrap_or(DiscFormat::Iso);
            let mut options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir: cmd.out.output_dir.or_else(|| eff.output_dir.clone()),
                output_template: cmd.out.output_template,
                max_depth: cmd.batch.max_depth,
                report: cmd.batch.report.or_else(|| eff.report.clone()),
                policy: resolve_policy(
                    cmd.conflict.on_conflict,
                    cmd.conflict.force,
                    config::policy_fallback(&eff.on_conflict)?,
                ),
                skip_space_check,
            });
            options.format = cmd.format;
            options.level = if format == DiscFormat::Rvz {
                cmd.level.or(eff.level)
            } else {
                cmd.level
            };
            options.chunk_size = cmd.chunk_size.or(eff.chunk_size);
            options.block_size = cmd.block_size;
            options.compression = cmd.compression;
            options.skip_verify = Some(cmd.skip_verify);
            options.remove_partitions = cmd.remove_partitions;
            if format == DiscFormat::Rvz
                && let Some(msg) = oversized_rvz_chunk(
                    options
                        .chunk_size
                        .unwrap_or(RvzCompressOptions::default().chunk_size),
                )
            {
                log::warn!("{msg}");
            }
            options.keys = cmd.keys.keys;
            batch::run(&run, "rvl.convert", cmd.input, output, options).await?;
        }
        RvlCommands::Compress(cmd) => {
            let eff = &effective.rvl;
            require_input(&cmd.input, cmd.recursive)?;
            let level = cmd
                .level
                .or(eff.level)
                .unwrap_or(RvzCompressOptions::default().compression_level);
            let chunk_size = cmd
                .chunk_size
                .or(eff.chunk_size)
                .unwrap_or(RvzCompressOptions::default().chunk_size);
            if let Some(msg) = oversized_rvz_chunk(chunk_size) {
                log::warn!("{msg}");
            }
            let mut options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir: cmd.out.output_dir.or_else(|| eff.output_dir.clone()),
                output_template: cmd.out.output_template,
                max_depth: cmd.batch.max_depth,
                report: cmd.batch.report.or_else(|| eff.report.clone()),
                policy: resolve_policy(
                    cmd.conflict.on_conflict,
                    cmd.conflict.force,
                    config::policy_fallback(&eff.on_conflict)?,
                ),
                skip_space_check,
            });
            options.level = Some(level);
            options.chunk_size = Some(chunk_size);
            cmd.source.apply(&mut options);
            options.keys = cmd.keys.keys;
            batch::run(
                &run,
                "rvl.compress",
                cmd.input,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
        }
        RvlCommands::Migrate(cmd) => {
            let opts = resolve_migrate_opts(cmd.level, cmd.chunk_size, &effective.rvl);
            if let Some(msg) = oversized_rvz_chunk(opts.chunk_size) {
                log::warn!("{msg}");
            }
            require_input(&cmd.input, cmd.recursive)?;
            let mut options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir: cmd.out.output_dir,
                output_template: cmd.out.output_template,
                max_depth: None,
                report: None,
                policy: resolve_policy(
                    None,
                    cmd.force,
                    rom_converto_lib::util::ConflictPolicy::Error,
                ),
                skip_space_check,
            });
            options.level = Some(opts.compression_level);
            options.chunk_size = Some(opts.chunk_size);
            options.skip_verify = Some(cmd.skip_verify);
            options.deep = Some(cmd.deep);
            options.keys = cmd.keys.keys;
            batch::run(
                &run,
                "rvl.migrate",
                cmd.input,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
        }
        RvlCommands::Decompress(cmd) => {
            let eff = &effective.rvl;
            require_input(&cmd.input, cmd.recursive)?;
            let mut options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir: cmd.out.output_dir.or_else(|| eff.output_dir.clone()),
                output_template: cmd.out.output_template,
                max_depth: cmd.batch.max_depth,
                report: cmd.batch.report.or_else(|| eff.report.clone()),
                policy: resolve_policy(
                    cmd.conflict.on_conflict,
                    cmd.conflict.force,
                    config::policy_fallback(&eff.on_conflict)?,
                ),
                skip_space_check,
            });
            options.skip_verify = Some(cmd.skip_verify);
            cmd.source.apply(&mut options);
            options.keys = cmd.keys.keys;
            batch::run(
                &run,
                "rvl.decompress",
                cmd.input,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
        }
        RvlCommands::Verify(cmd) => {
            if cmd.recursive {
                require_dir(&cmd.input)?;
                batch::rvl_verify(
                    &progress,
                    &total_progress,
                    &cmd.input,
                    cmd.keys.keys.as_deref(),
                    cmd.full,
                    cmd.max_depth,
                    &cancel,
                )
                .await?
            } else {
                ensure_input_exists(&cmd.input)?;
                prepare(
                    cmd.keys.keys.as_deref(),
                    Some(&cmd.input),
                    Some(Console::Wii),
                )?;
                let resolved = rom_converto_lib::util::resolve_input(
                    &cmd.input,
                    &["iso", "wbfs", "gcz", "wia", "rvz"],
                    &cancel,
                )?;
                let input = resolved.path();
                verify_gate(input, ALL_MIGRATE_FORMATS)?;
                let opts = RvlVerifyOptions { full: cmd.full };
                let result = verify_rvl(input, &opts, &progress, &CancelToken::new())?;
                if !result.game_id.is_empty() {
                    log::info!("Game ID: {}", result.game_id);
                }
                if let Some(note) = &result.rvz_note {
                    log::warn!("RVZ: {note}");
                }
                print_rvz_structure(result.rvz_structure.as_ref());
                if result.rvz_structure.is_none() && result.rvz_note.is_none() && !cmd.full {
                    log::info!(
                        "No RVZ container hashes to check; pass --full to verify the partition hash tree"
                    );
                }
                for p in &result.partitions {
                    log::info!(
                        "  Partition @0x{:X} ({}): {} ({} clusters, {} mismatched)",
                        p.offset,
                        p.kind,
                        if p.ok { "OK" } else { "FAIL" },
                        p.clusters_checked,
                        p.mismatched_clusters
                    );
                    if p.scrubbed_clusters > 0 {
                        log::info!(
                            "    {} scrubbed clusters skipped (zero-filled by the dump tool)",
                            p.scrubbed_clusters
                        );
                    }
                    if let Some(note) = &p.note {
                        log::info!("    {note}");
                    }
                    if !p.sample_bad_clusters.is_empty() {
                        log::info!("    bad clusters: {:?}", p.sample_bad_clusters);
                    }
                }
                log::info!("Overall: {}", if result.ok { "OK" } else { "FAIL" });
                if !result.ok {
                    anyhow::bail!("verification failed");
                }
            }
        }
        RvlCommands::Info(cmd) => {
            let input = cmd.prepared_input(Some(Console::Wii))?;
            let resolved = rom_converto_lib::util::resolve_input(input, ALL_IMAGE_EXTS, &cancel)?;
            let info = rom_converto_lib::nintendo::rvl::info::read_info(resolved.path())?;
            if let Some(dir) = &cmd.save_icon {
                save_rvl_image(&info, dir)?;
            }
            info_print::print(&rom_converto_lib::info::InfoResult::Rvl(info), cmd.json)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::commands::ConflictPolicyArg;

    #[derive(Parser, Debug)]
    struct Harness {
        #[command(subcommand)]
        cmd: RvlCommands,
    }

    #[test]
    fn parses_compress_recursive() {
        let h = Harness::parse_from(["bin", "compress", "roms", "-R"]);
        let RvlCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert!(c.recursive);
        assert_eq!(c.output, None);
    }

    #[test]
    fn parses_convert_remove_partitions() {
        let args = ["bin", "convert", "game.iso", "--remove-partitions"];
        let h = Harness::parse_from(args.into_iter().chain(["update,channel"]));
        let RvlCommands::Convert(c) = h.cmd else {
            panic!("expected Convert");
        };
        assert_eq!(
            c.remove_partitions,
            Some(vec!["update".to_string(), "channel".to_string()])
        );
        assert!(Harness::try_parse_from(args.into_iter().chain(["update,game"])).is_err());
    }

    #[test]
    fn parses_verify_recursive() {
        let h = Harness::parse_from(["bin", "verify", "roms", "-R"]);
        let RvlCommands::Verify(c) = h.cmd else {
            panic!("expected Verify");
        };
        assert!(c.recursive);
    }

    #[test]
    fn parses_migrate_force_and_output_flag() {
        let h = Harness::parse_from(["bin", "migrate", "game.wia", "-o", "out.rvz", "-f"]);
        let RvlCommands::Migrate(c) = h.cmd else {
            panic!("expected Migrate");
        };
        assert!(c.force);
        assert_eq!(c.output, None);
        assert_eq!(c.output_flag, Some(PathBuf::from("out.rvz")));
    }

    #[test]
    fn migrate_output_flag_conflicts_with_positional() {
        let result =
            Harness::try_parse_from(["bin", "migrate", "game.wia", "pos.rvz", "-o", "flag.rvz"]);
        assert!(result.is_err());
    }

    #[test]
    fn compress_and_migrate_accept_levels_in_range() {
        let cases: [(&[&str], i32); 5] = [
            (&["-l", "-5"], -5),
            (&["--level", "-5"], -5),
            (&["-l=-5"], -5),
            (&["-l=-22"], -22),
            (&["-l", "22"], 22),
        ];
        for (level, expected) in cases {
            let h = Harness::parse_from([&["bin", "compress", "game.iso"][..], level].concat());
            let RvlCommands::Compress(c) = h.cmd else {
                panic!("expected Compress");
            };
            assert_eq!(c.level, Some(expected));
            let h = Harness::parse_from([&["bin", "migrate", "game.wia"][..], level].concat());
            let RvlCommands::Migrate(c) = h.cmd else {
                panic!("expected Migrate");
            };
            assert_eq!(c.level, Some(expected));
        }
    }

    #[test]
    fn compress_and_migrate_reject_level_out_of_range() {
        for sub in ["compress", "migrate"] {
            for level in ["-23", "23"] {
                let err =
                    Harness::try_parse_from(["bin", sub, "game.iso", "-l", level]).unwrap_err();
                assert_eq!(err.kind(), clap::error::ErrorKind::ValueValidation);
            }
        }
    }

    #[test]
    fn parses_migrate_deep() {
        let h = Harness::parse_from(["bin", "migrate", "game.wia", "--deep"]);
        let RvlCommands::Migrate(c) = h.cmd else {
            panic!("expected Migrate");
        };
        assert!(c.deep);
    }

    #[test]
    fn parses_compress_output_dir() {
        let h = Harness::parse_from(["bin", "compress", "game.iso", "--output-dir", "out"]);
        let RvlCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert_eq!(c.out.output_dir, Some(PathBuf::from("out")));
        assert_eq!(c.output, None);
    }

    #[test]
    fn parses_compress_report_flag() {
        let h = Harness::parse_from(["bin", "compress", "game.iso", "--report", "out.csv"]);
        let RvlCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert_eq!(c.batch.report, Some(PathBuf::from("out.csv")));
    }

    #[test]
    fn parses_decompress_report_flag() {
        let h = Harness::parse_from(["bin", "decompress", "game.rvz", "--report", "out.json"]);
        let RvlCommands::Decompress(c) = h.cmd else {
            panic!("expected Decompress");
        };
        assert_eq!(c.batch.report, Some(PathBuf::from("out.json")));
    }

    #[test]
    fn on_conflict_absent_is_none() {
        let h = Harness::parse_from(["bin", "compress", "game.iso"]);
        let RvlCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert!(c.conflict.on_conflict.is_none());
    }

    #[test]
    fn parses_cdn_to_wad_recursive_on_conflict() {
        let h = Harness::parse_from(["bin", "cdn-to-wad", "-R", "./cdn", "--on-conflict", "skip"]);
        let RvlCommands::CdnToWad(c) = h.cmd else {
            panic!("expected CdnToWad");
        };
        assert_eq!(c.cdn_dir, PathBuf::from("./cdn"));
        assert!(c.recursive);
        assert!(!c.cleanup);
        assert_eq!(c.conflict.on_conflict, Some(ConflictPolicyArg::Skip));
    }

    #[test]
    fn parses_cdn_to_wad_cleanup_and_output_dir() {
        let h = Harness::parse_from(["bin", "cdn-to-wad", "-C", "--output-dir", "out", "game.zip"]);
        let RvlCommands::CdnToWad(c) = h.cmd else {
            panic!("expected CdnToWad");
        };
        assert!(c.cleanup);
        assert!(!c.recursive);
        assert_eq!(c.output_dir, Some(PathBuf::from("out")));
    }

    #[test]
    fn cdn_to_wad_force_conflicts_with_on_conflict() {
        let h = Harness::parse_from(["bin", "cdn-to-wad", "game.zip", "-f"]);
        let RvlCommands::CdnToWad(c) = h.cmd else {
            panic!("expected CdnToWad");
        };
        assert!(c.conflict.force);

        let result = Harness::try_parse_from([
            "bin",
            "cdn-to-wad",
            "game.zip",
            "-f",
            "--on-conflict",
            "skip",
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn parses_cdn_to_wad_keys() {
        let h = Harness::parse_from(["bin", "cdn-to-wad", "game.zip", "--keys", "wii.keys"]);
        let RvlCommands::CdnToWad(c) = h.cmd else {
            panic!("expected CdnToWad");
        };
        assert_eq!(c.keys.keys, Some(PathBuf::from("wii.keys")));
    }
}
