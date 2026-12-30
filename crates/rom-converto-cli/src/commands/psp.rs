use crate::commands::info_command::InfoCommand;
use crate::commands::{BatchArgs, ConflictArgs, KeysArgs, OutputArgs};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

use crate::commands::support::{DispatchCtx, require_input, save_pbp_icon};
use crate::util::{ensure_input_exists, resolve_policy};
use crate::{batch, info_print};
use anyhow::Result;
use rom_converto_lib::keys::console::Console;
use rom_converto_lib::runner::models::RunOptions;
use rom_converto_lib::util::ConflictPolicy;

/// Commands for PSP EBOOT.PBP containers
#[derive(Subcommand, Debug, Eq, PartialEq)]
pub enum PspCommands {
    Info(InfoCommand),
    Extract(ExtractCommand),
    ToIso(ToIsoCommand),
}

/// Extract every segment from a PSP EBOOT.PBP
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Extract every segment from a PSP EBOOT.PBP\n\n\
Writes each present segment (PARAM.SFO, ICON0.PNG, ..., DATA.PSAR) into OUTPUT_DIR under its \
standard name. DATA.PSAR is written as stored, so it stays encrypted for an NPUMDIMG image; \
use `psp to-iso` to decrypt one into an ISO.",
    after_long_help = "EXAMPLES:\n  rom-converto psp extract EBOOT.PBP ./out\n"
)]
pub struct ExtractCommand {
    /// Input EBOOT path (.pbp)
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

/// Convert a PSP EBOOT.PBP or PSN .pkg to an ISO
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Convert a PSP EBOOT.PBP or PSN .pkg to an ISO\n\n\
Decrypts the NPUMDIMG image inside DATA.PSAR and writes the UMD ISO it holds. A PSN .pkg is \
read in place, so its EBOOT.PBP need not be extracted first. PS1 Classic EBOOTs and packages \
(PSISOIMG/PSTITLEIMG) are not converted. Defaults to <INPUT>.iso next to the input.",
    after_long_help = "EXAMPLES:\n  rom-converto psp to-iso EBOOT.PBP\n  \
rom-converto psp to-iso game.pkg\n  rom-converto psp to-iso EBOOT.PBP game.iso\n  \
rom-converto psp to-iso -R ./packages --output-dir ./iso\n"
)]
pub struct ToIsoCommand {
    /// Input EBOOT or package path (.pbp or .pkg), or a directory with --recursive
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,
    /// Output ISO path, defaults to <INPUT>.iso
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

    /// Convert every .pbp and .pkg found in the INPUT directory and its subdirectories
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    #[command(flatten)]
    pub batch: BatchArgs,

    #[command(flatten)]
    pub keys: KeysArgs,
}

