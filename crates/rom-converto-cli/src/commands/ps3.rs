use crate::commands::info_command::InfoCommand;
use crate::commands::{BatchArgs, ConflictArgs, OutputArgs, SourceArgs};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

use crate::commands::support::{DispatchCtx, require_input, save_ps3_icon};
use crate::util::{file_len, resolve_policy};
use crate::{batch, info_print};
use anyhow::Result;
use rom_converto_lib::runner::models::RunOptions;
use rom_converto_lib::sony::ps3::{Ps3KeySource, ps3_info_key, read_ps3_info};
use rom_converto_lib::util::ConflictPolicy;

/// Commands for PlayStation 3 disc images
#[derive(Subcommand, Debug, Eq, PartialEq)]
pub enum Ps3Commands {
    Decrypt(DecryptPs3Command),
    Info(InfoCommand),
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
        Ps3Commands::Info(mut cmd) => {
            cmd.reroute_disc_key();
            let input = cmd.prepared_input(None)?;
            let resolved = rom_converto_lib::util::resolve_input(input, &["iso"], &cancel)?;
            let key_source = Ps3KeySource::new(input, resolved.path(), cmd.key.clone());
            let input = resolved.path();
            let size = file_len(input);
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
            let meta = info.as_ref().ok();
            if cmd.json {
                let key_json = match &key {
                    Ok(_) => serde_json::json!({"resolved": true}),
                    Err(e) => serde_json::json!({"resolved": false, "error": e.to_string()}),
                };
                let regions_json = match &info {
                    Ok(i) => serde_json::json!({
                        "regionCount": i.region_count,
                        "totalSectors": i.total_sectors,
                        "encryptedSectors": i.encrypted_sectors,
                    }),
                    Err(e) => serde_json::json!({"error": e.to_string()}),
                };
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "path": input.display().to_string(),
                        "sizeBytes": size,
                        "dataKey": key_json,
                        "regions": regions_json,
                        "title": meta.and_then(|i| i.title.clone()),
                        "titleId": meta.and_then(|i| i.title_id.clone()),
                        "region": meta.and_then(|i| i.region.clone()),
                        "version": meta.and_then(|i| i.version.clone()),
                        "appVer": meta.and_then(|i| i.app_ver.clone()),
                        "resolution": meta.and_then(|i| i.resolution.clone()),
                        "soundFormat": meta.and_then(|i| i.sound_format.clone()),
                        "firmware": meta.and_then(|i| i.firmware.clone()),
                        "parentalLevel": meta.and_then(|i| i.parental_level),
                    }))?
                );
            } else {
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
