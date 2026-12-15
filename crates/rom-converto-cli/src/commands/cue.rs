use crate::commands::ConflictPolicyArg;
use crate::commands::cso::{CsoFormatArg, cso_format_name};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

use crate::batch;
use crate::commands::support::{DispatchCtx, require_input};
use crate::util::{ensure_input_exists, resolve_policy};
use anyhow::Result;
use rom_converto_lib::runner::models::RunOptions;
use rom_converto_lib::util::ConflictPolicy;

/// Commands for CUE/BIN disc images
#[derive(Subcommand, Debug, Eq, PartialEq)]
pub enum CueCommands {
    Merge(MergeCommand),
    ToIso(ToIsoCommand),
    ToCso(ToCsoCommand),
}

/// Merge a multi-bin .cue disc image into a single .bin and .cue pair
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    after_long_help = "EXAMPLES:\n  Merge tracks: rom-converto cue merge game.cue merged.cue\n"
)]
pub struct MergeCommand {
    /// Input .cue file referencing multiple .bin files
    #[arg(value_name = "INPUT_CUE")]
    pub input_cue: PathBuf,

    /// Output .cue file path, the merged .bin is named after it
    #[arg(value_name = "OUTPUT_CUE")]
    pub output_cue: PathBuf,

    /// What to do when an output already exists: error, overwrite, skip, or rename to a numbered sibling
    #[arg(long = "on-conflict", value_enum, default_value_t = ConflictPolicyArg::Error)]
    pub on_conflict: ConflictPolicyArg,

    /// Alias for --on-conflict overwrite
    #[arg(
        long,
        short = 'f',
        default_value_t = false,
        conflicts_with = "on_conflict"
    )]
    pub force: bool,
}

/// Convert a .cue/.bin disc image's data track to a plain .iso
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Convert a .cue/.bin disc image's data track to a plain .iso\n\nExtracts the first track (which must be a MODE1/MODE2 data track) to 2048-byte ISO sectors. Any audio tracks are skipped. Mode 2 Form 2 sectors (PlayStation XA audio and video) keep only their first 2048 bytes; keep the .cue/.bin, or compress a 2352-byte image with `chd compress`, to keep them.",
    after_long_help = "EXAMPLES:\n  Single file:     rom-converto cue to-iso game.cue\n  Explicit output: rom-converto cue to-iso game.cue game.iso\n  Whole folder:    rom-converto cue to-iso -R ./roms --output-dir ./iso\n"
)]
pub struct ToIsoCommand {
    /// Input .cue file, or a directory with --recursive
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output .iso path, defaults to the input with extension replaced by .iso
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Write output into this directory using the derived filename. Created if missing. Works with --recursive
    #[arg(long = "output-dir", value_name = "DIR", conflicts_with = "output")]
    pub output_dir: Option<PathBuf>,

    #[arg(
        long = "output-template", value_name = "TEMPLATE", conflicts_with = "output",
        help = output_template_help!(joined)
    )]
    pub output_template: Option<String>,

    /// What to do when an output already exists: error, overwrite, skip, or rename to a numbered sibling
    #[arg(long = "on-conflict", value_enum, default_value_t = ConflictPolicyArg::Error)]
    pub on_conflict: ConflictPolicyArg,

    /// Alias for --on-conflict overwrite
    #[arg(
        long,
        short = 'f',
        default_value_t = false,
        conflicts_with = "on_conflict"
    )]
    pub force: bool,

    /// Convert every .cue file found in the INPUT directory and its subdirectories
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    /// Maximum directory depth when --recursive is set. 1 = top level only. Omit for unlimited
    #[arg(long = "max-depth", value_name = "N", requires = "recursive")]
    pub max_depth: Option<usize>,
}

