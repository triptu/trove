use crate::util::{output, run};
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The git binary to run. On macOS, `/usr/bin/git` is a launcher that asks
/// xcrun for the developer directory on every call: ~8 ms of a ~12 ms git
/// call, and `clove new` makes dozens. Its exec path holds the real binary,
/// so ask once and run that. Any other git (Homebrew, nix) runs as found.
pub(crate) fn bin() -> &'static Path {
    static BIN: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BIN.get_or_init(|| resolve_bin().unwrap_or_else(|| PathBuf::from("git")))
}

/// The first `git` on PATH that isn't this program (trove answers as `git`
/// when installed under that name; see the CLI's git shim).
pub fn real_bin() -> Option<PathBuf> {
    let me = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok());
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join("git"))
        .filter(|p| p.is_file())
        .find(|p| {
            let c = p.canonicalize().ok();
            (me.is_none() || c != me)
                && !c
                    .as_deref()
                    .and_then(Path::file_name)
                    .is_some_and(|n| n == "trove" || n == "trove-git")
        })
}

fn resolve_bin() -> Option<PathBuf> {
    let first = real_bin()?;
    if !cfg!(target_os = "macos") || first != Path::new("/usr/bin/git") {
        return Some(first);
    }
    let out = Command::new(&first).arg("--exec-path").output().ok()?;
    let dir = String::from_utf8(out.stdout).ok()?;
    let real = Path::new(dir.trim()).join("git").canonicalize().ok()?;
    real.is_file().then_some(real)
}

/// `git -C <dir>` with locale and pager pinned so output is parseable.
pub fn cmd(dir: &Path) -> Command {
    let mut c = Command::new(bin());
    // Preloading stats the index from up to 20 threads; on APFS they contend
    // in the kernel and a status costs ~10x the CPU for the same wall time.
    // A repo with core.fsmonitor on would start a daemon in every clone
    // clove looks at; it holds the volume open, so the clone can't go.
    c.args(["-c", "core.preloadIndex=false", "-c", "core.fsmonitor=false"]);
    c.arg("-C").arg(dir);
    c.env("LC_ALL", "C").env("GIT_TERMINAL_PROMPT", "0");
    c
}

pub fn out(dir: &Path, args: &[&str]) -> Result<String> {
    run(cmd(dir).args(args))
}

