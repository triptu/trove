//! `git` for PATH: a link named `git` to this small program, ahead of the
//! real git. It starts in about a millisecond and runs the real git directly,
//! except for `git worktree add` and `git worktree remove`, which it hands to
//! trove (also as `git`), so tools that make worktrees with git get clones.
//! trove decides whether it can; anything else goes to the real git.
//!
//! macOS's `/usr/bin/git` asks xcrun for the developer directory on every call
//! (~7 ms); the binary it runs is cached in `~/.cache/trove/git`, so git
//! through this is faster than without it.

use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let me = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok());
    if std::env::var_os("TROVE_GIT_SHIM_OFF").is_none()
        && wants_trove(&args)
        && let Some(trove) = me
            .as_ref()
            .and_then(|m| Some(m.parent()?.join("trove")))
            .filter(|t| t.is_file())
    {
        exec(&trove, &args);
    }
    exec(&real_git(me.as_deref()), &args);
}

fn exec(bin: &Path, args: &[OsString]) -> ! {
    let err = Command::new(bin).arg0("git").args(args).exec();
    eprintln!("trove-git: cannot run {}: {err}", bin.display());
    std::process::exit(127)
}

/// `[global options] worktree (add|remove) ...`
fn wants_trove(args: &[OsString]) -> bool {
    let mut i = 0;
    while let Some(a) = args.get(i).and_then(|a| a.to_str()) {
        match a {
            "-C" | "-c" => i += 2,
            "--no-pager" | "--no-optional-locks" => i += 1,
            "worktree" => {
                return matches!(args.get(i + 1).and_then(|a| a.to_str()), Some("add" | "remove"));
            }
            _ => return false,
        }
    }
    false
}

fn is_us(p: &Path, me: Option<&Path>) -> bool {
    let c = p.canonicalize().ok();
    c.as_deref() == me
        || c.as_deref()
            .and_then(Path::file_name)
            .is_some_and(|n| n == "trove" || n == "trove-git")
}

fn real_git(me: Option<&Path>) -> PathBuf {
    let found = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .map(|d| d.join("git"))
        .find(|p| p.is_file() && !is_us(p, me))
        .unwrap_or_else(|| PathBuf::from("/usr/bin/git"));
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
            if let Some(parent) = cache.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&cache, real.to_string_lossy().as_bytes());
            real
        }
        _ => found,
    }
}
