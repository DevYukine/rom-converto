use crate::commands::info_command::InfoCommand;
use crate::commands::{BatchArgs, ConflictArgs, OutputArgs, SourceArgs};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

use crate::commands::support::{DispatchCtx, require_input, save_ps3_icon};
use crate::util::{ensure_input_exists, file_len, ok_str, resolve_policy};
use crate::{batch, info_print};
use anyhow::{Context, Result};
use rom_converto_lib::info::{InfoOutput, InfoResult};
use rom_converto_lib::runner::models::RunOptions;
use rom_converto_lib::sony::ps3::{
    Ps3KeySource, ps3_info_key, read_folder_info, read_ps3_info, verify_zar,
};
use rom_converto_lib::util::ConflictPolicy;
use rom_converto_lib::util::fs::has_ext;

/// Commands for PlayStation 3 disc images and disc folders
#[derive(Subcommand, Debug, Eq, PartialEq)]
pub enum Ps3Commands {
    Decrypt(DecryptPs3Command),
    Info(InfoCommand),
    Compress(CompressPs3Command),
    Extract(ExtractPs3Command),
    Verify(VerifyPs3Command),
}

/// Decrypt a PS3 ISO into a plain ISO
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Decrypt a PS3 ISO into a plain ISO\n\nThe disc alternates plain and encrypted sector regions; encrypted regions are AES-128-CBC decrypted with the per-disc data key. Output covers the region-table's sector span; trailing padding past it is not copied.\n\nThe data key comes from --key alone when given. Otherwise rom-converto tries <input>.dkey and <input>.key, then ps3_disc.keys in the input folder, the executable folder, the current folder and the config folder, then the built-in database by the disc's title ID, and uses the first key that decrypts the disc. See docs/keys.md.",
    after_long_help = "EXAMPLES:\n  Single file:     rom-converto ps3 decrypt game.iso\n  Explicit key:    rom-converto ps3 decrypt --key game.dkey game.iso game.dec.iso\n  Whole folder:    rom-converto ps3 decrypt -R ./roms --output-dir ./decrypted\n  Key list:        rom-converto ps3 decrypt -R ./roms --key ps3_disc.keys\n"
)]
pub struct DecryptPs3Command {
    /// Input encrypted PS3 ISO path, or a directory with --recursive
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output ISO path, defaults to the input with `.decrypted` inserted before the extension
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Alias for the positional OUTPUT argument
    #[arg(
        short = 'o',
        long = "output",
        value_name = "OUTPUT",
        conflicts_with = "output"
    )]
    pub output_flag: Option<PathBuf>,

    #[command(flatten)]
    pub out: OutputArgs,

    /// Disc key file: a .dkey, a raw 16-byte .key, or a disc key list such as ps3_disc.keys.
    /// Only this file is used, and each disc takes the key from it that decrypts the disc, so
    /// one list serves a whole --recursive batch. Optional: when omitted, the key is searched
    /// beside the input, in ps3_disc.keys files and in the built-in database
    #[arg(long = "key", value_name = "FILE")]
    pub key: Option<PathBuf>,

    #[command(flatten)]
    pub conflict: ConflictArgs,

    /// Decrypt every .iso found in the INPUT directory and its subdirectories
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    #[command(flatten)]
    pub batch: BatchArgs,

    /// Skip the encryption and key verification probe (use if a correct key is rejected). Only
    /// keys meant for this disc are used then: a key file with one key that is passed with --key
    /// or named after the disc, a list entry labeled with the disc's title ID or file name, or
    /// the built-in entry. Not allowed together with --delete-source, or with --recursive and
    /// --key
    #[arg(long = "skip-probe", default_value_t = false)]
    pub skip_probe: bool,

    #[command(flatten)]
    pub source: SourceArgs,
}

/// Pack a PS3 disc folder into a ZArchive
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Pack a PS3 disc folder into a ZArchive\n\n\
Packs the unpacked, decrypted files of a PS3 disc into one .zar. No RPCS3 release opens a .zar \
yet, so keep the folder. ps3 extract writes it back. The folder is packed as it is, and needs \
PS3_DISC.SFB and PS3_GAME/PARAM.SFO inside. \
A disc image is not taken: chd compress packs an ISO into a CHD, which RPCS3 0.0.44-20801 and \
newer opens.\n\n\
Output defaults to the folder's name with .zar appended.",
    after_long_help = "EXAMPLES:\n  rom-converto ps3 compress ./BLES00000\n  \
rom-converto ps3 compress ./BLES00000 game.zar\n  \
rom-converto ps3 compress -R ./games --output-dir ./zar\n"
)]
pub struct CompressPs3Command {
    /// Input disc folder, the one that holds PS3_DISC.SFB and PS3_GAME, or a folder of them with --recursive
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output archive path, defaults to the folder's name with .zar appended
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Alias for the positional OUTPUT argument
    #[arg(
        short = 'o',
        long = "output",
        value_name = "OUTPUT",
        conflicts_with = "output"
    )]
    pub output_flag: Option<PathBuf>,

    #[command(flatten)]
    pub out: OutputArgs,

    #[command(flatten)]
    pub conflict: ConflictArgs,

    /// Pack every disc folder found in the INPUT directory and its subdirectories
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    #[command(flatten)]
    pub batch: BatchArgs,

    #[command(flatten)]
    pub source: SourceArgs,
}

