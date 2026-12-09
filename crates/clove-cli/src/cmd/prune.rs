use super::service::heal_service;
use crate::args::{GcArgs, LogArgs, PruneArgs, WatchPrsArgs};
use crate::ctx::Ctx;
use crate::output;
use crate::render::*;
use crate::shell;
use anstream::eprintln;
use anyhow::{Result, bail};
use clove_core::{Clove, Silent, Verdict};

pub fn prune(ctx: &Ctx, a: &PruneArgs) -> Result<()> {
    let c = ctx.repo()?;
    let line = LiveLine::new("looking at clones");
    let checks = c.all_merge_checks_with(true, &|p| line.set(p.describe()));
    drop(line);
    let clove_core::Checks {
        clones: checks,
        worktrees,
        warning,
    } = checks?;
    let go: Vec<&clove_core::MergeCheck> = checks.iter().filter(|m| m.verdict == Verdict::Prune).collect();
    let go_wt: Vec<&clove_core::WorktreeCheck> =
        worktrees.iter().filter(|m| m.verdict == Verdict::Prune).collect();
    if !ctx.json {
        if let Some(w) = &warning {
            eprintln!("{} {w}", paint(YELLOW, "!"));
        }
        if checks.is_empty() && worktrees.is_empty() {
            eprintln!("no clones yet.");
            return Ok(());
        }
        let mut t = Table::new(&["", "NAME", "BRANCH", "WHY", "OWN"]);
        for m in &checks {
            let (mark, why) = verdict_cells(m.verdict, &m.reason);
            t.row(vec![
                mark,
                styled(BOLD, m.clone.clone()),
                styled(MAGENTA, m.branch.clone().unwrap_or_else(|| "(detached)".into())),
                why,
                // Only what could go is measured.
                match m.verdict {
                    Verdict::Keep => cell(String::new()),
                    _ => cell(clove_core::util::human_bytes(m.own_bytes)),
                },
            ]);
        }
        if !checks.is_empty() {
            t.print();
        }
        if !worktrees.is_empty() {
            eprintln!(
                "\n{}",
                paint(
                    DIM,
                    "other git worktrees (removed with `git worktree remove`, never forced)"
                )
            );
            let mut t = Table::new(&["", "NAME", "BRANCH", "WHY", "PATH"]);
            for m in &worktrees {
                let (mark, why) = verdict_cells(m.verdict, &m.reason);
                t.row(vec![
                    mark,
                    cell(m.name.clone()),
                    styled(MAGENTA, m.branch.clone().unwrap_or_else(|| "(detached)".into())),
                    why,
                    styled(DIM, tilde(&m.path)),
                ]);
            }
            t.print();
        }
    }
    let freed: u64 = go.iter().map(|m| m.own_bytes).sum();
    let mut confirmed = a.apply;
    if go.is_empty() && go_wt.is_empty() {
        if !ctx.json {
            eprintln!("\nnothing to prune");
        }
    } else if !a.apply && !ctx.json {
        let mut parts = vec![];
        if !go.is_empty() {
            parts.push(format!(
                "{} clone{} ({})",
                go.len(),
                plural(go.len()),
                clove_core::util::human_bytes(freed)
            ));
        }
        if !go_wt.is_empty() {
            parts.push(format!("{} git worktree{}", go_wt.len(), plural(go_wt.len())));
        }
        let n = go.len() + go_wt.len();
        let what = format!(
            "{} and {}",
            parts.join(" and "),
            if n == 1 { "its branch" } else { "their branches" }
        );
        if ctx.interactive() {
            confirmed = ask(&format!("Remove {what}?"), &[], false)?;
        } else {
            eprintln!("\n{what} can go: {}", paint(BOLD, "clove prune --apply"));
        }
    }
    let mut removed = vec![];
    let mut removed_worktrees = vec![];
    if confirmed {
        // The shell's cwd keeps a volume busy: leave first, then prune again.
        let cwd = std::env::current_dir().ok();
        let inside = go.iter().any(|m| {
            cwd.as_ref()
                .is_some_and(|d| d.starts_with(c.clone_mount(&m.clone)))
        });
        if inside {
            if shell::request_cd_then(&c.root, &["prune".to_string(), "--apply".to_string()]) {
                eprintln!("{}", paint(DIM, "pruning after leaving this clone"));
                return Ok(());
            }
            bail!("you are inside a clone to prune; cd out first (or set up `clove shell-init`)");
        }
        for m in &go {
            if !ctx.json {
                eprintln!("{} {}", paint(MAGENTA, "−"), paint(BOLD, &m.clone));
            }
            let opts = clove_core::prune::prune_options(clove_core::history::By::Prune, &m.reason);
            match c.remove(&m.clone, &opts, ctx.reporter()) {
                Ok(()) => removed.push(m.clone.clone()),
                Err(e) => eprintln!("{} kept {}: {e:#}", paint(YELLOW, "!"), m.clone),
            }
        }
        for m in &go_wt {
            if !ctx.json {
                eprintln!(
                    "{} {} {}",
                    paint(MAGENTA, "−"),
                    paint(BOLD, &m.name),
                    paint(DIM, "(git worktree)")
                );
            }
        }
        // Failures come back in `kept`, printed below.
        let (gone, kept) = c.remove_merged_worktrees(&worktrees, &Silent);
        for k in &kept {
            if !ctx.json {
                eprintln!("{} {k}", paint(YELLOW, "!"));
            }
        }
        if std::env::current_dir().is_ok_and(|d| gone.iter().any(|g| d.starts_with(g))) {
            shell::request_cd(&c.root);
        }
        removed_worktrees = gone;
    }
    if ctx.json {
        return output::emit(&output::Prune {
            checks: &checks,
            worktrees: &worktrees,
            warning: &warning,
            removed,
            removed_worktrees,
        });
    }
    Ok(())
}

