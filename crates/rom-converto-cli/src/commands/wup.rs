use crate::commands::info_command::InfoCommand;
use crate::commands::{
    BatchArgs, ConflictArgs, ConflictPolicyArg, KeysArgs, OutputArgs, SourceArgs,
};
use clap::{Parser, Subcommand};
use rom_converto_lib::util::CancelToken;
use std::path::PathBuf;

use crate::commands::support::{
    ALL_IMAGE_EXTS, DispatchCtx, require_dir, require_input, save_wup_image,
};
use crate::util::{ensure_input_exists, resolve_policy};
use crate::{batch, config, info_print};
use anyhow::Result;
use rom_converto_lib::keys::console::{Console, prepare};
use rom_converto_lib::nintendo::wup::disc::DiscKeySource;
use rom_converto_lib::nintendo::wup::verify_wup_async;
use rom_converto_lib::runner::models::{RunOptions, WupTitleInputOption};
use rom_converto_lib::util::ConflictPolicy;

/// Commands specific to Wii U (WUP) formats
#[derive(Subcommand, Debug, Eq, PartialEq)]
pub enum WupCommands {
    Compress(CompressWupCommand),
    CdnToWua(CdnToWuaCommand),
    Decrypt(DecryptWupCommand),
    ToWux(ToWuxCommand),
    ToWud(ToWudCommand),
    Verify(VerifyWupCommand),
    Info(InfoCommand),
}

/// Verify Wii U content integrity by recomputing each content's SHA-1 against the TMD content hashes
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Verify Wii U content integrity by recomputing each content's SHA-1 against the TMD content hashes\n\n\
For NUS directories and .wud / .wux discs, every raw-mode content is decrypted and its SHA-1 compared against the TMD hash. Hashed-mode content is reported as skipped (its TMD hash covers the hash tree, not the content). .wua and loadiine inputs are already decrypted and carry no TMD, so they get a structural readability check only.\n\n\
Disc images resolve their 16-byte master key automatically. --key is the only source when given. Otherwise rom-converto tries <input>.key and game.key beside the input, then wiiu_disc.keys and Cemu keys.txt in the input folder, the executable folder, the current folder and the config folder, then the built-in key database, and uses the first key that decrypts the disc. See docs/keys.md.",
    after_long_help = "EXAMPLES:\n  NUS directory: rom-converto wup verify ./title_dir\n  Disc with key: rom-converto wup verify --key game.key game.wud\n  Whole folder:  rom-converto wup verify -R ./titles\n  Key list:      rom-converto wup verify -R ./titles --key wiiu_disc.keys\n"
)]
pub struct VerifyWupCommand {
    /// Disc key file (.wud / .wux only): a raw 16-byte .key, a hex key, or a disc key list such as wiiu_disc.keys or Cemu keys.txt. Only this file is used, and each disc takes the key from it that decrypts the disc, so one list serves a whole --recursive run. Optional: when omitted, the key is searched beside the input, in wiiu_disc.keys and keys.txt files and in the built-in database
    #[arg(long = "key", value_name = "KEYFILE")]
    pub key: Option<PathBuf>,

    /// Input: NUS directory, loadiine directory, .wua, or .wud / .wux disc, or a parent directory with --recursive
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Verify every .wud / .wux disc in the INPUT directory and its subdirectories; NUS title directories are detected among the immediate children of INPUT only
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    /// Maximum directory depth when --recursive is set. 1 = top level only. Omit for unlimited
    #[arg(long = "max-depth", value_name = "N", requires = "recursive")]
    pub max_depth: Option<usize>,

    #[command(flatten)]
    pub keys: KeysArgs,
}

/// Decrypt a NUS-format Wii U title directory into a loadiine-style `meta/code/content` tree that Cemu can load directly
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    after_long_help = "EXAMPLES:\n  NUS directory: rom-converto wup decrypt -o ./title_out ./title_nus\n"
)]
pub struct DecryptWupCommand {
    /// Output directory. Created if missing
    #[arg(
        short,
        long,
        value_name = "OUTPUT",
        required_unless_present = "output_template"
    )]
    pub output: Option<PathBuf>,

    #[arg(
        long = "output-template", value_name = "TEMPLATE", conflicts_with = "output",
        help = output_template_help!(folder)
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

    /// Input NUS directory (canonical `title.tmd` + `.app` or community `tmd.<N>` + numbered content files)
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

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

    #[command(flatten)]
    pub keys: KeysArgs,
}