/// Extract a PS3 ZArchive back into a disc folder
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Extract a PS3 ZArchive back into a disc folder\n\nWrites every file and folder in the archive into OUTPUT_DIR.",
    after_long_help = "EXAMPLES:\n  rom-converto ps3 extract game.zar ./game\n"
)]
pub struct ExtractPs3Command {
    /// Input ZArchive path (.zar)
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Directory to extract into, created if missing
    #[arg(value_name = "OUTPUT_DIR", required_unless_present = "output_template")]
    pub output_dir: Option<PathBuf>,

    #[arg(
        long = "output-template", value_name = "TEMPLATE", conflicts_with = "output_dir",
        help = output_template_help!(folder)
    )]
    pub output_template: Option<String>,

    /// Folder the --output-template result goes in. Defaults to the current directory.
    #[arg(
        long = "output-dir",
        value_name = "DIR",
        requires = "output_template",
        conflicts_with = "output_dir"
    )]
    pub output_dir_flag: Option<PathBuf>,
}

/// Verify a PS3 ZArchive
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Verify a PS3 ZArchive\n\nRe-hashes the archive's stored digest and decodes every block to prove the compressed data is intact.",
    after_long_help = "EXAMPLES:\n  rom-converto ps3 verify game.zar\n"
)]
pub struct VerifyPs3Command {
    /// Input ZArchive path (.zar)
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,
}

/// `ps3 info --json`: the object `info --json` prints, plus whether the disc
/// key resolved.
#[derive(serde::Serialize)]
struct Ps3InfoJson {
    #[serde(flatten)]
    info: InfoOutput,
    data_key: DataKeyStatus,
}

#[derive(serde::Serialize)]
struct DataKeyStatus {
    resolved: bool,
    error: Option<String>,
}

