//! Clap-based CLI over rom-converto-lib. Each subcommand maps one to one
//! onto a library conversion, verification, or info function; this crate
//! adds argument parsing, progress reporting, batch/dry-run orchestration,
//! and config file resolution around those calls.

use crate::commands::{Cli, Commands};
use crate::github::api::GithubApi;
use crate::updater::{check_for_new_version_and_notify, cleanup_old_executable, self_update};
use crate::util::{IndicatifProgress, TotalProgress};
use anyhow::{Context, Result};
use clap::Parser;
use indicatif::MultiProgress;
use indicatif_log_bridge::LogWrapper;
use rom_converto_lib::runner::is_cancelled_error;
use rom_converto_lib::util::CancelToken;
use std::io::IsTerminal;
use std::sync::atomic::{AtomicI32, Ordering};

use crate::commands::support::DispatchCtx;

mod batch;
mod commands;
mod config;
mod dry_run;
mod github;
mod info_print;
mod logging;
mod plan_view;
mod updater;
mod util;
// Mirrors the inline logic in build.rs; kept here so it is unit-testable.
mod version;

pub mod built_info {
    // The file has been placed there by the build script.
    include!(concat!(env!("OUT_DIR"), "/built.rs"));
}

// Debug builds put several hundred KiB of clap and dispatch frames on the
// thread that drives the CLI, more than Windows' 1 MiB main thread stack.
fn main() -> Result<()> {
    std::thread::Builder::new()
        .name("main".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(run)?
        .join()
        .unwrap_or_else(|p| std::panic::resume_unwind(p))
}

#[tokio::main]
async fn run() -> Result<()> {
    dotenv::dotenv().ok();

    let cli = Cli::parse_from(std::env::args_os().map(crate::util::expand_tilde_arg));

    // Must run before logger init; otherwise log lines leak into stdout
    // and corrupt the generated completion script.
    if let Commands::ShellCompletions(cmd) = &cli.command {
        return crate::commands::completions::run(cmd);
    }
    logging::set_quiet(cli.quiet);
    let (project_level, global_level) = logging::resolve_log_levels(cli.quiet, cli.verbose);

    let debug_file = match cli.debug_log.as_deref() {
        Some(path) => {
            let f = std::fs::File::create(path)
                .with_context(|| format!("cannot open debug log: {}", path.display()))?;
            Some(std::io::BufWriter::new(f))
        }
        None => None,
    };

    let mut builder = env_logger::builder();
    builder
        .filter_level(global_level)
        .filter_module("rom_converto", project_level)
        .filter_module("rom_converto_lib", project_level)
        .format_timestamp(None);
    if cli.verbose == 0 && !cli.quiet {
        builder.format_target(false);
        // At default verbosity ordinary info lines are user-facing
        // summaries, so they print as plain text; warnings and errors
        // keep a label so they still stand out.
        builder.format(|buf, record| {
            use std::io::Write;
            match record.level() {
                log::Level::Info => writeln!(buf, "{}", record.args()),
                level => writeln!(buf, "[{level}] {}", record.args()),
            }
        });
    }
    let console_logger = builder.parse_default_env().build();

    let pb = MultiProgress::new();

    let max_level = if debug_file.is_some() {
        log::LevelFilter::Trace
    } else {
        console_logger.filter()
    };

    match debug_file {
        Some(file) => {
            let dual = logging::DualLogger::new(console_logger, file);
            LogWrapper::new(pb.clone(), dual).try_init()?;
        }
        None => {
            LogWrapper::new(pb.clone(), console_logger).try_init()?;
        }
    }
    log::set_max_level(max_level);

    // Non-fatal: a locked or read-only leftover from a previous self-update
    // must not stop the freshly installed binary from running.
    if let Err(e) = cleanup_old_executable().await {
        log::debug!("Could not remove old executable: {e}");
    }

    if should_check_for_updates(cli.no_update_check) {
        // Non-fatal: network outages or GitHub rate limits shouldn't
        // prevent the user from running conversions offline.
        if let Err(e) = check_for_new_version_and_notify(&mut GithubApi::new()?).await {
            log::debug!("Update check skipped: {e}");
        }
    }

    let progress = IndicatifProgress::new(pb.clone());
    let total_progress = TotalProgress::new(pb);

    let user_config = rom_converto_lib::config::load_config(cli.config.as_deref())?;
    let preset = rom_converto_lib::config::resolve_preset(&user_config, cli.preset.as_deref())?;
    let effective = config::resolve(&user_config, preset.as_ref());
    let dry_run = cli.dry_run;
    let skip_space_check = cli.skip_space_check;
    let cache = std::sync::Arc::new(rom_converto_lib::util::HashCache::load(
        cli.no_cache,
        cli.rebuild_cache,
    ));

    let cancel = CancelToken::new();
    {
        let cancel = cancel.clone();
        tokio::spawn(async move {
            if let Err(e) = watch_signals(cancel).await {
                log::debug!("Cannot listen for signals: {e}");
            }
        });
    }

    let dispatch = dispatch_command(
        cli.command,
        DispatchCtx {
            progress,
            total_progress,
            effective: &effective,
            config: cli.config,
            preset: cli.preset,
            dry_run,
            skip_space_check,
            cancel: cancel.clone(),
            cache: &cache,
        },
    )
    .await;

    cache.save();
    log::logger().flush();

    if let Err(err) = dispatch {
        if cancel.is_cancelled() && is_cancelled_error(&err) {
            use std::io::Write;
            // After SIGHUP the terminal is gone, and eprintln! panics on EIO.
            writeln!(std::io::stderr(), "Cancelled").ok();
            std::process::exit(SIGNAL_EXIT_CODE.load(Ordering::SeqCst));
        }
        return Err(err);
    }
    Ok(())
}

/// 128 plus the signal that cancelled the run, 0 until then.
static SIGNAL_EXIT_CODE: AtomicI32 = AtomicI32::new(0);

/// Cancels `cancel` on SIGINT, SIGTERM or SIGHUP (Ctrl-C, Ctrl-Break or a
/// closed console on Windows) and records the exit code. Later signals
/// change nothing, as with Ctrl-C before: exiting mid-step could strand
/// files under their scratch names in a rename transaction or a backup swap.
async fn watch_signals(cancel: CancelToken) -> std::io::Result<()> {
    #[cfg(unix)]
    let (mut interrupt, mut terminate, mut hangup) = {
        use tokio::signal::unix::{SignalKind, signal};
        // nohup leaves SIGHUP ignored, and listening for it would replace
        // that with signal-hook-registry's handler.
        // SAFETY: an all-zero sigaction is valid, and with a null new action
        // sigaction only writes the current one into `old`.
        let hangup_ignored = unsafe {
            let mut old: libc::sigaction = std::mem::zeroed();
            libc::sigaction(libc::SIGHUP, std::ptr::null(), &mut old) == 0
                && old.sa_sigaction == libc::SIG_IGN
        };
        (
            signal(SignalKind::interrupt())?,
            signal(SignalKind::terminate())?,
            if hangup_ignored {
                None
            } else {
                Some(signal(SignalKind::hangup())?)
            },
        )
    };
    #[cfg(windows)]
    let (mut ctrl_c, mut ctrl_break, mut ctrl_close) = {
        use tokio::signal::windows;
        (
            windows::ctrl_c()?,
            windows::ctrl_break()?,
            windows::ctrl_close()?,
        )
    };
    log::debug!("Listening for signals");

    #[cfg(unix)]
    let signal = tokio::select! {
        _ = interrupt.recv() => libc::SIGINT,
        _ = terminate.recv() => libc::SIGTERM,
        Some(()) = async { hangup.as_mut()?.recv().await } => libc::SIGHUP,
    };
    // Windows waits a few seconds after a console closes before it ends the
    // process, as tokio holds the close handler; cleanup runs in that time.
    #[cfg(windows)]
    let signal = tokio::select! {
        _ = ctrl_c.recv() => 2,     // SIGINT
        _ = ctrl_break.recv() => 21, // SIGBREAK
        _ = ctrl_close.recv() => 1,  // as SIGHUP: the terminal is gone
    };
    SIGNAL_EXIT_CODE.store(128 + signal, Ordering::SeqCst);
    cancel.cancel();
    // Windows runs its default handler, which ends the process, once no
    // listener is left, so keep them for the rest of the run.
    std::future::pending().await
}

fn should_check_for_updates(no_update_check: bool) -> bool {
    if no_update_check {
        return false;
    }
    for var in ["ROM_CONVERTO_NO_UPDATE_CHECK", "NO_UPDATE_NOTIFIER", "CI"] {
        if std::env::var(var).is_ok() {
            return false;
        }
    }
    std::io::stderr().is_terminal()
}

async fn dispatch_command(command: Commands, ctx: DispatchCtx<'_>) -> Result<()> {
    use crate::commands as c;
    match command {
        Commands::Ctr(inner) => c::ctr::run(inner, ctx).await,
        Commands::Dol(inner) => c::dol::run(inner, ctx).await,
        Commands::Rvl(inner) => c::rvl::run(inner, ctx).await,
        Commands::Wup(inner) => c::wup::run(inner, ctx).await,
        Commands::Nx(inner) => c::nx::run(inner, ctx).await,
        Commands::Nx2(inner) => c::nx2::run(inner, ctx).await,
        Commands::Xbox(inner) => c::xbox::run(inner, ctx).await,
        Commands::Xenon(inner) => c::xenon::run(inner, ctx).await,
        Commands::X1z(inner) => c::x1z::run(inner, ctx).await,
        Commands::Ps3(inner) => c::ps3::run(inner, ctx).await,
        Commands::Ps4(inner) => c::ps4::run(inner, ctx).await,
        Commands::Ps5(inner) => c::ps5::run(inner, ctx).await,
        Commands::Psp(inner) => c::psp::run(inner, ctx).await,
        Commands::Psx(inner) => c::psx::run(inner, ctx).await,
        Commands::Vita(inner) => c::vita::run(inner, ctx).await,
        Commands::Ntr(inner) => c::ntr::run(inner, ctx).await,
        Commands::Trim(cmd) => c::trim::trim(cmd, ctx).await,
        Commands::Untrim(cmd) => c::trim::untrim(cmd, ctx).await,
        Commands::Chd(inner) => c::chd::run(inner, ctx).await,
        Commands::Cso(inner) => c::cso::run(inner, ctx).await,
        Commands::Cue(inner) => c::cue::run(inner, ctx).await,
        Commands::Dat(inner) => c::dat::run(inner, ctx).await,
        Commands::Patch(inner) => c::patch::run(inner, ctx).await,
        Commands::Organize(cmd) => c::organize::run(*cmd, ctx).await,
        Commands::Capabilities(cmd) => c::misc::run(cmd).await,
        Commands::Hash(cmd) => c::hash::run(cmd, ctx).await,
        Commands::Info(cmd) => c::info_command::run(cmd, ctx).await,
        Commands::Playlist(cmd) => c::playlist::run(cmd, ctx).await,
        Commands::SelfUpdate(_) => self_update(&mut GithubApi::new()?).await,
        Commands::ShellCompletions(cmd) => c::completions::run(&cmd),
    }
}
