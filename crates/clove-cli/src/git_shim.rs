//! trove installed as `git` (a link named `git` ahead of the real one on
//! PATH). In a repo whose golden worktree is its main checkout,
//! `git worktree add <path under the clone root>` makes a clone and
//! `git worktree remove` of a clone moves it to the trash, so every tool that
//! makes worktrees with git (T3, Claude Code hooks, agents) gets clones without
//! knowing about trove. Everything else, and any form of those two commands
//! this doesn't handle exactly as git would, runs the real git unchanged.

use anstream::eprintln;
use clove_core::{Clove, Event, NewOptions, RemoveOptions, git};
use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Whether this process was started as `git`.
pub fn invoked_as_git() -> bool {
    std::env::args_os()
        .next()
        .and_then(|a| Path::new(&a).file_name().map(|n| n == "git"))
        .unwrap_or(false)
}

pub fn run() -> ! {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if std::env::var_os("TROVE_GIT_SHIM_OFF").is_none()
        && let Some(code) = intercept(&args)
    {
        std::process::exit(code);
    }
    exec_real(&args)
}

fn exec_real(args: &[OsString]) -> ! {
    let bin = real_git();
    let err = Command::new(&bin).arg0("git").args(args).exec();
    eprintln!("trove: cannot run {}: {err}", bin.display());
    std::process::exit(127)
}

/// The git to run. macOS's `/usr/bin/git` is a launcher that asks xcrun for
/// the developer directory on every call (~7 ms): the binary it would run is
/// cached once in `~/.cache/trove/git`, so git through trove is faster than
/// without it. Any other git on PATH (Homebrew, nix) runs as found.
fn real_git() -> PathBuf {
    let found = git::real_bin().unwrap_or_else(|| PathBuf::from("/usr/bin/git"));
    if !cfg!(target_os = "macos") || found != Path::new("/usr/bin/git") {
        return found;
    }
    let Some(home) = std::env::var_os("HOME") else {
        return found;
    };
    let cache = Path::new(&home).join(".cache/trove/git");
    if let Ok(p) = std::fs::read_to_string(&cache) {
        let p = PathBuf::from(p.trim());
        if p.is_file() {
            return p;
        }
    }
    let Ok(out) = Command::new(&found).arg("--exec-path").output() else {
        return found;
    };
    let dir = String::from_utf8_lossy(&out.stdout).trim().to_string();
    match Path::new(&dir).join("git").canonicalize() {
        Ok(real) if out.status.success() && real.is_file() => {
            let _ = std::fs::create_dir_all(cache.parent().unwrap_or(Path::new("/")));
            let _ = std::fs::write(&cache, real.to_string_lossy().as_bytes());
            real
        }
        _ => found,
    }
}

/// Some(exit code) when trove handled the command; None to run the real git.
fn intercept(args: &[OsString]) -> Option<i32> {
    let args: Vec<&str> = args.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
    let mut cwd = std::env::current_dir().ok()?;
    let mut i = 0;
    while let Some(a) = args.get(i) {
        match *a {
            "-C" => {
                cwd = cwd.join(args.get(i + 1)?);
                i += 2;
            }
            "-c" => i += 2,
            "--no-pager" | "--no-optional-locks" => i += 1,
            _ if a.starts_with('-') => return None,
            _ => break,
        }
    }
    if args.get(i) != Some(&"worktree") {
        return None;
    }
    let rest = &args[i + 2.min(args.len() - i)..];
    match args.get(i + 1) {
        Some(&"add") => add(&cwd, rest),
        Some(&"remove") => remove(&cwd, rest),
        _ => None,
    }
}

/// The repo at `cwd`, when it is a trove repo with checkout clones.
fn checkout_repo(cwd: &Path) -> Option<Clove> {
    let c = Clove::discover(cwd).ok()?;
    c.record().ok()??.backend.is_checkout().then_some(c)
}

