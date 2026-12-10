//! Renaming a clone: its state folder, mount point, git registration and
//! records move to the new name, and the branch follows when it was named
//! after the clone and never pushed.
//!
//! The moves happen under the repo lock with a journal in the state folder.
//! A rename that fails midway puts everything back; one that was killed
//! midway is put back by the next rename or by `clove gc --apply`.

use crate::events::{Event, Reporter};
use crate::git;
use crate::ops::{admin_registration_matches, stop_daemons};
use crate::repo::{CloneInfo, CloneMeta, Clove, read_json, sanitize_name, write_json};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum BranchChoice {
    /// Rename it when it was named after the clone (`feat/x` for `feat-x`,
    /// or the generated name) and has no upstream; keep it otherwise.
    #[default]
    Auto,
    /// Never touch it.
    Keep,
    To(String),
}

#[derive(Debug, Clone, Default)]
pub struct RenameOptions {
    pub branch: BranchChoice,
    /// Rename even while processes use the clone. They keep running, but
    /// their working directory now has a path that no longer exists.
    pub force: bool,
    /// Processes not to count as users: the shell the CLI will `cd` to the
    /// new path afterwards.
    pub ignore_pids: Vec<i32>,
}

/// What a rename will do, worked out before anything moves.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RenamePlan {
    pub from: String,
    pub to: String,
    pub old_path: PathBuf,
    pub path: PathBuf,
    /// The branch checked out now (None when detached).
    pub branch: Option<String>,
    pub new_branch: Option<String>,
    /// Why the branch keeps its name, when the default would rename it.
    pub branch_note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Renamed {
    pub from: String,
    pub old_path: PathBuf,
    pub old_branch: Option<String>,
    pub branch_renamed: bool,
    /// Why the branch kept its name, when that wasn't asked for.
    pub branch_note: Option<String>,
    pub clone: CloneInfo,
}

/// In the repo's state folder while a rename is under way.
const JOURNAL: &str = "renaming.json";

#[derive(Debug, Serialize, Deserialize)]
struct Journal {
    from: String,
    to: String,
}

impl Clove {
    /// Checks a rename of `name` to `new` (sanitized like `clove new --name`)
    /// without changing anything.
    pub fn plan_rename(&self, name: &str, new: &str, opts: &RenameOptions) -> Result<RenamePlan> {
        let meta = self.clone_meta(name)?.ok_or_else(|| self.no_clone(name))?;
        let to = sanitize_name(new);
        if to.is_empty() {
            bail!("`{new}` can't be a clone name: use letters, digits, `.`, `_` and `-`");
        }
        let branch = self.clone_branch(name, &meta);
        if to == name && !matches!(opts.branch, BranchChoice::To(_)) {
            bail!("`{name}` already has that name");
        }
        if to != name {
            if self.clone_meta(&to)?.is_some() || self.clone_dir(&to).exists() {
                bail!("clone `{to}` already exists; pick another name");
            }
            if self.clone_admin(&to).exists() {
                bail!("Git worktree registration `clove-{to}` already exists; pick another name");
            }
            let mount = self.clone_mount(&to);
            if mount.exists() && std::fs::read_dir(&mount).map_or(true, |mut d| d.next().is_some()) {
                bail!("{} exists and is not empty; pick another name", mount.display());
            }
        }
        let admin = self.clone_admin(name);
        if !admin.is_dir() {
            bail!("`{name}` is unregistered from git; `clove gc --apply` removes it");
        }
        if let Some(op) = crate::update::operation(&admin) {
            bail!(
                "`{name}` is in the middle of a {}; finish it (`clove update --continue`) or abort it first",
                match op {
                    crate::update::Strategy::Rebase => "rebase",
                    crate::update::Strategy::Merge => "merge",
                }
            );
        }
        if self.clone_dir(name).join(crate::ops::PENDING_FILE).exists() {
            bail!("`{name}` is marked for removal once nothing uses it");
        }
        let (new_branch, branch_note) = match (&opts.branch, &branch) {
            (BranchChoice::Keep, _) => (None, None),
            (BranchChoice::To(b), None) => bail!("`{name}` is detached: there is no branch to rename to {b}"),
            (BranchChoice::To(b), Some(cur)) if b == cur => (None, None),
            (BranchChoice::To(b), Some(_)) => {
                if !git::ok(&self.root, &["check-ref-format", "--branch", b]) {
                    bail!("`{b}` is not a valid branch name");
                }
                if git::ref_exists(&self.root, &format!("refs/heads/{b}")) {
                    bail!("branch `{b}` already exists");
                }
                (Some(b.clone()), None)
            }
            (BranchChoice::Auto, None) => (None, None),
            (BranchChoice::Auto, Some(cur)) => self.auto_branch(name, cur, new, &to),
        };
        if to == name && new_branch.is_none() {
            bail!("`{name}` already has that name and branch");
        }
        Ok(RenamePlan {
            from: name.to_string(),
            old_path: meta.path.clone(),
            path: self.clone_worktree(&to),
            to,
            branch,
            new_branch,
            branch_note,
        })
    }