/// Convert a .cue/.bin disc image's data track straight to a .cso or .zso
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Convert a .cue/.bin disc image's data track straight to a .cso or .zso\n\nExtracts the data track to a temporary ISO, then compresses it, always removing the temporary ISO afterward. Mode 2 Form 2 sectors (PlayStation XA audio and video) keep only their first 2048 bytes; keep the .cue/.bin, or compress a 2352-byte image with `chd compress`, to keep them.",
    after_long_help = "EXAMPLES:\n  Single file:     rom-converto cue to-cso game.cue\n  Explicit output: rom-converto cue to-cso game.cue game.cso --format cso\n  Whole folder:    rom-converto cue to-cso -R ./roms --output-dir ./cso\n"
)]
pub struct ToCsoCommand {
    /// Input .cue file, or a directory with --recursive
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output path, defaults to the input with the format's extension
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Write output into this directory using the derived filename. Created if missing. Works with --recursive
    #[arg(long = "output-dir", value_name = "DIR", conflicts_with = "output")]
    pub output_dir: Option<PathBuf>,

    #[arg(
        long = "output-template", value_name = "TEMPLATE", conflicts_with = "output",
        help = output_template_help!(joined)
    )]
    pub output_template: Option<String>,

    /// Output container format
    #[arg(long, value_enum, default_value_t = CsoFormatArg::Zso)]
    pub format: CsoFormatArg,

    /// What to do when an output already exists: error, overwrite, skip, or rename to a numbered sibling
    #[arg(long = "on-conflict", value_enum, default_value_t = ConflictPolicyArg::Error)]
    pub on_conflict: ConflictPolicyArg,

    /// Alias for --on-conflict overwrite
    #[arg(
        long,
        short = 'f',
        default_value_t = false,
        conflicts_with = "on_conflict"
    )]
    pub force: bool,

    /// Convert every .cue file found in the INPUT directory and its subdirectories
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    /// Maximum directory depth when --recursive is set. 1 = top level only. Omit for unlimited
    #[arg(long = "max-depth", value_name = "N", requires = "recursive")]
    pub max_depth: Option<usize>,
}