pub(crate) fn ok(dir: &Path, args: &[&str]) -> bool {
    cmd(dir)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn run_ok(dir: &Path, args: &[&str]) -> Result<()> {
    output(cmd(dir).args(args)).map(|_| ())
}

/// Absolute path of the shared `.git` directory for any worktree of a repo.
pub(crate) fn common_dir(dir: &Path) -> Result<PathBuf> {
    let s = out(dir, &["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
    Ok(PathBuf::from(s))
}

pub(crate) fn head_commit(dir: &Path) -> Result<String> {
    out(dir, &["rev-parse", "HEAD"])
}

/// The commit a revision names, or None when it names none.
pub(crate) fn commit_of(dir: &Path, rev: &str) -> Option<String> {
    out(
        dir,
        &["rev-parse", "--verify", "--quiet", &format!("{rev}^{{commit}}")],
    )
    .ok()
}

/// Whether anything under any of `paths` differs between two commits: one
/// git call that lets the per-path checks after it be skipped. Same commit,
/// no call at all.
pub(crate) fn any_changed(dir: &Path, a: &str, b: &str, paths: &[&str]) -> bool {
    if paths.is_empty() {
        return false;
    }
    // Pathspec magic (`:!docs`, `:(glob)…`) from one step would apply to every
    // other step's paths here: say "changed" and let the per-path checks decide.
    if paths.iter().any(|p| p.starts_with(':')) {
        return true;
    }
    let mut args = vec!["diff", "--quiet", a, b, "--"];
    args.extend(paths);
    !ok(dir, &args)
}

/// Whether the repo runs a hook by this name (core.hooksPath respected).
pub(crate) fn has_hook(dir: &Path, name: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    out(dir, &["rev-parse", "--git-path", &format!("hooks/{name}")])
        .ok()
        .map(|p| dir.join(p))
        .and_then(|p| p.metadata().ok())
        .is_some_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

pub(crate) fn current_branch(dir: &Path) -> Option<String> {
    out(dir, &["symbolic-ref", "--quiet", "--short", "HEAD"]).ok()
}

pub(crate) fn ref_exists(dir: &Path, r: &str) -> bool {
    ok(
        dir,
        &["rev-parse", "--verify", "--quiet", &format!("{r}^{{commit}}")],
    )
}

pub(crate) fn has_remote(dir: &Path, remote: &str) -> bool {
    ok(dir, &["remote", "get-url", remote])
}

/// `origin/main` style default base: the remote's HEAD, else the main worktree's branch.
pub(crate) fn default_base(dir: &Path) -> String {
    use crate::memo::Dep;
    let g = dir.join(".git");
    let deps = [
        Dep::file(g.join("refs/remotes/origin/HEAD")),
        Dep::git_ref(&g, "origin/main"),
        Dep::git_ref(&g, "origin/master"),
        Dep::git_ref(&g, "HEAD"),
    ];
    crate::memo::get(&format!("default-base:{}", dir.display()), &deps, || {
        find_default_base(dir)
    })
}

fn find_default_base(dir: &Path) -> String {
    if let Ok(r) = out(
        dir,
        &["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"],
    ) {
        return r;
    }
    for b in ["origin/main", "origin/master"] {
        if ref_exists(dir, b) {
            return b.to_string();
        }
    }
    current_branch(dir).unwrap_or_else(|| "HEAD".into())
}

pub(crate) fn is_dirty(dir: &Path) -> Result<bool> {
    Ok(!out(dir, &["status", "--porcelain", "--untracked-files=normal"])?.is_empty())
}

/// The same answer as [`is_dirty`], faster on a big tree: the tracked-file
/// check and the untracked walk, split by top-level entry, run in parallel.
/// The untracked walk opens every directory, one at a time within a git
/// process (3 s of a 5 s status on a 36k-file, 79k-directory repo).
pub(crate) fn holds_work(dir: &Path) -> Result<bool> {
    use std::ffi::OsString;
    let status = ["status", "--porcelain", "--untracked-files=no"];
    let others = || -> Vec<OsString> {
        [
            "ls-files",
            "--others",
            "--exclude-standard",
            "--directory",
            "--no-empty-directory",
            "-z",
            "--",
        ]
        .map(OsString::from)
        .to_vec()
    };
    let mut jobs = vec![status.map(OsString::from).to_vec()];
    let mut files = others();
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let name = e.file_name();
        if name == ".git" {
            continue;
        }
        if e.file_type()?.is_dir() {
            let mut job = others();
            job.push(name);
            jobs.push(job);
        } else {
            files.push(name);
        }
    }
    if files.len() > others().len() {
        jobs.push(files);
    }
    let found = std::sync::atomic::AtomicBool::new(false);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let workers = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(2, 8)
        .min(jobs.len());
    std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                s.spawn(|| -> Result<()> {
                    use std::sync::atomic::Ordering::Relaxed;
                    while !found.load(Relaxed) {
                        let Some(job) = jobs.get(next.fetch_add(1, Relaxed)) else {
                            return Ok(());
                        };
                        // Names are paths, not patterns.
                        let out = output(cmd(dir).arg("--literal-pathspecs").args(job))?;
                        if !out.stdout.is_empty() {
                            found.store(true, Relaxed);
                        }
                    }
                    Ok(())
                })
            })
            .collect();
        handles
            .into_iter()
            .try_for_each(|h| h.join().map_err(|_| anyhow::anyhow!("dirty check panicked"))?)
    })?;
    Ok(found.into_inner())
}

pub(crate) fn count_commits(dir: &Path, range: &str) -> Option<u32> {
    out(dir, &["rev-list", "--count", range]).ok()?.parse().ok()
}