    /// The default: the branch follows a clone named after it, unless it was
    /// pushed (renaming would leave the remote branch and any PR behind).
    fn auto_branch(&self, name: &str, cur: &str, raw: &str, to: &str) -> (Option<String>, Option<String>) {
        if sanitize_name(cur) != name {
            return (None, None);
        }
        // `feat/login` keeps its slash as a branch; a name git refuses doesn't.
        let target =
            if sanitize_name(raw) == to && git::ok(&self.root, &["check-ref-format", "--branch", raw]) {
                raw.to_string()
            } else {
                to.to_string()
            };
        if target == cur {
            return (None, None);
        }
        let upstream = git::out(
            &self.root,
            &[
                "for-each-ref",
                "--format=%(upstream:short)",
                &format!("refs/heads/{cur}"),
            ],
        )
        .unwrap_or_default();
        let upstream = upstream.trim();
        let pushed = if !upstream.is_empty() {
            Some(upstream.to_string())
        } else if git::ref_exists(&self.root, &format!("refs/remotes/origin/{cur}")) {
            Some(format!("origin/{cur}"))
        } else {
            None
        };
        if let Some(remote) = pushed {
            let note =
                format!("kept branch {cur}: it was pushed ({remote}), and a rename would leave that behind");
            return (None, Some(note));
        }
        if git::ref_exists(&self.root, &format!("refs/heads/{target}")) {
            return (
                None,
                Some(format!("kept branch {cur}: a branch {target} already exists")),
            );
        }
        if !git::ok(&self.root, &["check-ref-format", "--branch", &target]) {
            return (
                None,
                Some(format!(
                    "kept branch {cur}: `{target}` is not a valid branch name"
                )),
            );
        }
        (Some(target), None)
    }

    /// The branch checked out in the clone, from its git registration (works
    /// unmounted), else the one it was made on.
    fn clone_branch(&self, name: &str, meta: &CloneMeta) -> Option<String> {
        let head = std::fs::read_to_string(self.clone_admin(name).join("HEAD")).unwrap_or_default();
        match head.trim().strip_prefix("ref: refs/heads/") {
            Some(b) => Some(b.to_string()),
            None if !head.trim().is_empty() => None,
            None => meta.branch.clone(),
        }
    }

    /// Renames clone `name` to `new`. Refuses while processes use it (they
    /// would lose their working directory), unless `force`.
    pub fn rename(&self, name: &str, new: &str, opts: &RenameOptions, r: &dyn Reporter) -> Result<Renamed> {
        // The worktree's `.git` file is inside the volume.
        self.mount(name)?;
        let lock = self.lock()?;
        self.recover_rename_locked()?;
        let plan = self.plan_rename(name, new, opts)?;
        let meta = self.clone_meta(name)?.ok_or_else(|| self.no_clone(name))?;
        if plan.to != plan.from {
            stop_daemons(&meta.path, &meta.mount);
            let users: Vec<String> = {
                let mut v: Vec<String> = crate::backend::users(&meta.mount)
                    .iter()
                    .filter(|u| !opts.ignore_pids.contains(&u.pid))
                    .map(crate::backend::describe)
                    .collect();
                v.sort();
                v.dedup();
                v
            };
            if !users.is_empty() {
                if !opts.force {
                    return Err(crate::error::Refusal::InUse {
                        clone: name.to_string(),
                        users,
                    }
                    .into());
                }
                r.event(Event::Warn {
                    message: format!(
                        "still in use by {}: they keep running in the old path",
                        users.join(", ")
                    ),
                });
            }
            self.move_clone(&plan, &meta)?;
        }
        drop(lock);

        let mut branch_note = plan.branch_note.clone();
        let mut branch_renamed = false;
        if let (Some(old), Some(new_branch)) = (&plan.branch, &plan.new_branch) {
            match git::run_ok(&self.root, &["branch", "-m", old, new_branch]) {
                Ok(()) => {
                    branch_renamed = true;
                    if let Ok(Some(mut m)) = self.clone_meta(&plan.to)
                        && m.branch.as_deref() == Some(old)
                    {
                        m.branch = Some(new_branch.clone());
                        let _ = write_json(&self.clone_dir(&plan.to).join("meta.json"), &m);
                    }
                }
                Err(e) => {
                    let note = format!("kept branch {old}: {e:#}");
                    r.event(Event::Warn {
                        message: note.clone(),
                    });
                    branch_note = Some(note);
                }
            }
        }
        if let Some(note) = &branch_note {
            r.event(Event::Info {
                message: note.clone(),
            });
        }
        self.after_rename(&plan, &meta, branch_renamed);
        Ok(Renamed {
            from: plan.from.clone(),
            old_path: plan.old_path.clone(),
            old_branch: plan.branch.clone(),
            branch_renamed,
            branch_note,
            clone: self.info(&plan.to, false)?,
        })
    }