/// Runs one `cue` subcommand.
pub async fn run(command: CueCommands, ctx: DispatchCtx<'_>) -> Result<()> {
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
        CueCommands::Merge(cmd) => {
            ensure_input_exists(&cmd.input_cue)?;
            let options = RunOptions::from(batch::Common {
                recursive: false,
                output_dir: None,
                output_template: None,
                max_depth: None,
                report: None,
                policy: resolve_policy(Some(cmd.on_conflict), cmd.force, ConflictPolicy::Error),
                skip_space_check,
            });
            batch::run(
                &run,
                "cue.merge",
                cmd.input_cue,
                Some(cmd.output_cue),
                options,
            )
            .await?;
        }
        CueCommands::ToIso(cmd) => {
            require_input(&cmd.input, cmd.recursive)?;
            let options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir: cmd.output_dir,
                output_template: cmd.output_template,
                max_depth: cmd.max_depth,
                report: None,
                policy: resolve_policy(Some(cmd.on_conflict), cmd.force, ConflictPolicy::Error),
                skip_space_check,
            });
            batch::run(&run, "cue.to_iso", cmd.input, cmd.output, options).await?;
        }
        CueCommands::ToCso(cmd) => {
            require_input(&cmd.input, cmd.recursive)?;
            let mut options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir: cmd.output_dir,
                output_template: cmd.output_template,
                max_depth: cmd.max_depth,
                report: None,
                policy: resolve_policy(Some(cmd.on_conflict), cmd.force, ConflictPolicy::Error),
                skip_space_check,
            });
            options.format = Some(cso_format_name(cmd.format).to_string());
            batch::run(&run, "cue.to_cso", cmd.input, cmd.output, options).await?;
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
        cmd: CueCommands,
    }

    #[test]
    fn parses_on_conflict_skip() {
        let h = Harness::parse_from(["bin", "merge", "in.cue", "out.cue", "--on-conflict", "skip"]);
        let CueCommands::Merge(c) = h.cmd else {
            panic!("expected Merge");
        };
        assert_eq!(c.on_conflict, ConflictPolicyArg::Skip);
    }

    #[test]
    fn parses_on_conflict_rename() {
        let h = Harness::parse_from([
            "bin",
            "merge",
            "in.cue",
            "out.cue",
            "--on-conflict",
            "rename",
        ]);
        let CueCommands::Merge(c) = h.cmd else {
            panic!("expected Merge");
        };
        assert_eq!(c.on_conflict, ConflictPolicyArg::Rename);
    }

    #[test]
    fn force_still_accepted() {
        let h = Harness::parse_from(["bin", "merge", "in.cue", "out.cue", "-f"]);
        let CueCommands::Merge(c) = h.cmd else {
            panic!("expected Merge");
        };
        assert!(c.force);
        assert_eq!(c.on_conflict, ConflictPolicyArg::Error);
    }

    #[test]
    fn force_and_on_conflict_conflict() {
        let result = Harness::try_parse_from([
            "bin",
            "merge",
            "in.cue",
            "out.cue",
            "-f",
            "--on-conflict",
            "skip",
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn defaults_on_conflict_to_error() {
        let h = Harness::parse_from(["bin", "merge", "in.cue", "out.cue"]);
        let CueCommands::Merge(c) = h.cmd else {
            panic!("expected Merge");
        };
        assert_eq!(c.on_conflict, ConflictPolicyArg::Error);
    }

    #[test]
    fn parses_to_iso_defaults() {
        let h = Harness::parse_from(["bin", "to-iso", "game.cue"]);
        let CueCommands::ToIso(c) = h.cmd else {
            panic!("expected ToIso");
        };
        assert_eq!(c.input, PathBuf::from("game.cue"));
        assert_eq!(c.output, None);
        assert_eq!(c.on_conflict, ConflictPolicyArg::Error);
        assert!(!c.force && !c.recursive);
    }

    #[test]
    fn parses_to_iso_recursive_flag() {
        let h = Harness::parse_from(["bin", "to-iso", "-R", "roms"]);
        let CueCommands::ToIso(c) = h.cmd else {
            panic!("expected ToIso");
        };
        assert!(c.recursive);
        assert_eq!(c.input, PathBuf::from("roms"));
    }

    #[test]
    fn parses_to_iso_max_depth_and_output_dir() {
        let h = Harness::parse_from([
            "bin",
            "to-iso",
            "-R",
            "--max-depth",
            "2",
            "roms",
            "--output-dir",
            "out",
        ]);
        let CueCommands::ToIso(c) = h.cmd else {
            panic!("expected ToIso");
        };
        assert_eq!(c.max_depth, Some(2));
        assert_eq!(c.output_dir, Some(PathBuf::from("out")));
        assert_eq!(c.output, None);
    }

    #[test]
    fn to_iso_max_depth_requires_recursive() {
        let result = Harness::try_parse_from(["bin", "to-iso", "--max-depth", "2", "roms"]);
        assert!(result.is_err());
    }

    #[test]
    fn parses_to_cso_defaults_to_zso() {
        let h = Harness::parse_from(["bin", "to-cso", "game.cue"]);
        let CueCommands::ToCso(c) = h.cmd else {
            panic!("expected ToCso");
        };
        assert_eq!(c.format, CsoFormatArg::Zso);
        assert_eq!(c.output, None);
    }

    #[test]
    fn parses_to_cso_with_format_and_output() {
        let h = Harness::parse_from(["bin", "to-cso", "game.cue", "game.cso", "--format", "cso"]);
        let CueCommands::ToCso(c) = h.cmd else {
            panic!("expected ToCso");
        };
        assert_eq!(c.format, CsoFormatArg::Cso);
        assert_eq!(c.output, Some(PathBuf::from("game.cso")));
    }

    #[test]
    fn parses_to_cso_recursive_max_depth_and_output_dir() {
        let h = Harness::parse_from([
            "bin",
            "to-cso",
            "-R",
            "--max-depth",
            "3",
            "roms",
            "--output-dir",
            "out",
        ]);
        let CueCommands::ToCso(c) = h.cmd else {
            panic!("expected ToCso");
        };
        assert!(c.recursive);
        assert_eq!(c.max_depth, Some(3));
        assert_eq!(c.output_dir, Some(PathBuf::from("out")));
        assert_eq!(c.output, None);
    }

    #[test]
    fn to_cso_max_depth_requires_recursive() {
        let result = Harness::try_parse_from(["bin", "to-cso", "--max-depth", "2", "roms"]);
        assert!(result.is_err());
    }
}
