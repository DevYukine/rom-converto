use crate::commands::info_command::InfoCommand;
use crate::commands::{ConflictArgs, OutputArgs, SourceArgs};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

use crate::commands::support::{ALL_IMAGE_EXTS, DispatchCtx, save_info_icon};
use crate::util::{ensure_input_exists, resolve_policy};
use crate::{batch, info_print};
use anyhow::Result;
use rom_converto_lib::info::InfoResult;
use rom_converto_lib::microsoft::x1z;
use rom_converto_lib::runner::models::RunOptions;
use rom_converto_lib::util::{ConflictPolicy, resolve_input};

/// Commands specific to Xbox One and Xbox Series X|S dump folders and the .x1z format
#[derive(Subcommand, Debug, Eq, PartialEq)]
pub enum X1zCommands {
    Compress(CompressCommand),
    Extract(ExtractCommand),
    Verify(VerifyCommand),
    Info(InfoCommand),
}

/// Pack an Xbox One or Xbox Series X|S dump folder into an .x1z file
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Pack an Xbox One or Xbox Series X|S dump folder into an .x1z file\n\n\
The input is the decrypted dump folder of one base game or DLC. It holds AppxManifest.xml or \
MicrosoftGame.Config, either directly or in a subfolder such as Mount. Mezcal runs the .x1z file \
without unpacking it.\n\n\
Packages from the console (XVD, MSIXVC) are not decrypted. Updates and bundles are not supported.\n\n\
Output defaults to the folder name with .x1z appended, next to the folder.",
    after_long_help = "EXAMPLES:\n  rom-converto x1z compress ./Game_1.0.0.0_x64__8wekyb3d8bbwe\n  rom-converto x1z compress ./gamedump game.x1z --level 12\n"
)]
pub struct CompressCommand {
    /// Decrypted dump folder of one base game or DLC
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output .x1z path, defaults to the folder name with .x1z appended
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Output .x1z path, defaults to the folder name with .x1z appended
    #[arg(
        short = 'o',
        long = "output",
        value_name = "OUTPUT",
        conflicts_with = "output"
    )]
    pub output_flag: Option<PathBuf>,

    #[command(flatten)]
    pub out: OutputArgs,

    /// Zstd compression level. 1 is the fastest, 22 gives the smallest file and needs the most memory. Defaults to 19
    #[arg(
        short = 'l',
        long = "level",
        value_name = "LEVEL",
        value_parser = clap::value_parser!(i32)
            .range(x1z::MIN_COMPRESSION_LEVEL as i64..=x1z::MAX_COMPRESSION_LEVEL as i64)
    )]
    pub level: Option<i32>,

    #[command(flatten)]
    pub conflict: ConflictArgs,

    #[command(flatten)]
    pub source: SourceArgs,
}

/// Extract every file from an .x1z file
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Extract every file from an .x1z file\n\nWrites the dump folder of a base game or DLC back into OUTPUT_DIR and checks every file. Updates and bundles are not supported.",
    after_long_help = "EXAMPLES:\n  rom-converto x1z extract game.x1z ./out\n"
)]
pub struct ExtractCommand {
    /// Input .x1z path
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

/// Verify an .x1z file
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Verify an .x1z file\n\nDecodes every block and checks every stored checksum and file hash. Updates and bundles are not supported.",
    after_long_help = "EXAMPLES:\n  rom-converto x1z verify game.x1z\n"
)]
pub struct VerifyCommand {
    /// Input .x1z path
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,
}

/// Runs one `x1z` subcommand.
pub async fn run(command: X1zCommands, ctx: DispatchCtx<'_>) -> Result<()> {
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
        X1zCommands::Compress(cmd) => {
            ensure_input_exists(&cmd.input)?;
            let mut options = RunOptions::from(batch::Common {
                recursive: false,
                output_dir: cmd.out.output_dir,
                output_template: cmd.out.output_template,
                max_depth: None,
                report: None,
                policy: resolve_policy(
                    cmd.conflict.on_conflict,
                    cmd.conflict.force,
                    ConflictPolicy::Error,
                ),
                skip_space_check,
            });
            options.level = cmd.level;
            cmd.source.apply(&mut options);
            batch::run(
                &run,
                "x1z.compress",
                cmd.input,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
        }
        X1zCommands::Extract(cmd) => {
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
            batch::run(&run, "x1z.extract", cmd.input, cmd.output_dir, options).await?;
        }
        X1zCommands::Verify(cmd) => {
            ensure_input_exists(&cmd.input)?;
            let resolved = resolve_input(&cmd.input, &["x1z"], &cancel)?;
            let result = x1z::verify(resolved.path(), &progress, cancel.clone()).await?;
            log::info!("Files: {}", result.files);
            log::info!("Logical bytes: {}", result.logical_bytes);
            log::info!("Content ID: {}", result.content_id);
        }
        X1zCommands::Info(cmd) => {
            let input = cmd.prepared_input(None)?;
            let resolved = resolve_input(input, ALL_IMAGE_EXTS, &cancel)?;
            let info = InfoResult::X1z(x1z::read_info(resolved.path())?);
            if let Some(dir) = &cmd.save_icon {
                save_info_icon(&info, dir)?;
            }
            info_print::print(&info, cmd.json)?;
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
        cmd: X1zCommands,
    }

    fn compress(args: &[&str]) -> Result<CompressCommand, clap::Error> {
        let args = ["bin", "compress", "dump"].iter().chain(args);
        Harness::try_parse_from(args).map(|h| match h.cmd {
            X1zCommands::Compress(cmd) => cmd,
            other => panic!("expected Compress, got {other:?}"),
        })
    }

    #[test]
    fn parses_compress_defaults() {
        let c = compress(&[]).unwrap();
        assert_eq!(c.output, None);
        assert_eq!(c.output_flag, None);
        assert_eq!(c.level, None);
        assert_eq!(c.conflict.on_conflict, None);
        assert!(!c.conflict.force);
    }

    #[test]
    fn parses_compress_output_level_and_policy() {
        let c = compress(&[
            "-o",
            "out.x1z",
            "-l",
            "22",
            "--on-conflict",
            "overwrite-invalid",
        ])
        .unwrap();
        assert_eq!(c.output_flag, Some(PathBuf::from("out.x1z")));
        assert_eq!(c.level, Some(22));
        assert_eq!(
            c.conflict.on_conflict,
            Some(ConflictPolicyArg::OverwriteInvalid)
        );
    }

    #[test]
    fn compress_output_flag_conflicts_with_positional() {
        assert!(compress(&["pos.x1z", "-o", "flag.x1z"]).is_err());
    }

    #[test]
    fn extract_requires_output_dir() {
        assert!(Harness::try_parse_from(["bin", "extract", "game.x1z"]).is_err());
        assert!(Harness::try_parse_from(["bin", "extract", "game.x1z", "./out"]).is_ok());
    }
}