fn verdict_cells(v: Verdict, reason: &str) -> ((String, usize), (String, usize)) {
    match v {
        Verdict::Prune => (styled(GREEN, "✓"), styled(GREEN, reason)),
        Verdict::Review => (styled(YELLOW, "!"), styled(YELLOW, reason)),
        Verdict::Keep => (styled(DIM, "·"), styled(DIM, reason)),
    }
}

pub fn gc(ctx: &Ctx, a: &GcArgs) -> Result<()> {
    let c = ctx.repo()?;
    let actions = c.gc(a.apply)?;
    if ctx.json {
        return output::emit(&output::Gc {
            applied: a.apply,
            actions: &actions,
        });
    }
    if actions.is_empty() {
        eprintln!("{} nothing to clean", paint(GREEN, "✓"));
    }
    let mark = if a.apply {
        paint(GREEN, "✓")
    } else {
        paint(DIM, "·")
    };
    for x in &actions {
        eprintln!("  {mark} {x}");
    }
    if !a.apply && !actions.is_empty() {
        eprintln!("\nrun {} to clean these up", paint(BOLD, "clove gc --apply"));
    }
    Ok(())
}

pub fn log(ctx: &Ctx, a: &LogArgs) -> Result<()> {
    let repos = ctx.targets(a.all_repos)?;
    let mut rows: Vec<(String, clove_core::history::Removed)> = repos
        .iter()
        .flat_map(|c| c.history().into_iter().map(|e| (c.name.clone(), e)))
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.1.at));
    rows.truncate(a.limit);
    if ctx.json {
        let v: Vec<_> = rows
            .iter()
            .map(|(repo, e)| output::LogEntry {
                removed: e,
                repo,
                restore: e.restore(),
                restore_clone: restore_clone(&repos, repo, e),
            })
            .collect();
        return output::emit(&v);
    }
    if rows.is_empty() {
        eprintln!("nothing removed yet");
        return Ok(());
    }
    let now = clove_core::util::now_unix();
    let mut head = vec!["WHEN", "WHAT", "NAME", "BRANCH", "WHY", "GET IT BACK"];
    if a.all_repos {
        head.insert(2, "REPO");
    }
    let mut t = Table::new(&head);
    for (repo, e) in &rows {
        let what = match e.by {
            clove_core::history::By::AutoPrune => styled(YELLOW, e.by.label()),
            _ => cell(e.by.label()),
        };
        let mut name = e.name.clone();
        if e.kind == clove_core::history::Kind::Worktree {
            name.push_str(" (git worktree)");
        }
        let mut row = vec![
            styled(DIM, clove_core::history::ago(now.saturating_sub(e.at))),
            what,
            styled(BOLD, name),
            styled(MAGENTA, e.branch.clone().unwrap_or_else(|| "(detached)".into())),
            cell(e.reason.clone().unwrap_or_default()),
            match restore_clone(&repos, repo, e) {
                Some(cmd) => styled(GREEN, cmd),
                None => styled(
                    DIM,
                    e.restore().unwrap_or_else(|| {
                        if e.branch_deleted || e.branch.is_none() {
                            String::new()
                        } else {
                            "branch kept".into()
                        }
                    }),
                ),
            },
        ];
        if a.all_repos {
            row.insert(2, cell(repo.clone()));
        }
        t.row(row);
    }
    t.print();
    Ok(())
}

