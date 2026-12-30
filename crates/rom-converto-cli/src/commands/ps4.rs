use crate::commands::info_command::InfoCommand;
use crate::commands::{BatchArgs, ConflictArgs, KeysArgs, OutputArgs};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

use crate::commands::support::{DispatchCtx, require_info_input, require_input, save_info_icon};
use crate::util::{ensure_input_exists, ok_str, resolve_policy};
use crate::{batch, info_print};
use anyhow::Result;
use rom_converto_lib::info::InfoResult;
use rom_converto_lib::runner::models::RunOptions;
use rom_converto_lib::sony::ps4::{is_title_folder, is_title_zar, read_folder_info, verify_zar};
use rom_converto_lib::util::ConflictPolicy;

/// Commands for PS4 packages and title folders: conversion to ZArchive and back, and info
#[derive(Subcommand, Debug, Eq, PartialEq)]
pub enum Ps4Commands {
    Info(InfoCommand),
    ToZar(ToZarCommand),
    Extract(ExtractPs4Command),
    Verify(VerifyPs4Command),
}

/// Convert a fake-signed PS4 .pkg or an unpacked title folder to a ZArchive
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Convert a fake-signed PS4 .pkg or an unpacked title folder to a ZArchive\n\n\
Packs the files of the title into one .zar that an emulator mounts without unpacking. A package is \
decrypted on the way. A folder is packed as it is, and needs sce_sys/param.sfo inside. A game, its \
update and each add-on are separate and become separate archives. Packages from the PlayStation \
Store are locked to an account and are not converted.\n\n\
An encrypted package needs your own PS4 key: ps4_pkg_entry_key_3 in a ps4.keys file beside the \
package or in the config folder, or in the file given with --keys.\n\n\
Output defaults to the package's name with .zar in place of .pkg, or to the folder's name with \
.zar appended.",
    after_long_help = "EXAMPLES:\n  rom-converto ps4 to-zar game.pkg\n  \
rom-converto ps4 to-zar game.pkg CUSA00001.zar\n  rom-converto ps4 to-zar ./CUSA00001\n  \
rom-converto ps4 to-zar -R ./packages --output-dir ./zar\n"
)]
pub struct ToZarCommand {
    /// Input package (.pkg), the folder of an unpacked game, update or add-on, or a folder of packages with --recursive
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,
    /// Output archive path, defaults to the input's name with .zar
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

    /// Convert every .pkg found in the INPUT directory and its subdirectories. Unpacked title folders are not picked up; convert each on its own
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    #[command(flatten)]
    pub batch: BatchArgs,

    #[command(flatten)]
    pub keys: KeysArgs,
}

/// Extract a PS4 ZArchive back into a title folder
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Extract a PS4 ZArchive back into a title folder\n\nWrites every file and folder in the archive into OUTPUT_DIR.",
    after_long_help = "EXAMPLES:\n  rom-converto ps4 extract game.zar ./game\n"
)]
pub struct ExtractPs4Command {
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

/// Verify a PS4 ZArchive
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Verify a PS4 ZArchive\n\nRe-hashes the archive's stored digest and decodes every block to prove the compressed data is intact.",
    after_long_help = "EXAMPLES:\n  rom-converto ps4 verify game.zar\n"
)]
pub struct VerifyPs4Command {
    /// Input ZArchive path (.zar)
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,
}

