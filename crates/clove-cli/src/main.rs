mod args;
mod brand;
mod cmd;
mod complete;
mod ctx;
#[cfg(test)]
mod e2e_coverage;
#[cfg(unix)]
mod git_shim;
mod output;
#[cfg(test)]
mod reference;
mod render;
mod shell;

use anstream::eprintln;
use args::{Cli, Cmd};
use clap::{CommandFactory, Parser};
use ctx::{Ctx, Reported};
use render::{DIM, RED, paint};

fn main() {
    if git_shim::invoked_as_git() {
        git_shim::run();
    }
    clap_complete::CompleteEnv::with_factory(Cli::command).complete();
    let cli = Cli::parse();
    let hint = wants_upgrade_hint(&cli);
    if let Some(seen) = agent_update_mode(&cli)
        && let Some(u) = clove_core::agent_update::check(seen)
    {
        eprintln!("clove: {}", u.message());
    }
    // The context (its reporter's live line) is gone before anything else prints.
    let res = cmd::run(&Ctx::new(&cli), cli.cmd.as_ref());
    if let Err(e) = res {
        if e.downcast_ref::<Reported>().is_none() {
            if cli.json {
                let _ = output::emit_line(&output::Error {
                    error: format!("{e:#}"),
                });
            } else {
                eprintln!("{} {e:#}", paint(RED, "error:"));
            }
        }
        std::process::exit(1);
    }
    if hint && let Some(v) = clove_core::upgrade::hint() {
        eprintln!(
            "{}",
            paint(DIM, format!("clove v{v} is available: clove upgrade"))
        );
    }
}

/// Whether to keep the agent setup current first, and whether a person sees
/// it: not for the service's and hooks' runs, nor `--json` and `guide` ones
/// agents make.
/// The TUI does its own; `agents` and `upgrade` are about this very setup.
fn agent_update_mode(cli: &Cli) -> Option<bool> {
    let background = match &cli.cmd {
        None | Some(Cmd::Tui | Cmd::Agents(_) | Cmd::Upgrade(_) | Cmd::On(_) | Cmd::Serve(_)) => return None,
        Some(Cmd::Refresh(a)) => a.all_repos,
        Some(Cmd::Mount(a)) => a.all_repos,
        Some(
            Cmd::Hook(_)
            | Cmd::WatchPrs(_)
            | Cmd::CheckPrs
            | Cmd::RemovePending
            | Cmd::Spare(_)
            | Cmd::ShellInit(_)
            | Cmd::Guide,
        ) => true,
        Some(_) => false,
    };
    Some(!background && !cli.json)
}

/// Commands a person typed in a terminal get the "new version" hint; ones
/// that scripts, shells and hooks run, or that print paths, don't.
fn wants_upgrade_hint(cli: &Cli) -> bool {
    let quiet_cmd = matches!(
        cli.cmd,
        None | Some(
            Cmd::Upgrade(_)
                | Cmd::Hook(_)
                | Cmd::ShellInit(_)
                | Cmd::CheckPrs
                | Cmd::RemovePending
                | Cmd::Spare(_)
                | Cmd::Cd(_)
                | Cmd::Path(_)
                | Cmd::Run(_)
                | Cmd::Guide
                | Cmd::Tui
                | Cmd::On(_)
                | Cmd::Serve(_)
        )
    );
    !quiet_cmd && !cli.json && std::env::var_os("CLOVE_NO_UPDATE_CHECK").is_none() && ctx::tty()
}