/// Compress one or more Wii U titles into a Cemu-compatible .wua archive
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Compress one or more Wii U titles into a Cemu-compatible .wua archive\n\n\
                  Each input is auto-detected as one of:\n  \
                  - loadiine directory: already-decrypted `meta/`, `code/`, `content/`\n  \
                  - NUS directory: `title.tmd`, `title.tik`, `*.app` (auto-decrypted)\n  \
                  - disc image: `.wud` or `.wux` file (requires per-disc key)\n\n\
                  Disc images resolve their 16-byte master key automatically. A `--key`\n  \
                  flag, paired positionally with disc inputs, is the only source for its\n  \
                  disc. Otherwise keys are tried in order, and the first that decrypts\n  \
                  the disc wins:\n  \
                  1. `<input>.key`, then `game.key` beside the input\n  \
                  2. `wiiu_disc.keys` and Cemu `keys.txt` in the input folder, the\n     \
                  executable folder, the current folder and the config folder\n  \
                  3. built-in key database, matched by filename, then probed\n\n\
                  Multiple titles (base + update + DLC) can be bundled into a single\n\
                  archive by passing each input as a separate positional argument.",
    after_long_help = "EXAMPLES:\n  Single title:    rom-converto wup compress -o game.wua ./title_base\n  Disc with key:   rom-converto wup compress -o game.wua --key game.key game.wud\n  Bundle titles:   rom-converto wup compress -o game.wua ./title_base ./title_update ./title_dlc\n"
)]
pub struct CompressWupCommand {
    /// Output .wua file path
    #[arg(
        short,
        long,
        value_name = "OUTPUT",
        required_unless_present = "output_template"
    )]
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

    /// Zstd compression level (0 = Cemu default of 6, 22 = max ratio). Higher levels produce smaller output at the cost of compression time
    #[arg(
        short = 'l',
        long = "level",
        value_name = "LEVEL",
        value_parser = clap::value_parser!(i32).range(0..=22)
    )]
    pub level: Option<i32>,

    /// Disc key file(s): a raw 16-byte .key, a hex key, or a disc key list such as wiiu_disc.keys or Cemu keys.txt. Applies only to disc image inputs. When supplied multiple times, keys are paired with disc inputs in the order they appear on the command line; the Nth `--key` applies to the Nth disc input. Non-disc inputs silently skip past their positional slot. A disc with a `--key` uses only that file. Omit entirely to search automatically: `<input>.key` or `game.key` beside the input, then wiiu_disc.keys and keys.txt files, then the built-in key database
    #[arg(long = "key", value_name = "KEYFILE")]
    pub key: Vec<PathBuf>,

    /// One or more title inputs to bundle into the archive. Each is auto-detected as a loadiine directory, a NUS directory, or a disc image file
    #[arg(required = true, num_args = 1.., value_name = "INPUT")]
    pub inputs: Vec<PathBuf>,

    #[command(flatten)]
    pub conflict: ConflictArgs,

    #[command(flatten)]
    pub source: SourceArgs,

    #[command(flatten)]
    pub keys: KeysArgs,
}

/// Convert a Wii U CDN title to a .wua archive
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Convert a Wii U CDN title to a .wua archive\n\nThe input is a folder holding the title's TMD (tmd, title.tmd or tmd.<N>), an optional ticket (cetk, title.tik or cetk.<N>) and its encrypted contents, or a zip, 7z, tar, or rar archive holding one such title. Without a ticket the title key is derived from the title ID, which needs a build with embedded keys or a key file.",
    after_long_help = "EXAMPLES:\n  Single folder:   rom-converto wup cdn-to-wua ./cdn-content\n  Explicit output: rom-converto wup cdn-to-wua ./cdn-content game.wua\n  Archive:         rom-converto wup cdn-to-wua ./game.zip\n  Whole folder:    rom-converto wup cdn-to-wua -R ./cdn-dumps --output-dir ./wua\n"
)]
pub struct CdnToWuaCommand {
    /// Path to the CDN title folder, or a zip, 7z, tar, or rar archive holding one CDN title
    #[arg(value_name = "CDN_DIR")]
    pub cdn_dir: PathBuf,

