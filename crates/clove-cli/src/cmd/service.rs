use crate::args::{ServiceAction, ServiceArgs, UpgradeArgs};
use crate::ctx::Ctx;
use crate::output;
use crate::render::*;
use anstream::{eprintln, println};
use anyhow::{Result, bail};
use clove_core::upgrade;

pub fn service(ctx: &Ctx, a: &ServiceArgs) -> Result<()> {
    match &a.action {
        ServiceAction::Install { every } => {
            let secs = clove_core::config::parse_duration(every)?.max(300);
            for p in clove_core::service::install(secs)? {
                eprintln!("{} {}", paint(GREEN, "✓"), tilde(&p));
            }
            eprintln!(
                "clones remount at login; stale golden images refresh when you fetch or pull, and every {} otherwise; merged PRs show up within a minute",
                clove_core::util::human_age(secs)
            );
        }
        ServiceAction::Uninstall => {
            for p in clove_core::service::uninstall()? {
                eprintln!("{} removed {}", paint(GREEN, "✓"), tilde(&p));
            }
        }
        ServiceAction::Sync { after } => {
            // One at a time: several agents may notice together.
            let lock = clove_core::state_home().join("service-sync.lock");
            let Ok(_lock) = clove_core::util::FileLock::try_acquire(&lock) else {
                return Ok(());
            };
            if let Some(pid) = after {
                wait_for_exit(*pid);
            }
            if clove_core::service::sync()? {
                eprintln!("{} service synced", paint(GREEN, "✓"));
            }
        }
        ServiceAction::Status => {
            let st = clove_core::service::status();
            if ctx.json {
                return output::emit(&st);
            }
            for (label, on) in st {
                let dot = if on {
                    paint(GREEN, "●")
                } else {
                    paint(DIM, "○")
                };
                println!("  {dot} {label}");
            }
        }
    }
    Ok(())
}

pub fn upgrade(ctx: &Ctx, a: &UpgradeArgs) -> Result<()> {
    if a.background {
        upgrade::background_check();
        return Ok(());
    }
    if a.check {
        let st = upgrade::check(true);
        if ctx.json {
            return output::emit(&st);
        }
        if let Some(e) = &st.error {
            bail!("couldn't ask GitHub for the latest release: {e}");
        }
        match &st.latest {
            Some(l) if st.available => {
                eprintln!(
                    "{} clove v{} is available (you have {})",
                    paint(YELLOW, "↑"),
                    l.version,
                    st.current
                );
                eprintln!("  {}", paint(DIM, &l.url));
                if st.cli == upgrade::Source::Brew {
                    eprintln!("  upgrade: {}", paint(BOLD, "clove upgrade"));
                }
            }
            _ => eprintln!("{} clove {} is up to date", paint(GREEN, "✓"), st.current),
        }
        return Ok(());
    }
    let opts = upgrade::UpgradeOptions {
        relaunch_app: a.relaunch_app,
        app_only: a.app_only,
    };
    let up = upgrade::upgrade(ctx.reporter(), &opts)?;
    if ctx.json {
        return output::emit(&up);
    }
    match up.to.as_deref() {
        Some(to) if upgrade::newer(to, &up.from) => {
            eprintln!("{} clove {} → {to}", paint(GREEN, "✓"), up.from);
        }
        Some(to) => eprintln!("{} clove {to}: no newer CLI in the tap", paint(GREEN, "✓")),
        None => eprintln!("{} upgraded", paint(GREEN, "✓")),
    }
    if up.app && a.relaunch_app.is_none() {
        eprintln!(
            "  {}",
            paint(
                DIM,
                "the app was upgraded too; it opens on the new version next time"
            )
        );
    }
    Ok(())
}

/// Run by the agents (`--all-repos`): when they run an older copy of the CLI
/// (written by an older clove, or upgraded since without a sync), the
/// installed CLI rewrites them once this run exits. Its own process group,
/// so launchd ending this job leaves it running.
pub fn heal_service() {
    // Not from inside a trove agent: launchd counts the sync as part of the
    // job, so reloading this job stops the sync before it loads the job
    // again, and the agent stays unloaded. A run from a terminal heals it.
    if std::env::var("XPC_SERVICE_NAME").is_ok_and(|l| l.starts_with("dev.trove.")) {
        return;
    }
    if !clove_core::service::stale() {
        return;
    }
    let Ok(exe) = clove_core::service::cli_exe() else {
        return;
    };
    let log = clove_core::state_home().join("logs/service-sync.log");
    let out = std::fs::File::create(&log).ok();
    use std::os::unix::process::CommandExt;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["service", "sync", "--after", &std::process::id().to_string()])
        .stdin(std::process::Stdio::null())
        .process_group(0);
    if let Some(o) = out {
        if let Ok(e) = o.try_clone() {
            cmd.stderr(e);
        }
        cmd.stdout(o);
    }
    let _ = cmd.spawn();
}

/// Waits (up to two hours, a long golden refresh) for `pid` to exit.
fn wait_for_exit(pid: u32) {
    let start = std::time::Instant::now();
    // SAFETY: signal 0 only checks that the process exists.
    while unsafe { libc::kill(pid as i32, 0) } == 0 && start.elapsed() < std::time::Duration::from_secs(7200)
    {
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}
