//! The background service: remount clones at login; refresh stale golden
//! images when a repo's base is fetched (FETCH_HEAD changes) and on a slow
//! timer otherwise; check the clones' PRs every minute. launchd agents on
//! macOS, systemd user units on Linux.

#[cfg(target_os = "macos")]
mod launchd;
#[cfg(target_os = "linux")]
mod systemd;

#[cfg(target_os = "macos")]
use launchd as platform;
pub use platform::installed;

/// The service's PR watcher is installed (it came after the first two
/// agents, so a service from an older clove lacks it until synced).
pub fn watches_prs() -> bool {
    !disabled() && platform::watches_prs()
}

/// Every agent or unit with whether it is installed, for `service status`.
pub fn status() -> Vec<(String, bool)> {
    let mut v = installed();
    v.push((platform::PRS_LABEL.to_string(), platform::watches_prs()));
    v
}
#[cfg(target_os = "linux")]
use systemd as platform;

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// `CLOVE_NO_SERVICE=1`: a dev or demo run (its own `CLOVE_HOME`, a debug
/// build) must not rewrite the real service, run the installed CLI, or brew.
pub fn disabled() -> bool {
    crate::util::env_flag("CLOVE_NO_SERVICE")
}

fn skip(what: &str) {
    eprintln!("clove: CLOVE_NO_SERVICE is set, skipping service {what}");
}

/// Installs (or rewrites) the agents. A no-op under `CLOVE_NO_SERVICE`.
pub fn install(every: u64) -> Result<Vec<PathBuf>> {
    if disabled() {
        skip("install");
        return Ok(vec![]);
    }
    platform::install(every)
}

/// Rewrites an installed service for the known repos. A no-op under `CLOVE_NO_SERVICE`.
pub fn sync() -> Result<bool> {
    if disabled() {
        skip("sync");
        return Ok(false);
    }
    platform::sync()
}

/// A no-op under `CLOVE_NO_SERVICE`.
pub fn uninstall() -> Result<Vec<PathBuf>> {
    if disabled() {
        skip("uninstall");
        return Ok(vec![]);
    }
    let removed = platform::uninstall()?;
    unstage();
    Ok(removed)
}

/// Default fallback poll, for repos nobody fetches in.
pub const DEFAULT_EVERY: u64 = 4 * 3600;

/// What `install` sets up, for prompts.
pub const AGENTS: &str = if cfg!(target_os = "macos") {
    "three launchd agents"
} else {
    "systemd user units"
};

/// The `clove` CLI the agents run. From the CLI that is itself. From the app,
/// whose binary takes no CLI arguments, it is the CLI on PATH or in the usual
/// Homebrew and cargo places.
pub fn cli_exe() -> Result<PathBuf> {
    if disabled() {
        anyhow::bail!("CLOVE_NO_SERVICE is set: not running the installed clove CLI");
    }
    // Through a link named `git` (the git shim), the program is still trove.
    let me = std::env::current_exe()?;
    let me = me.canonicalize().unwrap_or(me);
    // The service's own copy is not the installed CLI: it lags an upgrade
    // until the next sync.
    if me.file_name().is_some_and(|n| n == "trove") && !is_service_exe(&me) {
        return Ok(stable(&me));
    }
    let home = crate::util::home();
    crate::util::which("trove")
        .into_iter()
        .chain(
            [
                "/opt/homebrew/bin/trove",
                "/usr/local/bin/trove",
                "/home/linuxbrew/.linuxbrew/bin/trove",
            ]
            .map(PathBuf::from),
        )
        .chain([home.join(".local/bin/trove"), home.join(".cargo/bin/trove")])
        .find(|p| p.is_file())
        .map(|p| stable(&p))
        .context("the service runs the trove CLI, and none was found on PATH")
}

/// A path that survives upgrades: Homebrew's `<prefix>/bin/clove` link, not
/// the versioned `<prefix>/Cellar/clove/<version>/bin/clove` it points to,
/// which `brew upgrade` deletes.
fn stable(p: &Path) -> PathBuf {
    let real = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let s = real.to_string_lossy();
    if let Some((prefix, _)) = s.split_once("/Cellar/clove/") {
        let link = Path::new(prefix).join("bin/clove");
        if link.is_file() {
            return link;
        }
    }
    real
}

/// The copy of the CLI the agents run (macOS). macOS keys a bare binary's
/// folder grants (Documents, where repos often live) on its path, and
/// Homebrew's real path changes with every version, so the agents run this
/// fixed copy instead and the grant carries over (the signature's identifier
/// and team are the same in every release).
pub fn service_exe() -> PathBuf {
    crate::state_home().join("bin/trove")
}

/// Where the copy came from, to notice an upgrade made without a sync.
fn source_note() -> PathBuf {
    crate::state_home().join("bin/trove.source")
}

fn is_service_exe(p: &Path) -> bool {
    let canon = |p: &Path| p.canonicalize().ok();
    canon(p).is_some_and(|me| Some(me) == canon(&service_exe()))
}