fn absolute(cwd: &Path, p: &str) -> PathBuf {
    let p = cwd.join(p);
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

fn commit(cwd: &Path, rev: &str) -> Option<String> {
    git::out(
        cwd,
        &["rev-parse", "--verify", "--quiet", &format!("{rev}^{{commit}}")],
    )
    .ok()
    .filter(|s| !s.is_empty())
}

fn has_ref(cwd: &Path, r: &str) -> bool {
    git::out(cwd, &["rev-parse", "--verify", "--quiet", r]).is_ok_and(|s| !s.is_empty())
}

fn add(cwd: &Path, rest: &[&str]) -> Option<i32> {
    let (mut new_branch, mut detach, mut lock, mut reason, mut quiet) = (None, false, false, None, false);
    let mut pos: Vec<&str> = vec![];
    let mut it = rest.iter();
    while let Some(&a) = it.next() {
        match a {
            "--" => pos.extend(it.by_ref().copied()),
            "-b" => new_branch = Some(*it.next()?),
            "-d" | "--detach" => detach = true,
            "--lock" => lock = true,
            "--reason" => reason = Some(*it.next()?),
            _ if a.starts_with("--reason=") => reason = Some(&a["--reason=".len()..]),
            "-q" | "--quiet" => quiet = true,
            "-f" | "--force" | "--checkout" | "--no-track" => {}
            _ if a.starts_with('-') => return None,
            _ => pos.push(a),
        }
    }
    let (path, start) = match pos.as_slice() {
        [p] => (*p, None),
        [p, s] => (*p, Some(*s)),
        _ => return None,
    };
    let c = checkout_repo(cwd)?;
    let path = absolute(cwd, path);
    let parent = path.parent()?.canonicalize().ok()?;
    if c.clone_root().canonicalize().ok()? != parent {
        return None;
    }
    let name = path.file_name()?.to_str()?.to_string();
    if clove_core::repo::sanitize_name(&name) != name || c.clone_meta(&name).ok()?.is_some() || path.exists()
    {
        return None;
    }
    let head = || commit(cwd, "HEAD");
    let local = |b: &str| has_ref(cwd, &format!("refs/heads/{b}"));
    // The same choices `git worktree add` makes.
    let (branch, base, detach) = match (new_branch, start, detach) {
        (Some(b), _, _) if local(b) => return None,
        (Some(b), s, _) => (Some(b.to_string()), s.map(str::to_string).or_else(head)?, false),
        (None, s, true) => (None, s.map(str::to_string).or_else(head)?, true),
        (None, Some(s), false) if local(s) || has_ref(cwd, &format!("refs/remotes/origin/{s}")) => {
            (Some(s.to_string()), c.config.base.clone(), false)
        }
        (None, Some(s), false) => (None, commit(cwd, s)?, true),
        (None, None, false) if local(&name) => (Some(name.clone()), c.config.base.clone(), false),
        (None, None, false) => (Some(name.clone()), head()?, false),
    };
    let opts = NewOptions {
        branch,
        base: Some(base),
        name: Some(name),
        detach,
        fetch: Some(false),
        ..Default::default()
    };
    if !quiet {
        eprintln!("Preparing worktree (trove clone of {})", c.root.display());
    }
    let warn = |e: Event| {
        if let Event::Warn { message } = &e {
            eprintln!("trove: {message}");
        }
    };
    match c.new_clone(&opts, &warn) {
        Ok(info) => {
            c.spawn_spare_fill();
            if lock {
                let mut args = vec!["worktree", "lock"];
                if let Some(r) = reason {
                    args.extend(["--reason", r]);
                }
                let p = info.path.to_string_lossy().to_string();
                args.push(&p);
                if let Err(e) = git::run_ok(cwd, &args) {
                    eprintln!("trove: {e:#}");
                }
            }
            Some(0)
        }
        Err(e) => {
            eprintln!("trove: could not make a clone ({e:#}); running git worktree add");
            None
        }
    }
}

fn remove(cwd: &Path, rest: &[&str]) -> Option<i32> {
    let mut force = 0;
    let mut pos: Vec<&str> = vec![];
    let mut it = rest.iter();
    while let Some(&a) = it.next() {
        match a {
            "--" => pos.extend(it.by_ref().copied()),
            "-f" | "--force" => force += 1,
            _ if a.starts_with('-') => return None,
            _ => pos.push(a),
        }
    }
    let [path] = pos.as_slice() else { return None };
    let c = checkout_repo(cwd)?;
    let path = absolute(cwd, path).canonicalize().ok()?;
    let name = path.file_name()?.to_str()?.to_string();
    let meta = c.clone_meta(&name).ok()??;
    if meta.path.canonicalize().ok()? != path {
        return None;
    }
    // Locked: git refuses without a second --force; let it say so.
    if c.clone_admin(&name).join("locked").exists() && force < 2 {
        return None;
    }
    let opts = RemoveOptions {
        force: force > 0,
        by: clove_core::history::By::Git,
        ..Default::default()
    };
    match c.remove(&name, &opts, &clove_core::Silent) {
        Ok(()) => Some(0),
        Err(e) if force == 0 && c.clone_meta(&name).ok().flatten().is_some() => {
            eprintln!(
                "fatal: '{}' contains modified or untracked files, use --force to delete it ({e:#})",
                path.display()
            );
            Some(128)
        }
        Err(e) => {
            eprintln!("trove: {e:#}");
            Some(1)
        }
    }
}