/// Runs one `ps4` subcommand.
pub async fn run(command: Ps4Commands, ctx: DispatchCtx<'_>) -> Result<()> {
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
        Ps4Commands::Info(cmd) => {
            let input = require_info_input(&cmd.input)?;
            ensure_input_exists(input)?;
            let resolved = rom_converto_lib::util::resolve_input(input, &["pkg", "zar"], &cancel)?;
            let path = resolved.path();
            let info = if is_title_folder(path) || is_title_zar(path) {
                InfoResult::Ps4Pkg(read_folder_info(path)?)
            } else {
                rom_converto_lib::info::read_info(
                    path,
                    &rom_converto_lib::info::InfoOptions {
                        keys_path: cmd.keys.clone(),
                        basis: Some(input.to_path_buf()),
                        ..Default::default()
                    },
                )?
            };
            if let Some(dir) = &cmd.save_icon {
                save_info_icon(&info, dir)?;
            }
            info_print::print(&info, cmd.json)?;
        }
        Ps4Commands::ToZar(cmd) => {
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
            options.keys = cmd.keys.keys;
            batch::run(
                &run,
                "ps4.to_zar",
                cmd.input,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
        }
        Ps4Commands::Extract(cmd) => {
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
            batch::run(&run, "ps4.extract", cmd.input, cmd.output_dir, options).await?;
        }
        Ps4Commands::Verify(cmd) => {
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
    use crate::commands::ConflictPolicyArg;

    #[derive(Parser, Debug)]
    struct Harness {
        #[command(subcommand)]
        cmd: Ps4Commands,
    }

    #[test]
    fn parses_to_zar_with_and_without_an_output() {
        let h = Harness::parse_from(["bin", "to-zar", "game.pkg"]);
        let Ps4Commands::ToZar(c) = h.cmd else {
            panic!("expected ToZar");
        };
        assert_eq!(c.input, PathBuf::from("game.pkg"));
        assert_eq!(c.output, None);

        let h = Harness::parse_from(["bin", "to-zar", "game.pkg", "game.zar"]);
        let Ps4Commands::ToZar(c) = h.cmd else {
            panic!("expected ToZar");
        };
        assert_eq!(c.output, Some(PathBuf::from("game.zar")));
    }

    #[test]
    fn to_zar_leaves_on_conflict_to_the_config() {
        let h = Harness::parse_from(["bin", "to-zar", "game.pkg"]);
        let Ps4Commands::ToZar(c) = h.cmd else {
            panic!("expected ToZar");
        };
        assert!(c.conflict.on_conflict.is_none());
        assert!(!c.conflict.force);
    }

    #[test]
    fn to_zar_parses_on_conflict_skip() {
        let h = Harness::parse_from(["bin", "to-zar", "game.pkg", "--on-conflict", "skip"]);
        let Ps4Commands::ToZar(c) = h.cmd else {
            panic!("expected ToZar");
        };
        assert_eq!(c.conflict.on_conflict, Some(ConflictPolicyArg::Skip));
    }

    #[test]
    fn to_zar_force_still_accepted() {
        let h = Harness::parse_from(["bin", "to-zar", "game.pkg", "-f"]);
        let Ps4Commands::ToZar(c) = h.cmd else {
            panic!("expected ToZar");
        };
        assert!(c.conflict.force);
        assert!(c.conflict.on_conflict.is_none());
    }

    #[test]
    fn to_zar_force_and_on_conflict_conflict() {
        let result =
            Harness::try_parse_from(["bin", "to-zar", "game.pkg", "-f", "--on-conflict", "skip"]);
        assert!(result.is_err());
    }

    #[test]
    fn to_zar_parses_output_template() {
        let h = Harness::parse_from([
            "bin",
            "to-zar",
            "game.pkg",
            "--output-template",
            "{title}.{ext}",
        ]);
        let Ps4Commands::ToZar(c) = h.cmd else {
            panic!("expected ToZar");
        };
        assert_eq!(c.out.output_template, Some("{title}.{ext}".to_string()));
    }

    #[test]
    fn to_zar_output_template_conflicts_with_output() {
        let result = Harness::try_parse_from([
            "bin",
            "to-zar",
            "game.pkg",
            "game.zar",
            "--output-template",
            "{title}.{ext}",
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn to_zar_parses_report() {
        let h = Harness::parse_from(["bin", "to-zar", "game.pkg", "--report", "run.json"]);
        let Ps4Commands::ToZar(c) = h.cmd else {
            panic!("expected ToZar");
        };
        assert_eq!(c.batch.report, Some(PathBuf::from("run.json")));
    }

    #[test]
    fn to_zar_parses_a_recursive_run() {
        let sub = "to-zar";
        let h = Harness::parse_from([
            "bin",
            sub,
            "roms",
            "-R",
            "--max-depth",
            "2",
            "--output-dir",
            "out",
        ]);
        let Ps4Commands::ToZar(c) = h.cmd else {
            panic!("expected ToZar");
        };
        assert!(c.recursive);
        assert_eq!(c.batch.max_depth, Some(2));
        assert_eq!(c.out.output_dir, Some(PathBuf::from("out")));
        assert!(Harness::try_parse_from(["bin", sub, "roms", "--max-depth", "2"]).is_err());
    }

    #[test]
    fn extract_requires_output_dir() {
        let h = Harness::parse_from(["bin", "extract", "game.zar", "out"]);
        let Ps4Commands::Extract(c) = h.cmd else {
            panic!("expected Extract");
        };
        assert_eq!(c.output_dir, Some(PathBuf::from("out")));
        assert!(Harness::try_parse_from(["bin", "extract", "game.zar"]).is_err());
    }

    #[test]
    fn parses_info() {
        let h = Harness::parse_from(["bin", "info", "game.pkg"]);
        let Ps4Commands::Info(c) = h.cmd else {
            panic!("expected Info");
        };
        assert_eq!(c.input, Some(PathBuf::from("game.pkg")));
    }
}