/// Runs one `psp` subcommand.
pub async fn run(command: PspCommands, ctx: DispatchCtx<'_>) -> Result<()> {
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
        PspCommands::Info(cmd) => {
            let input = cmd.prepared_input(Some(Console::Psp))?;
            let resolved = rom_converto_lib::util::resolve_input(input, &["pbp"], &cancel)?;
            let info = rom_converto_lib::sony::psp::read_info(resolved.path())?;
            if let Some(dir) = &cmd.save_icon {
                save_pbp_icon(&info, dir)?;
            }
            info_print::print(&rom_converto_lib::info::InfoResult::Pbp(info), cmd.json)?;
        }
        PspCommands::Extract(cmd) => {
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
            batch::run(&run, "psp.extract", cmd.input, cmd.output_dir, options).await?;
        }
        PspCommands::ToIso(cmd) => {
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
                "psp.to_iso",
                cmd.input,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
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
        cmd: PspCommands,
    }

    #[test]
    fn parses_extract() {
        let h = Harness::parse_from(["bin", "extract", "EBOOT.PBP", "./out"]);
        let PspCommands::Extract(c) = h.cmd else {
            panic!("expected Extract");
        };
        assert_eq!(c.input, PathBuf::from("EBOOT.PBP"));
        assert_eq!(c.output_dir, Some(PathBuf::from("./out")));
    }

    #[test]
    fn extract_requires_output_dir() {
        assert!(Harness::try_parse_from(["bin", "extract", "EBOOT.PBP"]).is_err());
    }

    #[test]
    fn parses_to_iso_with_and_without_an_output() {
        let h = Harness::parse_from(["bin", "to-iso", "EBOOT.PBP"]);
        let PspCommands::ToIso(c) = h.cmd else {
            panic!("expected ToIso");
        };
        assert_eq!(c.input, PathBuf::from("EBOOT.PBP"));
        assert_eq!(c.output, None);

        let h = Harness::parse_from(["bin", "to-iso", "EBOOT.PBP", "game.iso"]);
        let PspCommands::ToIso(c) = h.cmd else {
            panic!("expected ToIso");
        };
        assert_eq!(c.output, Some(PathBuf::from("game.iso")));
    }

    #[test]
    fn to_iso_parses_without_a_conflict_policy() {
        let h = Harness::parse_from(["bin", "to-iso", "EBOOT.PBP"]);
        let PspCommands::ToIso(c) = h.cmd else {
            panic!("expected ToIso");
        };
        assert!(c.conflict.on_conflict.is_none());
        assert!(!c.conflict.force);
    }

    #[test]
    fn to_iso_parses_on_conflict_skip() {
        let h = Harness::parse_from(["bin", "to-iso", "EBOOT.PBP", "--on-conflict", "skip"]);
        let PspCommands::ToIso(c) = h.cmd else {
            panic!("expected ToIso");
        };
        assert_eq!(c.conflict.on_conflict, Some(ConflictPolicyArg::Skip));
    }

    #[test]
    fn to_iso_force_still_accepted() {
        let h = Harness::parse_from(["bin", "to-iso", "EBOOT.PBP", "-f"]);
        let PspCommands::ToIso(c) = h.cmd else {
            panic!("expected ToIso");
        };
        assert!(c.conflict.force);
        assert!(c.conflict.on_conflict.is_none());
    }

    #[test]
    fn to_iso_force_and_on_conflict_conflict() {
        let result =
            Harness::try_parse_from(["bin", "to-iso", "EBOOT.PBP", "-f", "--on-conflict", "skip"]);
        assert!(result.is_err());
    }

    #[test]
    fn to_iso_parses_output_template() {
        let h = Harness::parse_from([
            "bin",
            "to-iso",
            "EBOOT.PBP",
            "--output-template",
            "{title}.{ext}",
        ]);
        let PspCommands::ToIso(c) = h.cmd else {
            panic!("expected ToIso");
        };
        assert_eq!(c.out.output_template, Some("{title}.{ext}".to_string()));
    }

    #[test]
    fn to_iso_output_template_conflicts_with_output() {
        let result = Harness::try_parse_from([
            "bin",
            "to-iso",
            "EBOOT.PBP",
            "game.iso",
            "--output-template",
            "{title}.{ext}",
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn to_iso_parses_report() {
        let h = Harness::parse_from(["bin", "to-iso", "EBOOT.PBP", "--report", "run.json"]);
        let PspCommands::ToIso(c) = h.cmd else {
            panic!("expected ToIso");
        };
        assert_eq!(c.batch.report, Some(PathBuf::from("run.json")));
    }

    #[test]
    fn to_iso_parses_a_recursive_run() {
        let sub = "to-iso";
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
        let PspCommands::ToIso(c) = h.cmd else {
            panic!("expected ToIso");
        };
        assert!(c.recursive);
        assert_eq!(c.batch.max_depth, Some(2));
        assert_eq!(c.out.output_dir, Some(PathBuf::from("out")));
        assert!(Harness::try_parse_from(["bin", sub, "roms", "--max-depth", "2"]).is_err());
    }

    #[test]
    fn parses_info() {
        let h = Harness::parse_from(["bin", "info", "EBOOT.PBP"]);
        let PspCommands::Info(c) = h.cmd else {
            panic!("expected Info");
        };
        assert_eq!(c.input, Some(PathBuf::from("EBOOT.PBP")));
    }
}
