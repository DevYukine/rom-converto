use crate::commands::info_command::InfoCommand;
use crate::commands::{BatchArgs, ConflictArgs, OutputArgs, SourceArgs};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

use crate::commands::support::{DispatchCtx, require_info_input, require_input, save_info_icon};
use crate::util::{ensure_input_exists, ok_str, resolve_policy};
use crate::{batch, info_print};
use anyhow::Result;
use rom_converto_lib::runner::models::RunOptions;
use rom_converto_lib::sony::ps5::verify_zar;
use rom_converto_lib::util::ConflictPolicy;

/// Commands for PS5 game folders: conversion to ZArchive and back, and info, which also reads packages
#[derive(Subcommand, Debug, Eq, PartialEq)]
pub enum Ps5Commands {
    Info(InfoCommand),
    Compress(CompressPs5Command),
    Extract(ExtractPs5Command),
    Verify(VerifyPs5Command),
}

/// Pack a PS5 game folder into a ZArchive
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Pack a PS5 game folder into a ZArchive\n\n\
Packs the files of an unpacked, decrypted PS5 game into one .zar that SharpEmu opens without \
unpacking. ps5 extract writes the folder back. The folder is packed as it is, and needs eboot.bin \
and sce_sys/param.json inside. PS5 .pkg files are not converted.\n\n\
Output defaults to the folder's name with .zar appended.",
    after_long_help = "EXAMPLES:\n  rom-converto ps5 compress ./PPSA00001\n  \
rom-converto ps5 compress ./PPSA00001 game.zar\n  \
rom-converto ps5 compress -R ./games --output-dir ./zar\n"
)]
pub struct CompressPs5Command {
    /// Input game folder, the one that holds eboot.bin and sce_sys/param.json, or a folder of them with --recursive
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

    /// Pack every game folder found in the INPUT directory and its subdirectories
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    #[command(flatten)]
    pub batch: BatchArgs,

    #[command(flatten)]
    pub source: SourceArgs,
}

/// Extract a PS5 ZArchive back into a game folder
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Extract a PS5 ZArchive back into a game folder\n\nWrites every file and folder in the archive into OUTPUT_DIR.",
    after_long_help = "EXAMPLES:\n  rom-converto ps5 extract game.zar ./game\n"
)]
pub struct ExtractPs5Command {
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

/// Verify a PS5 ZArchive
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Verify a PS5 ZArchive\n\nRe-hashes the archive's stored digest and decodes every block to prove the compressed data is intact.",
    after_long_help = "EXAMPLES:\n  rom-converto ps5 verify game.zar\n"
)]
pub struct VerifyPs5Command {
    /// Input ZArchive path (.zar)
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,
}

/// Runs one `ps5` subcommand.
pub async fn run(command: Ps5Commands, ctx: DispatchCtx<'_>) -> Result<()> {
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
        Ps5Commands::Info(cmd) => {
            let input = require_info_input(&cmd.input)?;
            ensure_input_exists(input)?;
            let resolved = rom_converto_lib::util::resolve_input(input, &["pkg", "zar"], &cancel)?;
            let info = rom_converto_lib::info::read_info(
                resolved.path(),
                &rom_converto_lib::info::InfoOptions {
                    keys_path: cmd.keys.clone(),
                    basis: Some(input.to_path_buf()),
                    ..Default::default()
                },
            )?;
            if let Some(dir) = &cmd.save_icon {
                save_info_icon(&info, dir)?;
            }
            info_print::print(&info, cmd.json)?;
        }
        Ps5Commands::Compress(cmd) => {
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
                "ps5.compress",
                cmd.input,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
        }
        Ps5Commands::Extract(cmd) => {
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
            batch::run(&run, "ps5.extract", cmd.input, cmd.output_dir, options).await?;
        }
        Ps5Commands::Verify(cmd) => {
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
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Parser, Debug)]
    struct Harness {
        #[command(subcommand)]
        cmd: Ps5Commands,
    }

    #[test]
    fn parses_compress_with_an_output_and_as_a_recursive_run() {
        let h = Harness::parse_from(["bin", "compress", "PPSA00001", "-o", "out.zar", "-f"]);
        let Ps5Commands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert_eq!(c.input, PathBuf::from("PPSA00001"));
        assert_eq!(c.output_flag, Some(PathBuf::from("out.zar")));
        assert!(c.conflict.force && !c.recursive);

        let h = Harness::parse_from(["bin", "compress", "games", "-R", "--max-depth", "2"]);
        let Ps5Commands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert!(c.recursive);
        assert_eq!(c.batch.max_depth, Some(2));
        assert!(Harness::try_parse_from(["bin", "compress", "games", "--max-depth", "2"]).is_err());
    }

    #[test]
    fn extract_takes_an_output_folder_or_a_template() {
        let h = Harness::parse_from(["bin", "extract", "game.zar", "out"]);
        let Ps5Commands::Extract(c) = h.cmd else {
            panic!("expected Extract");
        };
        assert_eq!(c.output_dir, Some(PathBuf::from("out")));
        let template = ["bin", "extract", "game.zar", "--output-template", "{title}"];
        assert!(Harness::try_parse_from(template).is_ok());
        assert!(Harness::try_parse_from(["bin", "extract", "game.zar"]).is_err());
    }

    #[test]
    fn parses_verify() {
        let h = Harness::parse_from(["bin", "verify", "game.zar"]);
        let Ps5Commands::Verify(c) = h.cmd else {
            panic!("expected Verify");
        };
        assert_eq!(c.input, PathBuf::from("game.zar"));
    }
}