    /// Output .wua file path, defaults to the folder or archive name with .wua extension
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Output .wua file path, defaults to the folder or archive name with .wua extension
    #[arg(
        short = 'o',
        long = "output",
        value_name = "OUTPUT",
        conflicts_with = "output"
    )]
    pub output_flag: Option<PathBuf>,

    /// Write output into this directory using the derived filename. Created if missing. Works with --recursive
    #[arg(long = "output-dir", value_name = "DIR", conflicts_with_all = ["output", "output_flag"])]
    pub output_dir: Option<PathBuf>,

    #[arg(
        long = "output-template", value_name = "TEMPLATE", conflicts_with_all = ["output", "output_flag"],
        help = output_template_help!(joined)
    )]
    pub output_template: Option<String>,

    /// Clean up after conversion by removing the original CDN files. A folder or archive is removed only when it holds nothing but the title; a multi-volume rar set is always kept
    #[arg(long, short = 'C', default_value = "false")]
    pub cleanup: bool,

    /// Convert each title folder and each CDN title archive (zip, 7z, tar, rar) directly inside CDN_DIR to its own .wua file
    #[arg(long, short = 'R', default_value = "false")]
    pub recursive: bool,

    #[command(flatten)]
    pub conflict: ConflictArgs,

    #[command(flatten)]
    pub keys: KeysArgs,
}

/// Compress a .wud disc image to a WUX container
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Compress a .wud disc image to a WUX container\n\nWUX stores each 32 KiB disc sector once and points repeated sectors at the first copy, so a disc with repeated sectors shrinks without losing a byte. A split set is converted from its game_part1.wud part, which must be complete; continuation parts are skipped. WUX to WUD to WUX reproduces the original file.",
    after_long_help = "EXAMPLES:\n  Single file:     rom-converto wup to-wux game.wud\n  Explicit output: rom-converto wup to-wux game.wud game.wux\n  Whole folder:    rom-converto wup to-wux -R ./wud --output-dir ./wux\n"
)]
pub struct ToWuxCommand {
    /// Input .wud path, or a directory with --recursive. A split set starts at its game_part1.wud part
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output WUX path, defaults to the input path with extension replaced by .wux
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Output WUX path, defaults to the input path with extension replaced by .wux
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

    /// Convert every .wud found in the INPUT directory and its subdirectories
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    #[command(flatten)]
    pub batch: BatchArgs,

    #[command(flatten)]
    pub source: SourceArgs,
}

/// Decompress a WUX container back to a plain .wud disc image
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Decompress a WUX container back to a plain .wud disc image\n\nThe output holds every logical sector of the original disc image, so WUX to WUD to WUX reproduces the original file.",
    after_long_help = "EXAMPLES:\n  Single file:     rom-converto wup to-wud game.wux\n  Explicit output: rom-converto wup to-wud game.wux game.wud\n  Whole folder:    rom-converto wup to-wud -R ./wux --output-dir ./wud\n"
)]
pub struct ToWudCommand {
    /// Input .wux path, or a directory with --recursive
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output WUD path, defaults to the input path with extension replaced by .wud
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Output WUD path, defaults to the input path with extension replaced by .wud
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

    /// Decompress every .wux found in the INPUT directory and its subdirectories
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    #[command(flatten)]
    pub batch: BatchArgs,

    #[command(flatten)]
    pub source: SourceArgs,
}

