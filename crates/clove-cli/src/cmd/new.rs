use super::goto::exec_in;
use super::shell_init::{hint_shell_init, hint_shell_reload};
use crate::args::{AdoptArgs, ForkArgs, NewArgs};
use crate::ctx::Ctx;
use crate::output;
use crate::render::*;
use crate::shell;
use anstream::eprintln;
use anyhow::{Context, Result};
use clove_core::{AgentSession, Clove, NewOptions};
use std::io::IsTerminal;

pub fn new(ctx: &Ctx, a: &NewArgs) -> Result<()> {
    let c = ctx.repo()?;
    let opts = NewOptions {
        branch: a.branch.clone(),
        base: a.base.clone(),
        name: a.name.clone(),
        detach: a.detach,
        no_setup: a.no_setup,
        fetch: if a.no_fetch {
            Some(false)
        } else if a.fetch {
            Some(true)
        } else {
            None
        },
        made_by: made_by(a.made_by.as_deref())?,
        group: a.group.clone(),
    };
    if !ctx.json {
        let label = a
            .branch
            .clone()
            .or(a.name.clone())
            .unwrap_or_else(|| "new clone".into());
        eprintln!("{} {}", paint(GREEN, "+"), paint(BOLD, label));
    }
    // stdout is the JSON; a wait for the repo lock still says why on stderr.
    let waits = |e: clove_core::Event| {
        if let clove_core::Event::Info { message } = &e
            && clove_core::is_lock_wait(&e)
        {
            eprintln!("{message}");
        }
    };
    let r: &dyn clove_core::Reporter = if ctx.json { &waits } else { ctx.reporter() };
    let info = c.new_clone(&opts, r)?;
    c.spawn_spare_fill();
    if ctx.json {
        output::emit(&info)?;
    } else {
        eprintln!(
            "\n{} {} {} {}",
            paint(GREEN, "●"),
            paint(BOLD, &info.name),
            paint(DIM, format!("ready in {}", secs(info.total_ms))),
            tilde(&info.path)
        );
        if !info.failed_steps.is_empty() {
            eprintln!(
                "  {} setup failed: {} (the clone is usable; see the log above)",
                paint(YELLOW, "!"),
                info.failed_steps.join(", ")
            );
        }
    }
    if let Some(cmd) = &a.exec {
        return exec_in(&c, &info.name, &info.path, cmd);
    }
    maybe_background_refresh(&c, ctx.json);
    if !c.pending_removals().is_empty() {
        c.spawn_pending_waiter();
    }
    if !a.no_cd && !ctx.json {
        if !shell::request_cd(&info.path) {
            if std::io::stdout().is_terminal() {
                hint_shell_init();
            }
        } else if shell::outdated() {
            hint_shell_reload();
        }
    }
    Ok(())
}

/// `--made-by`, else the agent sessions in this process's environment.
fn made_by(flag: Option<&str>) -> Result<Vec<AgentSession>> {
    match flag {
        Some(s) => {
            Ok(vec![AgentSession::parse(s).with_context(|| {
                format!("--made-by takes <agent>:<id>, not `{s}`")
            })?])
        }
        None => Ok(AgentSession::from_env()),
    }
}

pub fn adopt(ctx: &Ctx, a: &AdoptArgs) -> Result<()> {
    let c = ctx.repo()?;
    let w = c.resolve_worktree(&a.worktree)?;
    if !ctx.json {
        eprintln!(
            "{} {} {}",
            paint(GREEN, "+"),
            paint(BOLD, &w.name),
            paint(DIM, format!("(git worktree at {}) → clone", tilde(&w.path)))
        );
    }
    let was_inside = std::env::current_dir().is_ok_and(|d| d.starts_with(&w.path));
    let opts = clove_core::AdoptOptions {
        name: a.name.clone(),
        no_setup: a.no_setup,
    };
    let info = if a.in_place {
        c.adopt_in_place(&w.path, ctx.reporter())?
    } else {
        c.adopt(&w.path, &opts, ctx.reporter())?
    };
    c.spawn_spare_fill();
    if ctx.json {
        return output::emit(&info);
    }
    eprintln!(
        "\n{} {} {} {}",
        paint(GREEN, "●"),
        paint(BOLD, &info.name),
        paint(DIM, format!("ready in {}", secs(info.total_ms))),
        tilde(&info.path)
    );
    if !info.failed_steps.is_empty() {
        eprintln!(
            "  {} setup failed: {} (the clone is usable; see the log above)",
            paint(YELLOW, "!"),
            info.failed_steps.join(", ")
        );
    }
    // The old folder is gone; a shell standing in it follows the branch.
    if (!a.no_cd || was_inside) && !shell::request_cd(&info.path) && std::io::stdout().is_terminal() {
        hint_shell_init();
    }
    Ok(())
}

pub fn fork(ctx: &Ctx, a: &ForkArgs) -> Result<()> {
    let c = ctx.repo()?;
    let from = c.resolve(&a.clone)?;
    if !ctx.json {
        eprintln!(
            "{} {} {}",
            paint(GREEN, "fork"),
            paint(BOLD, &from),
            paint(DIM, format!("-> {}", a.names.join(", ")))
        );
    }
    let opts = clove_core::ForkOptions {
        names: a.names.clone(),
        branch: a.branch.clone(),
        detach: a.detach,
        made_by: made_by(a.made_by.as_deref())?,
    };
    let made = c.fork(&from, &opts, ctx.reporter())?;
    if ctx.json {
        return output::emit(&made);
    }
    eprintln!();
    for i in &made {
        eprintln!(
            "{} {} {} {}",
            paint(GREEN, "●"),
            paint(BOLD, &i.name),
            paint(
                DIM,
                format!(
                    "{} ready in {}",
                    i.branch.as_deref().unwrap_or("detached"),
                    secs(i.total_ms)
                )
            ),
            tilde(&i.path)
        );
    }
    Ok(())
}

/// Starts `clove refresh --if-stale` in the background when the golden image is
/// stale, so the next clone starts from a fresh one. Never blocks `new`.
fn maybe_background_refresh(c: &Clove, quiet: bool) {
    if !c.config.refresh.auto || std::env::var_os("CLOVE_NO_AUTO_REFRESH").is_some() {
        return;
    }
    let Ok(Some(f)) = c.freshness() else { return };
    if !f.stale || f.refreshing.is_some() || f.cancelled_at.is_some() {
        return;
    }
    let Ok(exe) = clove_core::service::cli_exe() else {
        return;
    };
    let log = c.logs_dir().join("refresh.log");
    let _ = std::fs::create_dir_all(c.logs_dir());
    let Ok(out) = std::fs::File::create(&log) else {
        return;
    };
    let err = out.try_clone().ok();
    use std::os::unix::process::CommandExt;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("-C")
        .arg(&c.root)
        .args(["refresh", "--if-stale"])
        .stdin(std::process::Stdio::null())
        .stdout(out)
        .process_group(0);
    if let Some(e) = err {
        cmd.stderr(e);
    }
    if cmd.spawn().is_ok() && !quiet {
        eprintln!(
            "  {} golden image is {}; refreshing in the background ({})",
            paint(DIM, "↻"),
            f.reason.unwrap_or_default(),
            paint(DIM, tilde(&log))
        );
    }
}
