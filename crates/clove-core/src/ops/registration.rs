//! Git worktree registrations (`.git/worktrees/<admin>`) for the golden
//! worktree and clones, written by clove instead of `git worktree add`.

use crate::repo::Clove;
use crate::util::write_atomic;
use anyhow::{Context, Result};
use std::path::Path;

impl Clove {
    /// Writes a worktree admin dir from a HEAD/index snapshot and links the
    /// worktree's `.git` file to it. This is what `git worktree add` would do,
    /// minus the checkout we already have.
    pub(super) fn write_admin(&self, admin: &str, wt: &Path, snapshot: &Path, reason: &str) -> Result<()> {
        let dir = self.admin_dir(admin);
        std::fs::create_dir_all(self.common_dir.join("worktrees"))?;
        std::fs::create_dir(&dir).with_context(|| format!("create Git registration {}", dir.display()))?;
        Self::write_admin_snapshot(&dir, wt, snapshot, reason)
    }

    fn write_admin_snapshot(dir: &Path, wt: &Path, snapshot: &Path, reason: &str) -> Result<()> {
        std::fs::write(dir.join("gitdir"), format!("{}\n", wt.join(".git").display()))?;
        for f in ["HEAD", "index"] {
            std::fs::copy(snapshot.join(f), dir.join(f))
                .with_context(|| format!("copy {f} into {}", dir.display()))?;
        }
        std::fs::write(dir.join("commondir"), "../..\n")?;
        std::fs::write(dir.join("locked"), reason)?;
        write_atomic(
            &wt.join(".git"),
            format!("gitdir: {}\n", dir.display()).as_bytes(),
        )?;
        Ok(())
    }

    pub(super) fn restore_golden_admin(&self, admin: &str, wt: &Path, snapshot: &Path) -> Result<()> {
        let dir = self.admin_dir(admin);
        let reason = "clove golden image (detached between refreshes)";
        // Refresh reuses its own registration, including Git's other state in it.
        if admin_registration_matches(&dir, wt) {
            Self::write_admin_snapshot(&dir, wt, snapshot, reason)
        } else {
            self.write_admin(admin, wt, snapshot, reason)
        }
    }

    /// Removes any existing worktree registration pointing at `wt`.
    pub(super) fn drop_registration(&self, wt: &Path) -> Result<()> {
        if let Ok(rd) = std::fs::read_dir(self.common_dir.join("worktrees")) {
            for e in rd.flatten() {
                drop_admin_registration(&e.path(), wt)?;
            }
        }
        Ok(())
    }
}

pub(crate) fn admin_registration_matches(dir: &Path, wt: &Path) -> bool {
    dir.symlink_metadata().is_ok_and(|meta| meta.is_dir())
        && std::fs::read_to_string(dir.join("gitdir"))
            .is_ok_and(|gitdir| Path::new(gitdir.trim()) == wt.join(".git"))
}

pub(crate) fn drop_admin_registration(dir: &Path, wt: &Path) -> Result<()> {
    if admin_registration_matches(dir, wt) {
        remove_reservation_dir(dir)?;
    }
    Ok(())
}

pub(super) fn remove_reservation_dir(path: &Path) -> Result<()> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("remove {}", path.display())),
    }
}

/// Locks clone `name`'s registration when its worktree sits on a volume of
/// its own (a disk image, a btrfs subvolume), which git can't delete. A clone
/// in a plain folder (the checkout backend) stays unlocked, so `git worktree
/// remove` works on it; a lock this left there earlier is lifted.
pub(crate) fn lock_clone(admin: &Path, wt: &Path, name: &str) -> Result<()> {
    let own_volume = cfg!(target_os = "linux") || wt.parent().is_some_and(crate::backend::is_mounted);
    let lock = admin.join("locked");
    if own_volume {
        std::fs::write(&lock, lock_reason(name))?;
    } else if std::fs::read_to_string(&lock).is_ok_and(|r| r.starts_with("clove clone:")) {
        std::fs::remove_file(&lock)?;
    }
    Ok(())
}

/// The lock reason git prints when something tries `git worktree remove` on a
/// clone: it names the command that works.
pub(crate) fn lock_reason(name: &str) -> String {
    format!("clove clone: remove it with `clove rm {name}` (git can't unmount or delete its disk image)")
}

pub(super) fn admin_name_of(wt: &Path) -> Result<String> {
    let s = std::fs::read_to_string(wt.join(".git"))?;
    let p = s.trim().strip_prefix("gitdir: ").context("worktree .git file")?;
    Ok(Path::new(p)
        .file_name()
        .context("admin dir name")?
        .to_string_lossy()
        .to_string())
}