/// `clove restore <name>` while the clone is still in the trash: by name
/// for its newest entry, else by entry id.
fn restore_clone(repos: &[Clove], repo: &str, e: &clove_core::history::Removed) -> Option<String> {
    let id = e.trash.as_deref()?;
    let c = repos.iter().find(|c| c.name == repo)?;
    if !c.in_trash(id) {
        return None;
    }
    let newest = c.find_trashed(&e.name).is_ok_and(|t| t.id == id);
    let mut cmd = format!("clove restore {}", if newest { &e.name } else { id });
    if repos.len() > 1 {
        cmd = format!(
            "clove -C {} restore {}",
            tilde(&c.root),
            &cmd["clove restore ".len()..]
        );
    }
    Some(cmd)
}

pub fn watch_prs(ctx: &Ctx, a: &WatchPrsArgs) -> Result<()> {
    if a.all_repos {
        heal_service();
    }
    for c in &ctx.targets(a.all_repos)? {
        match c.watch_prs(ctx.reporter()) {
            Ok(gone) => after_prune(c, Some(gone), ctx.json),
            Err(e) => eprintln!("{} {}: {e:#}", paint(RED, "error:"), c.name),
        }
    }
    Ok(())
}

/// Hidden; `rm` starts it in the background for clones it couldn't remove yet.
pub fn remove_pending(ctx: &Ctx) -> Result<()> {
    let twelve_hours = std::time::Duration::from_secs(12 * 3600);
    ctx.repo()?.wait_and_remove_pending(twelve_hours, &Silent)
}

/// Reports what auto-prune removed, and starts the waiter for clones it
/// only marked (held by an open TUI or app; they go once let go).
pub fn after_prune(c: &Clove, gone: Option<Vec<String>>, json: bool) {
    if let Some(gone) = gone.filter(|g| !g.is_empty() && !json) {
        eprintln!("{} auto-pruned {}", paint(GREEN, "✓"), gone.join(", "));
    }
    if !c.pending_removals().is_empty() {
        c.spawn_pending_waiter();
    }
}

/// When the PR cache is older than a few minutes, refresh it in a detached
/// process so the next `clove ls` shows merges other tools made.
pub fn maybe_background_pr_check(c: &Clove) {
    // A waiter that died (reboot) is restarted by the next command.
    if !c.pending_removals().is_empty() {
        c.spawn_pending_waiter();
    }
    let fresh = c
        .prune_cache()
        .is_some_and(|p| clove_core::util::now_unix().saturating_sub(p.checked_at) < 300);
    let nothing = c.clone_names().map(|n| n.is_empty()).unwrap_or(true)
        && c.other_worktrees(false).map(|w| w.is_empty()).unwrap_or(true);
    if fresh || nothing {
        return;
    }
    let Ok(exe) = clove_core::service::cli_exe() else {
        return;
    };
    use std::os::unix::process::CommandExt;
    let _ = std::process::Command::new(exe)
        .arg("-C")
        .arg(&c.root)
        .arg("check-prs")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn();
}