/// Runs one `wup` subcommand.
pub async fn run(command: WupCommands, ctx: DispatchCtx<'_>) -> Result<()> {
    let DispatchCtx {
        progress,
        total_progress,
        effective,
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
        WupCommands::Compress(cmd) => {
            let eff = &effective.wup;
            let mut options = RunOptions::from(batch::Common {
                recursive: false,
                output_dir: cmd.output_dir,
                output_template: cmd.output_template,
                max_depth: None,
                report: None,
                policy: resolve_policy(
                    cmd.conflict.on_conflict,
                    cmd.conflict.force,
                    config::policy_fallback(&eff.on_conflict)?,
                ),
                skip_space_check,
            });
            options.level = cmd.level.or(eff.level);
            // Pair --key values with disc inputs in positional order.
            // Non-disc inputs skip past their key slot.
            let mut key_iter = cmd.key.into_iter();
            options.inputs = Some(
                cmd.inputs
                    .iter()
                    .map(|path| {
                        let is_disc = path
                            .extension()
                            .and_then(|s| s.to_str())
                            .map(|s| s.eq_ignore_ascii_case("wud") || s.eq_ignore_ascii_case("wux"))
                            .unwrap_or(false)
                            && path.is_file();
                        WupTitleInputOption::Object {
                            path: path.clone(),
                            format: None,
                            key: is_disc.then(|| key_iter.next()).flatten(),
                            key_path: None,
                        }
                    })
                    .collect(),
            );
            let input = cmd.inputs[0].clone();
            cmd.source.apply(&mut options);
            options.keys = cmd.keys.keys;
            batch::run(&run, "wup.compress", input, cmd.output, options).await?;
        }
        WupCommands::CdnToWua(cmd) => {
            let eff = &effective.wup;
            require_input(&cmd.cdn_dir, cmd.recursive)?;
            let mut options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir: cmd.output_dir,
                output_template: cmd.output_template,
                max_depth: None,
                report: None,
                policy: resolve_policy(
                    cmd.conflict.on_conflict,
                    cmd.conflict.force,
                    config::policy_fallback(&eff.on_conflict)?,
                ),
                skip_space_check,
            });
            options.cleanup = Some(cmd.cleanup);
            options.keys = cmd.keys.keys;
            batch::run(
                &run,
                "wup.cdn_to_wua",
                cmd.cdn_dir,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
        }
        WupCommands::Decrypt(cmd) => {
            ensure_input_exists(&cmd.input)?;
            let mut options = RunOptions::from(batch::Common {
                recursive: false,
                output_dir: cmd.output_dir,
                output_template: cmd.output_template,
                max_depth: None,
                report: None,
                policy: resolve_policy(Some(cmd.on_conflict), cmd.force, ConflictPolicy::Error),
                skip_space_check,
            });
            options.keys = cmd.keys.keys;
            batch::run(&run, "wup.decrypt", cmd.input, cmd.output, options).await?;
        }
        WupCommands::ToWux(cmd) => {
            let eff = &effective.wup;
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
                    config::policy_fallback(&eff.on_conflict)?,
                ),
                skip_space_check,
            });
            cmd.source.apply(&mut options);
            batch::run(
                &run,
                "wup.to_wux",
                cmd.input,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
        }
        WupCommands::ToWud(cmd) => {
            let eff = &effective.wup;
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
                    config::policy_fallback(&eff.on_conflict)?,
                ),
                skip_space_check,
            });
            cmd.source.apply(&mut options);
            batch::run(
                &run,
                "wup.to_wud",
                cmd.input,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
        }
        WupCommands::Verify(cmd) => {
            if cmd.recursive {
                require_dir(&cmd.input)?;
                batch::wup_verify(
                    &progress,
                    &total_progress,
                    &cmd.input,
                    cmd.key,
                    cmd.keys.keys.as_deref(),
                    cmd.max_depth,
                    &cancel,
                )
                .await?
            } else {
                ensure_input_exists(&cmd.input)?;
                prepare(
                    cmd.keys.keys.as_deref(),
                    Some(&cmd.input),
                    Some(Console::WiiU),
                )?;
                let resolved =
                    rom_converto_lib::util::resolve_input(&cmd.input, &["wud", "wux"], &cancel)?;
                let key = DiscKeySource::new(&cmd.input, resolved.path(), cmd.key);
                let result = verify_wup_async(
                    resolved.path().to_path_buf(),
                    key,
                    &progress,
                    CancelToken::new(),
                )
                .await?;
                log::info!("Source kind: {}", result.kind);
                log::info!("Overall: {}", if result.ok { "OK" } else { "FAIL" });
                for t in &result.titles {
                    log::info!(
                        "  {}: {} (verified: {}, mismatched: {}, skipped: {})",
                        t.title_id_hex,
                        if t.ok { "OK" } else { "FAIL" },
                        t.verified_content,
                        t.mismatched_content,
                        t.skipped_content
                    );
                }
                if !result.ok {
                    anyhow::bail!("verification failed");
                }
            }
        }
        WupCommands::Info(mut cmd) => {
            cmd.reroute_disc_key();
            let input = cmd.prepared_input(Some(Console::WiiU))?;
            let resolved = rom_converto_lib::util::resolve_input(input, ALL_IMAGE_EXTS, &cancel)?;
            let key = DiscKeySource::new(input, resolved.path(), cmd.key.clone());
            let info = rom_converto_lib::nintendo::wup::info::read_info(resolved.path(), &key)?;
            if let Some(dir) = &cmd.save_icon {
                save_wup_image(&info, dir)?;
            }
            info_print::print(&rom_converto_lib::info::InfoResult::Wup(info), cmd.json)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Harness {
        #[command(subcommand)]
        cmd: WupCommands,
    }

    #[test]
    fn parses_single_disc_with_key() {
        let h = Harness::parse_from([
            "bin", "compress", "-o", "out.wua", "--key", "game.key", "game.wud",
        ]);
        let WupCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert_eq!(c.output, Some(PathBuf::from("out.wua")));
        assert_eq!(c.key, vec![PathBuf::from("game.key")]);
        assert_eq!(c.inputs, vec![PathBuf::from("game.wud")]);
    }

    #[test]
    fn parses_mixed_inputs_without_keys() {
        let h = Harness::parse_from([
            "bin",
            "compress",
            "-o",
            "out.wua",
            "title_base/",
            "title_update/",
        ]);
        let WupCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert_eq!(c.inputs.len(), 2);
        assert!(c.key.is_empty());
    }

    #[test]
    fn parses_two_disc_inputs_with_two_keys() {
        let h = Harness::parse_from([
            "bin", "compress", "-o", "out.wua", "--key", "a.key", "--key", "b.key", "a.wud",
            "b.wux",
        ]);
        let WupCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert_eq!(c.key, vec![PathBuf::from("a.key"), PathBuf::from("b.key")]);
        assert_eq!(c.inputs.len(), 2);
    }

    #[test]
    fn parses_decrypt() {
        let h = Harness::parse_from(["bin", "decrypt", "-o", "out_dir", "input_dir"]);
        let WupCommands::Decrypt(c) = h.cmd else {
            panic!("expected Decrypt");
        };
        assert_eq!(c.output, Some(PathBuf::from("out_dir")));
        assert_eq!(c.input, PathBuf::from("input_dir"));
    }

    #[test]
    fn cdn_to_wua_recursive_parses_on_conflict() {
        let h = Harness::parse_from(["bin", "cdn-to-wua", "-R", "./cdn", "--on-conflict", "skip"]);
        let WupCommands::CdnToWua(c) = h.cmd else {
            panic!("expected CdnToWua");
        };
        assert_eq!(c.cdn_dir, PathBuf::from("./cdn"));
        assert!(c.recursive);
        assert!(!c.cleanup);
        assert_eq!(c.conflict.on_conflict, Some(ConflictPolicyArg::Skip));
    }

    #[test]
    fn cdn_to_wua_parses_cleanup_and_output_dir() {
        let h = Harness::parse_from(["bin", "cdn-to-wua", "-C", "--output-dir", "out", "game.zip"]);
        let WupCommands::CdnToWua(c) = h.cmd else {
            panic!("expected CdnToWua");
        };
        assert!(c.cleanup);
        assert!(!c.recursive);
        assert_eq!(c.output_dir, Some(PathBuf::from("out")));
    }

    #[test]
    fn rejects_missing_input() {
        let result = Harness::try_parse_from(["bin", "compress", "-o", "out.wua"]);
        assert!(result.is_err());
    }

    #[test]
    fn parses_verify_with_key() {
        let h = Harness::parse_from(["bin", "verify", "--key", "game.key", "game.wud"]);
        let WupCommands::Verify(c) = h.cmd else {
            panic!("expected Verify");
        };
        assert_eq!(c.key, Some(PathBuf::from("game.key")));
        assert_eq!(c.input, PathBuf::from("game.wud"));
    }

    #[test]
    fn parses_verify_without_key() {
        let h = Harness::parse_from(["bin", "verify", "title_dir"]);
        let WupCommands::Verify(c) = h.cmd else {
            panic!("expected Verify");
        };
        assert!(c.key.is_none());
        assert_eq!(c.input, PathBuf::from("title_dir"));
    }

    #[test]
    fn parses_verify_recursive() {
        let h = Harness::parse_from(["bin", "verify", "-R", "roms"]);
        let WupCommands::Verify(c) = h.cmd else {
            panic!("expected Verify");
        };
        assert!(c.recursive);
        assert_eq!(c.input, PathBuf::from("roms"));
    }

    #[test]
    fn parses_compress_force() {
        let h = Harness::parse_from(["bin", "compress", "-o", "out.wua", "-f", "title_dir/"]);
        let WupCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert!(c.conflict.force);
    }

    #[test]
    fn compress_on_conflict_absent_is_none() {
        let h = Harness::parse_from(["bin", "compress", "-o", "out.wua", "title_dir/"]);
        let WupCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert!(c.conflict.on_conflict.is_none());
    }
}