    /// Moves state folder, mount point and git registration, then the
    /// record. Called under the repo lock; on error everything goes back.
    fn move_clone(&self, plan: &RenamePlan, meta: &CloneMeta) -> Result<()> {
        let journal = Journal {
            from: plan.from.clone(),
            to: plan.to.clone(),
        };
        write_json(&self.state.join(JOURNAL), &journal)?;
        let moved = (|| -> Result<()> {
            let (from, to) = (&plan.from, &plan.to);
            std::fs::rename(self.clone_dir(from), self.clone_dir(to))
                .context("move the clone's state folder")?;
            let (old_mount, new_mount) = (self.clone_mount(from), self.clone_mount(to));
            if new_mount.is_dir() {
                std::fs::remove_dir(&new_mount)?;
            }
            // APFS moves a mounted volume's mount point and the mount follows;
            // a btrfs subvolume is a directory.
            std::fs::rename(&old_mount, &new_mount)
                .with_context(|| format!("move {} to {}", old_mount.display(), new_mount.display()))?;
            if !self.store()?.clone_attached(&self.layout(), to, &new_mount) {
                bail!(
                    "the clone's volume did not follow its mount point to {}",
                    new_mount.display()
                );
            }
            let (old_admin, new_admin) = (self.clone_admin(from), self.clone_admin(to));
            std::fs::rename(&old_admin, &new_admin).context("move the git registration")?;
            let wt = self.clone_worktree(to);
            link_admin(&new_admin, &wt, to)?;
            // Agent sessions that ran under the old name still link to it.
            let mut past = meta.past.clone();
            past.push(crate::repo::PastName {
                name: from.clone(),
                dir: old_mount.clone(),
                branch: meta.branch.clone(),
            });
            let m = CloneMeta {
                name: to.clone(),
                path: wt,
                mount: new_mount,
                past,
                ..meta.clone()
            };
            write_json(&self.clone_dir(to).join("meta.json"), &m)
        })();
        if let Err(e) = moved {
            return match self.undo_rename(&journal) {
                Ok(()) => {
                    let _ = std::fs::remove_file(self.state.join(JOURNAL));
                    Err(e.context(format!("rename `{}` (nothing changed)", plan.from)))
                }
                Err(u) => Err(e.context(format!(
                    "rename `{}` failed and could not be undone ({u:#}); `clove gc --apply` puts it back",
                    plan.from
                ))),
            };
        }
        std::fs::remove_file(self.state.join(JOURNAL))?;
        Ok(())
    }

    /// Puts back whatever an interrupted rename moved. Each step checks what
    /// is where, so it can run after a rename stopped at any point.
    fn undo_rename(&self, j: &Journal) -> Result<()> {
        let (from, to) = (j.from.as_str(), j.to.as_str());
        if sanitize_name(from) != from || sanitize_name(to) != to || from.is_empty() || to.is_empty() {
            bail!("bad rename journal: {from} → {to}");
        }
        let (old_dir, new_dir) = (self.clone_dir(from), self.clone_dir(to));
        if !old_dir.exists() && new_dir.exists() {
            std::fs::rename(&new_dir, &old_dir)?;
        }
        let (old_mount, new_mount) = (self.clone_mount(from), self.clone_mount(to));
        if new_mount.exists() && is_empty_or_missing(&old_mount) {
            if old_mount.is_dir() {
                std::fs::remove_dir(&old_mount)?;
            }
            std::fs::rename(&new_mount, &old_mount)?;
        }
        let (old_admin, new_admin) = (self.clone_admin(from), self.clone_admin(to));
        let (old_wt, new_wt) = (self.clone_worktree(from), self.clone_worktree(to));
        if !old_admin.exists()
            && (admin_registration_matches(&new_admin, &new_wt)
                || admin_registration_matches(&new_admin, &old_wt))
        {
            std::fs::rename(&new_admin, &old_admin)?;
        }
        if old_admin.is_dir() && old_wt.is_dir() {
            link_admin(&old_admin, &old_wt, from)?;
        }
        if let Some(mut m) = read_json::<CloneMeta>(&old_dir.join("meta.json"))? {
            m.name = from.to_string();
            m.path = old_wt;
            m.mount = old_mount;
            write_json(&old_dir.join("meta.json"), &m)?;
        }
        Ok(())
    }