/// Splits `origin/main` into (`origin`, `main`) when the prefix is a remote.
pub(crate) fn split_remote_ref(dir: &Path, r: &str) -> Option<(String, String)> {
    let (remote, branch) = r.split_once('/')?;
    has_remote(dir, remote).then(|| (remote.to_string(), branch.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        run_ok(d, &["init", "--quiet", "--initial-branch=main"]).unwrap();
        std::fs::create_dir_all(d.join("a/docs")).unwrap();
        std::fs::write(d.join("a/x"), "1").unwrap();
        std::fs::write(d.join("a/docs/y"), "1").unwrap();
        let commit = |msg: &str| {
            run_ok(d, &["add", "-A"]).unwrap();
            run_ok(
                d,
                &[
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "-c",
                    "commit.gpgsign=false",
                    "commit",
                    "-qm",
                    msg,
                ],
            )
            .unwrap();
        };
        commit("one");
        std::fs::write(d.join("a/docs/y"), "2").unwrap();
        commit("two");
        t
    }

    #[test]
    fn any_changed_sees_one_diff_and_stands_aside_for_magic() {
        let t = repo();
        let d = t.path();
        assert!(any_changed(d, "HEAD~1", "HEAD", &["a"]));
        assert!(!any_changed(d, "HEAD~1", "HEAD", &["a/x"]));
        assert!(!any_changed(d, "HEAD", "HEAD", &["a"]), "same commit");
        assert!(!any_changed(d, "HEAD~1", "HEAD", &[]));
        // One step's exclusion must not hide another step's change.
        assert!(any_changed(d, "HEAD~1", "HEAD", &["a/x", ":!a/docs", "a/docs/y"]));
    }

    #[test]
    fn holds_work_agrees_with_git_status() {
        let t = repo();
        let d = t.path();
        let agree = |what: &str| {
            let want = is_dirty(d).unwrap();
            assert_eq!(holds_work(d).unwrap(), want, "{what}");
            want
        };
        std::fs::write(d.join(".gitignore"), "node_modules/\n*.log\n").unwrap();
        std::fs::create_dir_all(d.join("a/sub")).unwrap();
        std::fs::write(d.join("a/sub/.gitignore"), "local/\n").unwrap();
        std::fs::write(d.join(":odd *[name]"), "x").unwrap();
        run_ok(d, &["add", "-A"]).unwrap();
        run_ok(
            d,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "three",
            ],
        )
        .unwrap();
        assert!(!agree("clean"));

        let clean = |p: &str| {
            let p = d.join(p);
            if p.is_dir() {
                std::fs::remove_dir_all(p).unwrap();
            } else {
                std::fs::remove_file(p).unwrap();
            }
            assert!(!agree("clean again"));
        };
        for ignored in ["node_modules/pkg/x.js", "a/build.log", "a/sub/local/x", "top.log"] {
            let p = d.join(ignored);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "x").unwrap();
            assert!(!agree(ignored), "{ignored} is ignored");
        }
        std::fs::create_dir_all(d.join("empty/dir")).unwrap();
        assert!(!agree("an empty untracked dir is not work"));
        clean("empty");

        for untracked in [
            "new.txt",
            "a/new.txt",
            "a/sub/deep/new.rs",
            "fresh/x",
            ".hidden",
            "*",
        ] {
            let p = d.join(untracked);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "x").unwrap();
            assert!(agree(untracked), "{untracked} is untracked");
            clean(
                untracked
                    .split('/')
                    .next()
                    .filter(|f| *f != "a")
                    .unwrap_or(untracked),
            );
        }
        std::os::unix::fs::symlink("a", d.join("link")).unwrap();
        assert!(agree("an untracked symlink"));
        clean("link");

        std::fs::write(d.join("a/x"), "changed").unwrap();
        assert!(agree("an unstaged change"));
        run_ok(d, &["add", "a/x"]).unwrap();
        assert!(agree("a staged change"));
        run_ok(d, &["reset", "-q", "--hard"]).unwrap();
        std::fs::remove_file(d.join(":odd *[name]")).unwrap();
        assert!(agree("a deleted file"));
        run_ok(d, &["reset", "-q", "--hard"]).unwrap();
        assert!(!agree("clean at the end"));
    }

    #[test]
    fn has_hook_needs_an_executable_and_follows_hooks_path() {
        use std::os::unix::fs::PermissionsExt;
        let t = repo();
        let d = t.path();
        assert!(!has_hook(d, "post-checkout"));
        let hook = d.join(".git/hooks/post-checkout");
        std::fs::write(&hook, "#!/bin/sh\n").unwrap();
        assert!(!has_hook(d, "post-checkout"), "not executable");
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(has_hook(d, "post-checkout"));
        run_ok(d, &["config", "core.hooksPath", "elsewhere"]).unwrap();
        assert!(!has_hook(d, "post-checkout"), "core.hooksPath moves it");
    }
}
