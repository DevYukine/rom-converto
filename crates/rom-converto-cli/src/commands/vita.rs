use crate::commands::KeysArgs;
use crate::commands::info_command::InfoCommand;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

use crate::batch;
use crate::commands::support::{DispatchCtx, require_info_input, save_info_icon};
use crate::info_print;
use crate::util::ensure_input_exists;
use anyhow::Result;
use rom_converto_lib::runner::models::RunOptions;
use rom_converto_lib::util::ConflictPolicy;

/// Commands for PS Vita packages: VPK and PKG info, PKG extraction
#[derive(Subcommand, Debug, Eq, PartialEq)]
pub enum VitaCommands {
    Info(InfoCommand),
    Extract(ExtractCommand),
}

/// Extract every file item from a PS Vita PKG
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Extract every file item from a PS Vita PKG\n\n\
Decrypts the package with its embedded key index and writes every file item into OUTPUT_DIR, \
keeping the paths the item table names.",
    after_long_help = "EXAMPLES:\n  rom-converto vita extract game.pkg ./out\n"
)]
pub struct ExtractCommand {
    /// Input package path (.pkg)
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

    #[command(flatten)]
    pub keys: KeysArgs,
}

/// Runs one `vita` subcommand.
pub async fn run(command: VitaCommands, ctx: DispatchCtx<'_>) -> Result<()> {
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
        VitaCommands::Info(cmd) => {
            let input = require_info_input(&cmd.input)?;
            ensure_input_exists(input)?;
            let resolved = rom_converto_lib::util::resolve_input(input, &["vpk", "pkg"], &cancel)?;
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
        VitaCommands::Extract(cmd) => {
            ensure_input_exists(&cmd.input)?;
            let mut options = RunOptions::from(batch::Common {
                recursive: false,
                output_dir: cmd.output_dir_flag,
                output_template: cmd.output_template,
                max_depth: None,
                report: None,
                policy: ConflictPolicy::Error,
                skip_space_check,
            });
            options.keys = cmd.keys.keys;
            batch::run(&run, "vita.extract", cmd.input, cmd.output_dir, options).await?;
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
        cmd: VitaCommands,
    }

    #[test]
    fn parses_extract() {
        let h = Harness::parse_from(["bin", "extract", "game.pkg", "./out"]);
        let VitaCommands::Extract(c) = h.cmd else {
            panic!("expected Extract");
        };
        assert_eq!(c.input, PathBuf::from("game.pkg"));
        assert_eq!(c.output_dir, Some(PathBuf::from("./out")));
    }

    #[test]
    fn extract_requires_output_dir() {
        assert!(Harness::try_parse_from(["bin", "extract", "game.pkg"]).is_err());
    }

    #[test]
    fn parses_info() {
        let h = Harness::parse_from(["bin", "info", "game.vpk"]);
        let VitaCommands::Info(c) = h.cmd else {
            panic!("expected Info");
        };
        assert_eq!(c.input, Some(PathBuf::from("game.vpk")));
    }
}
