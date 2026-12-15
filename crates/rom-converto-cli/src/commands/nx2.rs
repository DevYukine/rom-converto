use crate::batch;
use crate::commands::info_command::InfoCommand;
use crate::commands::nx::{print_info, verify_file};
use crate::commands::support::{DispatchCtx, require_dir, require_input};
use crate::commands::{BatchArgs, ConflictArgs, ConflictPolicyArg};
use crate::util::{ensure_input_exists, resolve_policy};
use anyhow::Result;
use clap::{Parser, Subcommand};
use rom_converto_lib::runner::models::RunOptions;
use rom_converto_lib::util::fs::has_ext;
use rom_converto_lib::util::{ConflictPolicy, FileStatus, is_archive_path};
use std::path::PathBuf;

/// What the Switch 2 commands read and verify.
const ARCHIVE_EXTS: &[&str] = &["nup", "nx"];

/// Commands for Nintendo Switch 2 decrypted dumps and their .nup and .nx archives
#[derive(Subcommand, Debug, Eq, PartialEq)]
pub enum Nx2Commands {
    Pack(Nx2PackCommand),
    Unpack(Nx2UnpackCommand),
    Verify(Nx2VerifyCommand),
    Info(InfoCommand),
}

/// Pack a Switch 2 game into a .nup or .nx archive
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Pack a Switch 2 game into a .nup or .nx archive\n\nINPUT is a RAW dump folder with the decrypted exefs and romfs trees (`base/`, `updates/<version>/` and `dlc/<add-on id>/<version>/`, or `exefs/` and `romfs/` at its root), or a .nup or .nx to convert to the other format. A Switch 2 Edition holds more than one program and packs to .nx only. Switch 1 content is refused; pack it with `nx pack`.",
    after_long_help = "EXAMPLES:\n  RAW dump:  rom-converto nx2 pack ./dump --format nx\n  NX to NUP: rom-converto nx2 pack game.nx --format nup -o game.nup\n"
)]
pub struct Nx2PackCommand {
    /// A RAW dump folder, or a .nup or .nx to convert to the other format
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output path. Defaults to `<input's name>.<nup|nx>` next to the input
    #[arg(short = 'o', long = "output", value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    #[arg(
        long = "output-template", value_name = "TEMPLATE", conflicts_with = "output",
        help = output_template_help!(joined)
    )]
    pub output_template: Option<String>,

    /// Folder the --output-template result goes in. Defaults to the current directory.
    #[arg(
        long = "output-dir",
        value_name = "DIR",
        requires = "output_template",
        conflicts_with = "output"
    )]
    pub output_dir: Option<PathBuf>,

    /// Archive format to write: `nup` or `nx`
    #[arg(long = "format", value_parser = ["nup", "nx"])]
    pub format: String,

    /// Zstd compression level, 1 to 22. Defaults to 3
    #[arg(
        short = 'l',
        long = "level",
        value_name = "LEVEL",
        value_parser = clap::value_parser!(i32).range(1..=22)
    )]
    pub level: Option<i32>,

    #[command(flatten)]
    pub conflict: ConflictArgs,
}

/// Unpack a .nup or .nx archive into a RAW dump folder
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Unpack a .nup or .nx archive into a RAW dump folder\n\nThe folder holds `base/`, `updates/<version>/` and `dlc/<add-on id>/<version>/`, each with its exefs and romfs trees, plus `program<N>/` for the extra programs of a Switch 2 Edition and control.nacp and icons when the archive has them. Packing the folder again gives the same files.",
    after_long_help = "EXAMPLES:\n  rom-converto nx2 unpack game.nup\n  rom-converto nx2 unpack game.nx --output-dir ./dump\n  rom-converto nx2 unpack ./archives -R --output-dir ./dumps\n"
)]
pub struct Nx2UnpackCommand {
    /// Input .nup or .nx, or a directory with --recursive
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Folder to write the dump into. Created if missing. Defaults to `<input's name>` next to the input. With --recursive, each input gets its own `<name>` folder under it, mirroring the scanned tree
    #[arg(long = "output-dir", value_name = "DIR")]
    pub output_dir: Option<PathBuf>,