/// Copies the installed CLI to [`service_exe`] when it changed, and returns
/// the copy's path.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn stage_exe() -> Result<PathBuf> {
    let src = cli_exe()?.canonicalize()?;
    stage(&src, &service_exe(), &source_note())?;
    Ok(service_exe())
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn stage(src: &Path, dst: &Path, note: &Path) -> Result<()> {
    let src_s = src.to_string_lossy();
    let same = std::fs::read_to_string(note).is_ok_and(|n| n.trim() == src_s);
    if same && dst.is_file() {
        return Ok(());
    }
    std::fs::create_dir_all(dst.parent().context("service bin dir")?)?;
    // A new file renamed into place: the old copy may be running, and
    // rewriting a running binary in place gets it killed.
    let tmp = dst.with_extension("new");
    std::fs::copy(src, &tmp).with_context(|| format!("copy {}", src.display()))?;
    std::fs::rename(&tmp, dst)?;
    std::fs::write(note, src_s.as_bytes())?;
    Ok(())
}

/// The installed service is behind the installed CLI: it lacks the PR
/// watcher, or runs something other than a current copy of the CLI (it was
/// written by an older clove, which ran Homebrew's link), or the CLI was
/// upgraded since without a sync (plain `brew upgrade`, or an older
/// clove's `upgrade`, whose sync ran its own old code). Agents check this
/// and have the new CLI resync once they exit.
pub fn stale() -> bool {
    if disabled() || !installed().iter().all(|(_, on)| *on) {
        return false;
    }
    let Some(src) = cli_exe().ok().and_then(|p| p.canonicalize().ok()) else {
        return false;
    };
    let note = std::fs::read_to_string(source_note()).ok();
    needs_sync(
        platform::watches_prs(),
        platform::runs(&service_exe()),
        note.as_deref(),
        &src,
    )
}

/// [`stale`] on its inputs: whether the PR watcher is installed (it came
/// after the first two agents), whether the agents run the copy (None where
/// there is no copy, on Linux), what the copy was made from, and the CLI now.
fn needs_sync(prs: bool, runs_copy: Option<bool>, note: Option<&str>, src: &Path) -> bool {
    if !prs {
        return true;
    }
    match runs_copy {
        None => false,
        Some(false) => true,
        Some(true) => note.map(str::trim) != Some(&*src.to_string_lossy()),
    }
}

/// Removes the copy and its note.
fn unstage() {
    let _ = std::fs::remove_file(service_exe());
    let _ = std::fs::remove_file(source_note());
}

/// FETCH_HEAD of every repo clove knows: git rewrites it on each fetch and pull.
fn watch_paths() -> Vec<PathBuf> {
    crate::known_repos()
        .into_iter()
        .filter_map(|r| crate::Clove::open(&r.root).ok())
        .map(|c| c.common_dir.join("FETCH_HEAD"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_sync_on_an_old_service_or_an_upgraded_cli() {
        let v30 = Path::new("/opt/homebrew/Cellar/clove/0.1.30/bin/clove");
        let v31 = Path::new("/opt/homebrew/Cellar/clove/0.1.31/bin/clove");
        let note = Some("/opt/homebrew/Cellar/clove/0.1.30/bin/clove\n");
        assert!(
            needs_sync(true, Some(false), None, v31),
            "agents written by an older clove"
        );
        assert!(!needs_sync(true, Some(true), note, v30), "copy is current");
        assert!(
            needs_sync(true, Some(true), note, v31),
            "brew upgrade without a sync"
        );
        assert!(needs_sync(true, Some(true), None, v30), "copy with no note");
        assert!(!needs_sync(true, None, None, v31), "no copy on this platform");
        assert!(needs_sync(false, Some(true), note, v30), "no PR watcher yet");
        assert!(needs_sync(false, None, None, v31), "no PR watcher yet, on Linux");
    }

    #[test]
    fn stage_copies_once_per_source_and_replaces_by_rename() {
        let t = tempfile::tempdir().unwrap();
        let (src, dst, note) = (
            t.path().join("v1"),
            t.path().join("bin/clove"),
            t.path().join("bin/clove.source"),
        );
        std::fs::write(&src, "one").unwrap();
        stage(&src, &dst, &note).unwrap();
        assert_eq!(std::fs::read_to_string(&dst).unwrap(), "one");
        assert_eq!(std::fs::read_to_string(&note).unwrap(), src.to_string_lossy());
        // Same source: left alone, even if the bytes changed under it.
        let ino = |p: &Path| std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(p).unwrap());
        let before = ino(&dst);
        std::fs::write(&src, "one!").unwrap();
        stage(&src, &dst, &note).unwrap();
        assert_eq!(ino(&dst), before);
        // A new source lands as a new file, so a running copy keeps its pages.
        let v2 = t.path().join("v2");
        std::fs::write(&v2, "two").unwrap();
        stage(&v2, &dst, &note).unwrap();
        assert_eq!(std::fs::read_to_string(&dst).unwrap(), "two");
        assert_ne!(ino(&dst), before);
        assert!(!dst.with_extension("new").exists());
    }

    #[test]
    fn a_homebrew_install_runs_through_the_bin_link() {
        let t = tempfile::tempdir().unwrap();
        let cellar = t.path().join("Cellar/clove/0.1.14/bin");
        std::fs::create_dir_all(&cellar).unwrap();
        std::fs::write(cellar.join("clove"), "").unwrap();
        std::fs::create_dir_all(t.path().join("bin")).unwrap();
        std::os::unix::fs::symlink(cellar.join("clove"), t.path().join("bin/clove")).unwrap();
        let link = t.path().canonicalize().unwrap().join("bin/clove");
        assert_eq!(stable(&cellar.join("clove")), link);
        assert_eq!(stable(&t.path().join("bin/clove")), link);
        // Anything else stays where it is.
        let other = t.path().join("dev/clove");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(&other, "").unwrap();
        assert_eq!(stable(&other), other.canonicalize().unwrap());
    }
}