    /// The rename an interrupted process left, if any.
    pub(crate) fn interrupted_rename(&self) -> Option<(String, String)> {
        let j: Journal = read_json(&self.state.join(JOURNAL)).ok().flatten()?;
        Some((j.from, j.to))
    }

    /// Puts back an interrupted rename. Called under the repo lock.
    pub(crate) fn recover_rename_locked(&self) -> Result<()> {
        let path = self.state.join(JOURNAL);
        let Some(j) = read_json::<Journal>(&path)? else {
            return Ok(());
        };
        self.undo_rename(&j)
            .with_context(|| format!("put back `{}` after an interrupted rename to `{}`", j.from, j.to))?;
        std::fs::remove_file(&path)?;
        Ok(())
    }

    /// Records keyed by the old name or path. None of it is needed for the
    /// clone to work, so failures are ignored.
    fn after_rename(&self, plan: &RenamePlan, meta: &CloneMeta, branch_renamed: bool) {
        let (from, to) = (&plan.from, &plan.to);
        crate::memo::forget_tree(&plan.old_path);
        if from == to {
            return;
        }
        let _ = self.write_clone_env(&plan.path, to);
        for step in &self.config.steps {
            let log = |n: &str| self.logs_dir().join(format!("{n}-{}.log", step.name));
            if log(from).exists() && !log(to).exists() {
                let _ = std::fs::rename(log(from), log(to));
            }
        }
        if let Some(mut p) = self.prune_cache() {
            let mut changed = false;
            for m in p.checks.iter_mut().filter(|m| &m.clone == from) {
                m.clone = to.clone();
                if branch_renamed {
                    m.branch = plan.new_branch.clone();
                }
                changed = true;
            }
            if changed {
                let _ = write_json(&self.state.join("prune.json"), &p);
            }
        }
        self.rename_created(from, to, meta.created_at);
        self.checkpoints_follow(from, to);
        // Its forks name it as their parent.
        for n in self.clone_names().unwrap_or_default() {
            if let Ok(Some(mut m)) = self.clone_meta(&n)
                && m.forked_from.as_deref() == Some(from.as_str())
            {
                m.forked_from = Some(to.clone());
                let _ = write_json(&self.clone_dir(&n).join("meta.json"), &m);
            }
        }
    }
}

/// Points a registration at its worktree and the worktree back at it, as
/// `git worktree move` would, and names the clone in the lock reason.
pub(crate) fn link_admin(admin: &Path, wt: &Path, name: &str) -> Result<()> {
    std::fs::write(admin.join("gitdir"), format!("{}\n", wt.join(".git").display()))?;
    crate::ops::lock_clone(admin, wt, name)?;
    crate::util::write_atomic(
        &wt.join(".git"),
        format!("gitdir: {}\n", admin.display()).as_bytes(),
    )
}

