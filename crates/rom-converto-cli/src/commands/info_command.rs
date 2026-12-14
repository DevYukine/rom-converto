use clap::{ArgGroup, Parser};
use rom_converto_lib::keys::console::{Console, prepare, reroute_disc_key};
use std::path::{Path, PathBuf};

use crate::commands::support::{
    DispatchCtx, collect_info_batch_files, info_for_batch_entry, read_info_paths_file,
    require_info_input, run_info_batch,
};
use crate::info_print;
use crate::util::ensure_input_exists;
use anyhow::Result;

/// Print metadata about a ROM or disc image: title, region, hashes and embedded artwork
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    group(ArgGroup::new("input_source").required(true).args(["input", "paths_file"])),
    after_long_help = "EXAMPLES:\n  Single file:   rom-converto info game.cia\n  Save icon:     rom-converto info game.cia --save-icon ./icons\n  As JSON:       rom-converto info game.cia --json\n  Batch a dir:   rom-converto info --batch ./roms --json\n  From a list:   rom-converto info --paths-file games.txt --json\n"
)]
pub struct InfoCommand {
    /// File, archive or title folder to inspect
    #[arg(value_name = "INPUT")]
    pub input: Option<PathBuf>,

    /// File with one input path per line; blank lines and # comments skipped
    #[arg(long, value_name = "FILE")]
    pub paths_file: Option<PathBuf>,

    /// Inspect every supported file, title folder and firmware zip under directory INPUT instead of reading INPUT as one title folder. Title and firmware folders are read whole, not searched
    #[arg(long, default_value_t = false)]
    pub batch: bool,

    /// Emit JSON instead of pretty text
    #[arg(long, default_value_t = false)]
    pub json: bool,

    /// Save the embedded icon as `<title_id>.png` under DIR
    #[arg(long, value_name = "DIR")]
    pub save_icon: Option<PathBuf>,

    /// Console key file to use instead of searching for one (prod.keys, aes_keys.txt, bios7.bin, wii.keys, ...). See docs/keys.md
    #[arg(long, value_name = "FILE")]
    pub keys: Option<PathBuf>,

    /// Disc key or disc key list for PS3 and Wii U discs
    #[arg(long, value_name = "FILE")]
    pub key: Option<PathBuf>,

    /// 3DS seed database (seeddb.bin) to use instead of searching for one
    #[arg(long, value_name = "FILE")]
    pub seeddb: Option<PathBuf>,
}

impl InfoCommand {
    /// Returns the single INPUT once it exists.
    pub(crate) fn checked_input(&self) -> Result<&Path> {
        let input = require_info_input(&self.input)?;
        ensure_input_exists(input)?;
        Ok(input)
    }

    /// Moves a disc key given as `--keys` to `--key`, as v0.25.0 took it.
    pub(crate) fn reroute_disc_key(&mut self) {
        if let Some(note) = reroute_disc_key(&mut self.keys, &mut self.key) {
            log::warn!("{note}");
        }
    }

    /// Returns [`Self::checked_input`] once the console keys of `--keys`
    /// were read (or searched for beside it) for `console`.
    pub(crate) fn prepared_input(&self, console: Option<Console>) -> Result<&Path> {
        let input = self.checked_input()?;
        prepare(self.keys.as_deref(), Some(input), console)?;
        Ok(input)
    }
}

/// Runs one `info` subcommand.
pub async fn run(mut cmd: InfoCommand, ctx: DispatchCtx<'_>) -> Result<()> {
    cmd.reroute_disc_key();
    let DispatchCtx { cancel, .. } = ctx;
    let opts = rom_converto_lib::info::InfoOptions {
        keys_path: cmd.keys.clone(),
        key: cmd.key.clone(),
        seeddb: cmd.seeddb.clone(),
        ..Default::default()
    };
    let batch_paths = if let Some(paths_file) = &cmd.paths_file {
        Some(read_info_paths_file(paths_file)?)
    } else {
        let input = require_info_input(&cmd.input)?;
        if cmd.batch && input.is_dir() {
            let dir = input.to_path_buf();
            let paths = {
                let cancel = cancel.clone();
                tokio::task::spawn_blocking(move || collect_info_batch_files(&dir, &cancel))
                    .await??
            };
            if paths.is_empty() {
                anyhow::bail!("no supported files found under {}", input.display());
            }
            Some(paths)
        } else {
            None
        }
    };

    if let Some(paths) = batch_paths {
        let save_icon = cmd.save_icon.clone();
        let json = cmd.json;
        // `run_info_batch` is sync and prints to stdout, so it must stay off
        // the runtime; the staged member dirs it reads live inside it.
        tokio::task::spawn_blocking(move || {
            run_info_batch(&paths, &opts, json, save_icon.as_deref(), &cancel)
        })
        .await??;
    } else {
        let input = require_info_input(&cmd.input)?;
        ensure_input_exists(input)?;
        let input = input.to_path_buf();
        let save_icon = cmd.save_icon.clone();
        // Resolve, read and icon export share one blocking section: the
        // staged member dir the info read holds never crosses back onto the
        // runtime between steps.
        let (info, member) = tokio::task::spawn_blocking(move || {
            info_for_batch_entry(&input, &opts, save_icon.as_deref(), &cancel)
        })
        .await??;
        info_print::print_input(&info, member.as_ref(), cmd.json)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Harness {
        #[command(flatten)]
        cmd: InfoCommand,
    }

    fn parse(args: &[&str]) -> Result<InfoCommand, clap::Error> {
        let mut full = vec!["bin"];
        full.extend_from_slice(args);
        Harness::try_parse_from(full).map(|h| h.cmd)
    }

    #[test]
    fn input_alone_parses() {
        let cmd = parse(&["game.cia"]).unwrap();
        assert_eq!(cmd.input, Some(PathBuf::from("game.cia")));
        assert_eq!(cmd.paths_file, None);
        assert!(!cmd.batch);
    }

    #[test]
    fn paths_file_alone_parses() {
        let cmd = parse(&["--paths-file", "games.txt"]).unwrap();
        assert_eq!(cmd.input, None);
        assert_eq!(cmd.paths_file, Some(PathBuf::from("games.txt")));
    }

    #[test]
    fn neither_input_nor_paths_file_is_rejected() {
        assert!(parse(&[]).is_err());
    }

    #[test]
    fn input_and_paths_file_together_is_rejected() {
        assert!(parse(&["game.cia", "--paths-file", "games.txt"]).is_err());
    }

    #[test]
    fn batch_flag_parses() {
        let cmd = parse(&["./roms", "--batch"]).unwrap();
        assert!(cmd.batch);
        assert_eq!(cmd.input, Some(PathBuf::from("./roms")));
    }
}