    #[arg(
        long = "output-template", value_name = "TEMPLATE",
        help = output_template_help!(folder)
    )]
    pub output_template: Option<String>,

    /// What to do when the output folder already holds files: error, overwrite, or skip. `rename` is rejected for directory outputs
    #[arg(long = "on-conflict", value_enum)]
    pub on_conflict: Option<ConflictPolicyArg>,

    /// Alias for --on-conflict overwrite
    #[arg(
        long,
        short = 'f',
        default_value_t = false,
        conflicts_with = "on_conflict"
    )]
    pub force: bool,

    /// Unpack every .nup and .nx under INPUT, descending into subdirectories. Archives holding one are opened
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    #[command(flatten)]
    pub batch: BatchArgs,
}

/// Check every stored file, block and record of a .nup or .nx archive against its hash
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    after_long_help = "EXAMPLES:\n  Single file:  rom-converto nx2 verify game.nx\n  Whole folder: rom-converto nx2 verify -R ./archives\n"
)]
pub struct Nx2VerifyCommand {
    /// Input .nup or .nx, or a directory with --recursive
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Verify every .nup and .nx found in the INPUT directory and its subdirectories
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    /// Maximum directory depth when --recursive is set. 1 = top level only. Omit for unlimited
    #[arg(long = "max-depth", value_name = "N", requires = "recursive")]
    pub max_depth: Option<usize>,
}

/// Runs one `nx2` subcommand.
pub async fn run(command: Nx2Commands, ctx: DispatchCtx<'_>) -> Result<()> {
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
        Nx2Commands::Pack(cmd) => {
            ensure_input_exists(&cmd.input)?;
            let mut options = RunOptions::from(batch::Common {
                recursive: false,
                output_dir: cmd.output_dir,
                output_template: cmd.output_template,
                max_depth: None,
                report: None,
                policy: resolve_policy(
                    cmd.conflict.on_conflict,
                    cmd.conflict.force,
                    ConflictPolicy::Error,
                ),
                skip_space_check,
            });
            options.format = Some(cmd.format);
            options.level = cmd.level;
            batch::run(&run, "nx2.pack", cmd.input, cmd.output, options).await?;
        }
        Nx2Commands::Unpack(cmd) => {
            require_input(&cmd.input, cmd.recursive)?;
            // A single input's `--output-dir` is the dump folder itself.
            let (output, output_dir) = match cmd.recursive || cmd.output_template.is_some() {
                false => (cmd.output_dir, None),
                true => (None, cmd.output_dir),
            };
            let options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir,
                output_template: cmd.output_template,
                max_depth: cmd.batch.max_depth,
                report: cmd.batch.report,
                policy: resolve_policy(cmd.on_conflict, cmd.force, ConflictPolicy::Error),
                skip_space_check,
            });
            let response = batch::run(&run, "nx2.unpack", cmd.input, output, options).await?;
            if response.records.iter().any(|r| r.status == FileStatus::Ok) {
                log::info!("{}", response.message);
            }
        }
        Nx2Commands::Verify(cmd) => {
            if cmd.recursive {
                require_dir(&cmd.input)?;
                batch::nx_verify(
                    &progress,
                    &total_progress,
                    &cmd.input,
                    ARCHIVE_EXTS,
                    None,
                    cmd.max_depth,
                    &cancel,
                )
                .await?;
                return Ok(());
            }
            // An archive only yields a .nup or .nx member; a plain file must be one.
            anyhow::ensure!(
                is_archive_path(&cmd.input)
                    || ARCHIVE_EXTS.iter().any(|ext| has_ext(&cmd.input, ext)),
                "{} is not a .nup or .nx archive",
                cmd.input.display()
            );
            verify_file(&progress, &cmd.input, ARCHIVE_EXTS, None, &cancel).await?;
        }
        Nx2Commands::Info(cmd) => print_info(&cmd, &cancel)?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Parser)]
    struct Harness {
        #[command(subcommand)]
        cmd: Nx2Commands,
    }

    #[test]
    fn pack_requires_a_format() {
        assert!(Harness::try_parse_from(["bin", "pack", "dump"]).is_err());
        assert!(Harness::try_parse_from(["bin", "pack", "dump", "--format", "nsp"]).is_err());

        let h = Harness::parse_from(["bin", "pack", "dump", "--format", "nx", "-o", "g.nx"]);

        let Nx2Commands::Pack(c) = h.cmd else {
            panic!("expected Pack");
        };
        assert_eq!(c.format, "nx");
        assert_eq!(c.output, Some(PathBuf::from("g.nx")));
        assert!(c.level.is_none());
    }
}
