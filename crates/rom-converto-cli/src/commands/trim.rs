use crate::batch;
use crate::commands::support::{DispatchCtx, require_input};
use crate::commands::{BatchArgs, ConflictArgs, OutputArgs};
use crate::util::resolve_policy;
use anyhow::Result;
use clap::Parser;
use rom_converto_lib::runner::models::RunOptions;
use rom_converto_lib::util::ConflictPolicy;
use std::path::PathBuf;

/// Remove the unused padding of a GBA or DS ROM
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Remove the unused padding of a GBA or DS ROM\n\nRemoves the unused padding at the end of a GBA or DS ROM and adds a 12-byte restore footer, so `untrim` gives back the exact original. A trimmed ROM does not match a DAT until it is restored. ROMs without padding are skipped.",
    after_long_help = "EXAMPLES:\n  Single file:     rom-converto trim game.gba\n  Whole folder:    rom-converto trim -R ./roms --output-dir ./trimmed\n"
)]
pub struct TrimCommand {
    /// Input GBA or DS ROM path, or a directory with --recursive
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output ROM path, defaults to the input with `.trimmed` inserted before the extension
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

    /// Trim every .gba, .nds and .dsi found in the INPUT directory and its subdirectories
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    #[command(flatten)]
    pub batch: BatchArgs,
}

/// Restore the padding of a trimmed GBA or DS ROM
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Restore the padding of a trimmed GBA or DS ROM\n\nUses the restore footer that `trim` writes. Without a footer, a DS ROM is padded to the chip size in its header and a GBA ROM to the next power of two, with a warning that this size is a guess.",
    after_long_help = "EXAMPLES:\n  Single file:     rom-converto untrim game.trimmed.gba\n  Whole folder:    rom-converto untrim -R ./trimmed --output-dir ./restored\n"
)]
pub struct UntrimCommand {
    /// Input GBA or DS ROM path, or a directory with --recursive
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output ROM path, defaults to the input with `.untrimmed` inserted before the extension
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

    /// Restore every .gba, .nds and .dsi found in the INPUT directory and its subdirectories
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    #[command(flatten)]
    pub batch: BatchArgs,
}

/// Runs `trim`.
pub async fn trim(cmd: TrimCommand, ctx: DispatchCtx<'_>) -> Result<()> {
    let common = common(
        cmd.recursive,
        cmd.out,
        cmd.conflict,
        cmd.batch,
        ctx.skip_space_check,
    );
    run(
        "trim",
        cmd.input,
        cmd.output_flag.or(cmd.output),
        common,
        ctx,
    )
    .await
}

/// Runs `untrim`.
pub async fn untrim(cmd: UntrimCommand, ctx: DispatchCtx<'_>) -> Result<()> {
    let common = common(
        cmd.recursive,
        cmd.out,
        cmd.conflict,
        cmd.batch,
        ctx.skip_space_check,
    );
    run(
        "untrim",
        cmd.input,
        cmd.output_flag.or(cmd.output),
        common,
        ctx,
    )
    .await
}

fn common(
    recursive: bool,
    out: OutputArgs,
    conflict: ConflictArgs,
    batch: BatchArgs,
    skip_space_check: bool,
) -> batch::Common {
    batch::Common {
        recursive,
        output_dir: out.output_dir,
        output_template: out.output_template,
        max_depth: batch.max_depth,
        report: batch.report,
        policy: resolve_policy(conflict.on_conflict, conflict.force, ConflictPolicy::Error),
        skip_space_check,
    }
}

async fn run(
    operation: &str,
    input: PathBuf,
    output: Option<PathBuf>,
    common: batch::Common,
    ctx: DispatchCtx<'_>,
) -> Result<()> {
    require_input(&input, common.recursive)?;
    let DispatchCtx {
        progress,
        total_progress,
        dry_run,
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
    batch::run(&run, operation, input, output, RunOptions::from(common)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_flag_conflicts_with_positional() {
        let args = ["bin", "game.gba", "pos.gba", "-o", "flag.gba"];
        assert!(TrimCommand::try_parse_from(args).is_err());
        assert!(UntrimCommand::try_parse_from(args).is_err());
    }

    #[test]
    fn max_depth_requires_recursive() {
        let args = ["bin", "roms", "--max-depth", "2"];
        assert!(TrimCommand::try_parse_from(args).is_err());
        assert!(UntrimCommand::try_parse_from(args).is_err());
    }
}