/// Runs one `ps3` subcommand.
pub async fn run(command: Ps3Commands, ctx: DispatchCtx<'_>) -> Result<()> {
    let DispatchCtx {
        progress,
        total_progress,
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
        Ps3Commands::Decrypt(cmd) => {
            if cmd.skip_probe && cmd.recursive && cmd.key.is_some() {
                anyhow::bail!(
                    "--skip-probe cannot be combined with --recursive and --key: without the probe every disc needs its own key, so put a <disc>.dkey beside each ISO or label its entry in ps3_disc.keys"
                );
            }
            require_input(&cmd.input, cmd.recursive)?;
            let mut options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir: cmd.out.output_dir,
                output_template: cmd.out.output_template,
                max_depth: cmd.batch.max_depth,
                report: cmd.batch.report,
                policy: resolve_policy(
                    cmd.conflict.on_conflict,
                    cmd.conflict.force,
                    ConflictPolicy::Error,
                ),
                skip_space_check,
            });
            options.key = cmd.key;
            options.skip_probe = Some(cmd.skip_probe);
            cmd.source.apply(&mut options);
            batch::run(
                &run,
                "ps3.decrypt",
                cmd.input,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
        }
        Ps3Commands::Compress(cmd) => {
            require_input(&cmd.input, cmd.recursive)?;
            let mut options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir: cmd.out.output_dir,
                output_template: cmd.out.output_template,
                max_depth: cmd.batch.max_depth,
                report: cmd.batch.report,
                policy: resolve_policy(
                    cmd.conflict.on_conflict,
                    cmd.conflict.force,
                    ConflictPolicy::Error,
                ),
                skip_space_check,
            });
            cmd.source.apply(&mut options);
            batch::run(
                &run,
                "ps3.compress",
                cmd.input,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
        }
        Ps3Commands::Extract(cmd) => {
            ensure_input_exists(&cmd.input)?;
            let options = RunOptions::from(batch::Common {
                recursive: false,
                output_dir: cmd.output_dir_flag,
                output_template: cmd.output_template,
                max_depth: None,
                report: None,
                policy: ConflictPolicy::Error,
                skip_space_check,
            });
            batch::run(&run, "ps3.extract", cmd.input, cmd.output_dir, options).await?;
        }
        Ps3Commands::Verify(cmd) => {
            ensure_input_exists(&cmd.input)?;
            let resolved = rom_converto_lib::util::resolve_input(&cmd.input, &["zar"], &cancel)?;
            let result = verify_zar(resolved.path(), &progress, cancel.clone()).await?;
            log::info!("Blocks: {}", result.blocks);
            log::info!("Logical bytes: {}", result.logical_bytes);
            log::info!("Hash: {}", ok_str(result.hash_ok));
            if !result.ok() {
                anyhow::bail!("verification failed");
            }
        }
        Ps3Commands::Info(mut cmd) => {
            cmd.reroute_disc_key();
            let input = cmd.prepared_input(None)?;
            let resolved = rom_converto_lib::util::resolve_input(input, &["iso", "zar"], &cancel)?;
            // Neither has sectors or a disc key to report on.
            if resolved.path().is_dir() || has_ext(resolved.path(), "zar") {
                let info = read_folder_info(resolved.path())?;
                if let Some(dir) = &cmd.save_icon {
                    save_ps3_icon(&info, dir)?;
                }
                return info_print::print(&InfoResult::Ps3(info), cmd.json);
            }
            let key_source = Ps3KeySource::new(input, resolved.path(), cmd.key.clone());
            let input = resolved.path();
            let info = read_ps3_info(input, &key_source);
            let key = ps3_info_key(input, &key_source);
            if let Some(dir) = &cmd.save_icon {
                match &info {
                    Ok(i) => save_ps3_icon(i, dir)?,
                    Err(e) => {
                        anyhow::bail!("failed to read PS3 metadata for --save-icon: {e}")
                    }
                }
            }
            if cmd.json {
                let error = key.err().map(|e| e.to_string());
                let output = Ps3InfoJson {
                    info: InfoResult::Ps3(info.context("ps3 info")?).into(),
                    data_key: DataKeyStatus {
                        resolved: error.is_none(),
                        error,
                    },
                };
                println!("{}", serde_json::to_string_pretty(&output)?);
            } else {
                let size = file_len(input);
                let meta = info.as_ref().ok();
                let mut table = info_print::KeyValueTable::new();
                table.push("Path", input.display().to_string());
                if let Some(i) = meta {
                    if let Some(v) = &i.title {
                        table.push("Title", v.clone());
                    }
                    if let Some(v) = &i.title_id {
                        table.push("Title ID", v.clone());
                    }
                    if let Some(v) = &i.region {
                        table.push("Region", v.clone());
                    }
                    if let Some(v) = &i.version {
                        table.push("Version", v.clone());
                    }
                    if let Some(v) = &i.app_ver {
                        table.push("App version", v.clone());
                    }
                }
                table.push("Size", rom_converto_lib::util::format_bytes(size));
                table.push(
                    "Data key",
                    match &key {
                        Ok(_) => "resolved".to_string(),
                        Err(e) => format!("not resolved ({e})"),
                    },
                );
                match &info {
                    Ok(i) => {
                        table.push("Regions", format!("{}", i.region_count));
                        table.push("Total sectors", format!("{}", i.total_sectors));
                        table.push("Encrypted sectors", format!("{}", i.encrypted_sectors));
                    }
                    Err(e) => {
                        table.push("Regions", format!("unavailable ({e})"));
                    }
                }
                if let Some(i) = meta {
                    if let Some(v) = &i.resolution {
                        table.push("Resolution", v.clone());
                    }
                    if let Some(v) = &i.sound_format {
                        table.push("Sound format", v.clone());
                    }
                    if let Some(v) = &i.firmware {
                        table.push("Firmware", v.clone());
                    }
                    if let Some(p) = i.parental_level {
                        table.push("Parental level", format!("{}", p));
                    }
                }
                print!("{}", table.render());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Parser, Debug)]
    struct Harness {
        #[command(subcommand)]
        cmd: Ps3Commands,
    }

    #[test]
    fn parses_decrypt_with_key() {
        let h = Harness::parse_from(["bin", "decrypt", "game.iso", "--key", "k.dkey"]);
        let Ps3Commands::Decrypt(c) = h.cmd else {
            panic!("expected Decrypt");
        };
        assert_eq!(c.input, PathBuf::from("game.iso"));
        assert_eq!(c.key, Some(PathBuf::from("k.dkey")));
        assert_eq!(c.output, None);
    }

    #[test]
    fn parses_compress_with_an_output_and_as_a_recursive_run() {
        let h = Harness::parse_from(["bin", "compress", "BLES00000", "-o", "out.zar", "-f"]);
        let Ps3Commands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert_eq!(c.input, PathBuf::from("BLES00000"));
        assert_eq!(c.output_flag, Some(PathBuf::from("out.zar")));
        assert!(c.conflict.force && !c.recursive);

        let h = Harness::parse_from(["bin", "compress", "games", "-R", "--max-depth", "2"]);
        let Ps3Commands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert!(c.recursive);
        assert_eq!(c.batch.max_depth, Some(2));
        assert!(Harness::try_parse_from(["bin", "compress", "games", "--max-depth", "2"]).is_err());
    }

    #[test]
    fn extract_takes_an_output_folder_or_a_template() {
        let h = Harness::parse_from(["bin", "extract", "game.zar", "out"]);
        let Ps3Commands::Extract(c) = h.cmd else {
            panic!("expected Extract");
        };
        assert_eq!(c.output_dir, Some(PathBuf::from("out")));
        let template = ["bin", "extract", "game.zar", "--output-template", "{title}"];
        assert!(Harness::try_parse_from(template).is_ok());
        assert!(Harness::try_parse_from(["bin", "extract", "game.zar"]).is_err());
    }

    #[test]
    fn parses_decrypt_force() {
        let h = Harness::parse_from(["bin", "decrypt", "game.iso", "-f"]);
        let Ps3Commands::Decrypt(c) = h.cmd else {
            panic!("expected Decrypt");
        };
        assert!(c.conflict.force);
        assert!(c.conflict.on_conflict.is_none());
    }

    #[test]
    fn parses_decrypt_skip_probe() {
        let h = Harness::parse_from(["bin", "decrypt", "game.iso", "--skip-probe"]);
        let Ps3Commands::Decrypt(c) = h.cmd else {
            panic!("expected Decrypt");
        };
        assert!(c.skip_probe);
    }

    #[test]
    fn parses_decrypt_recursive() {
        let h = Harness::parse_from(["bin", "decrypt", "roms", "-R"]);
        let Ps3Commands::Decrypt(c) = h.cmd else {
            panic!("expected Decrypt");
        };
        assert!(c.recursive);
    }

    #[test]
    fn decrypt_output_flag_overrides_positional() {
        let h = Harness::parse_from(["bin", "decrypt", "game.iso", "-o", "out.iso"]);
        let Ps3Commands::Decrypt(c) = h.cmd else {
            panic!("expected Decrypt");
        };
        assert_eq!(c.output, None);
        assert_eq!(c.output_flag, Some(PathBuf::from("out.iso")));
    }

    #[test]
    fn decrypt_output_flag_conflicts_with_positional() {
        let result =
            Harness::try_parse_from(["bin", "decrypt", "game.iso", "pos.iso", "-o", "flag.iso"]);
        assert!(result.is_err());
    }

    #[test]
    fn decrypt_output_dir_conflicts_with_positional() {
        let result = Harness::try_parse_from([
            "bin",
            "decrypt",
            "game.iso",
            "pos.iso",
            "--output-dir",
            "out",
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn max_depth_requires_recursive() {
        let result = Harness::try_parse_from(["bin", "decrypt", "roms", "--max-depth", "2"]);
        assert!(result.is_err());
    }

    #[test]
    fn key_works_with_recursive() {
        let h = Harness::parse_from(["bin", "decrypt", "roms", "-R", "--key", "ps3_disc.keys"]);
        let Ps3Commands::Decrypt(c) = h.cmd else {
            panic!("expected Decrypt");
        };
        assert!(c.recursive);
        assert_eq!(c.key, Some(PathBuf::from("ps3_disc.keys")));
    }

    #[tokio::test]
    async fn skip_probe_with_recursive_and_key_is_refused() {
        let h = Harness::parse_from([
            "bin",
            "decrypt",
            "roms",
            "-R",
            "--key",
            "one.dkey",
            "--skip-probe",
        ]);
        let mp =
            indicatif::MultiProgress::with_draw_target(indicatif::ProgressDrawTarget::hidden());
        let effective = crate::config::Effective::default();
        let cache = std::sync::Arc::new(rom_converto_lib::util::HashCache::load(true, false));
        let ctx = DispatchCtx {
            progress: crate::util::IndicatifProgress::new(mp.clone()),
            total_progress: crate::util::TotalProgress::new(mp),
            effective: &effective,
            config: None,
            preset: None,
            dry_run: false,
            skip_space_check: false,
            cancel: rom_converto_lib::util::CancelToken::new(),
            cache: &cache,
        };

        let err = run(h.cmd, ctx).await.unwrap_err();
        assert!(err.to_string().contains("its own key"), "{err}");
    }
}