pub(crate) fn is_empty_or_missing(p: &Path) -> bool {
    match std::fs::read_dir(p) {
        Ok(mut d) => d.next().is_none(),
        Err(_) => !p.exists(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> (tempfile::TempDir, Clove) {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("app");
        std::fs::create_dir_all(&root).unwrap();
        let ok = std::process::Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(&root)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let mut c = Clove::open(&root).unwrap();
        c.state = t.path().join("state");
        c.config.clone_root = t.path().join("app.clove");
        (t, c)
    }

    /// A clone's files as a rename stopped partway left them.
    fn fake_clone(c: &Clove, name: &str) {
        let wt = c.clone_worktree(name);
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::create_dir_all(c.clone_admin(name)).unwrap();
        link_admin(&c.clone_admin(name), &wt, name).unwrap();
        let meta = CloneMeta {
            name: name.into(),
            branch: Some(name.into()),
            path: wt,
            mount: c.clone_mount(name),
            base: "origin/main".into(),
            golden_commit: String::new(),
            golden_generation: 1,
            created_at: 1,
            timings: vec![],
            total_ms: 0.0,
            failed_steps: vec![],
            setup_commit: None,
            forked_from: None,
            past: vec![],
            made_by: vec![],
            group: None,
        };
        write_json(&c.clone_dir(name).join("meta.json"), &meta).unwrap();
    }

    #[test]
    fn an_interrupted_rename_goes_back_from_any_step() {
        for stop_after in 0..4 {
            let (_t, c) = repo();
            fake_clone(&c, "old");
            let j = Journal {
                from: "old".into(),
                to: "new".into(),
            };
            write_json(&c.state.join(JOURNAL), &j).unwrap();
            if stop_after >= 1 {
                std::fs::rename(c.clone_dir("old"), c.clone_dir("new")).unwrap();
            }
            if stop_after >= 2 {
                std::fs::rename(c.clone_mount("old"), c.clone_mount("new")).unwrap();
            }
            if stop_after >= 3 {
                std::fs::rename(c.clone_admin("old"), c.clone_admin("new")).unwrap();
                link_admin(&c.clone_admin("new"), &c.clone_worktree("new"), "new").unwrap();
            }
            assert_eq!(c.interrupted_rename(), Some(("old".into(), "new".into())));
            c.recover_rename_locked().unwrap();
            assert_eq!(c.interrupted_rename(), None, "step {stop_after}");
            assert_eq!(c.clone_names().unwrap(), ["old"], "step {stop_after}");
            assert!(!c.clone_mount("new").exists(), "step {stop_after}");
            assert!(admin_registration_matches(
                &c.clone_admin("old"),
                &c.clone_worktree("old")
            ));
            let gitfile = std::fs::read_to_string(c.clone_worktree("old").join(".git")).unwrap();
            assert!(gitfile.contains("clove-old"), "step {stop_after}: {gitfile}");
            let m = c.clone_meta("old").unwrap().unwrap();
            assert_eq!((m.name.as_str(), m.path), ("old", c.clone_worktree("old")));
        }
    }

    #[test]
    fn a_journal_naming_paths_is_refused() {
        let (_t, c) = repo();
        let j = Journal {
            from: "../x".into(),
            to: "y".into(),
        };
        assert!(c.undo_rename(&j).is_err());
    }

    #[test]
    fn checkpoints_and_forks_follow_a_rename() {
        let (_t, c) = repo();
        let git = |args: &[&str]| git::out(&c.root, args).unwrap();
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "x",
        ]);
        let head = git(&["rev-parse", "HEAD"]);
        fake_clone(&c, "old");
        fake_clone(&c, "kid");
        let mut kid = c.clone_meta("kid").unwrap().unwrap();
        kid.forked_from = Some("old".into());
        write_json(&c.clone_dir("kid").join("meta.json"), &kid).unwrap();
        let cp = crate::CheckpointMeta {
            id: "cp-1".into(),
            clone: "old".into(),
            created_at: 1,
            created_ms: 0,
            head: None,
            branch: None,
            auto: false,
            took_ms: 1.0,
        };
        write_json(&c.checkpoint_dir("old", "cp-1").join("meta.json"), &cp).unwrap();
        git(&["update-ref", "refs/clove/checkpoints/old/cp-1", head.trim()]);

        // What the move does, then what follows it.
        let meta = c.clone_meta("old").unwrap().unwrap();
        std::fs::rename(c.clone_dir("old"), c.clone_dir("new")).unwrap();
        let plan = RenamePlan {
            from: "old".into(),
            to: "new".into(),
            old_path: c.clone_worktree("old"),
            path: c.clone_worktree("new"),
            branch: None,
            new_branch: None,
            branch_note: None,
        };
        c.after_rename(&plan, &meta, false);

        let cps = c.checkpoints("new").unwrap();
        assert_eq!(cps.len(), 1);
        assert_eq!(cps[0].meta.clone, "new");
        assert!(git::ref_exists(&c.root, "refs/clove/checkpoints/new/cp-1"));
        assert!(!git::ref_exists(&c.root, "refs/clove/checkpoints/old/cp-1"));
        let kid = c.clone_meta("kid").unwrap().unwrap();
        assert_eq!(kid.forked_from.as_deref(), Some("new"));
    }
}
