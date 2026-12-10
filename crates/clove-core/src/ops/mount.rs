//! Mounting and unmounting one clone, and what has to stop first.

use super::registration::lock_clone;
use crate::backend;
use crate::git;
use crate::repo::Clove;
use anyhow::{Result, bail};
use std::path::{Path, PathBuf};

impl Clove {
    /// Mounts a clone if needed and returns its worktree path.
    pub fn mount(&self, name: &str) -> Result<PathBuf> {
        let record = self.require_record()?;
        let meta = self.clone_meta(name)?.ok_or_else(|| self.no_clone(name))?;
        record
            .backend
            .store()?
            .clone_attach(&self.layout(), name, &meta.mount)?;
        // Clones made before these existed get them on their next mount.
        let _ = self.write_clone_env(&meta.path, name);
        let admin = self.clone_admin(name);
        if admin.exists() {
            let _ = lock_clone(&admin, &meta.path, name);
            // A clone restored under another name while unmounted still points at the old one.
            let want = format!("gitdir: {}\n", admin.display());
            if std::fs::read_to_string(meta.path.join(".git")).is_ok_and(|s| s != want) {
                let _ = crate::rename::link_admin(&admin, &meta.path, name);
            }
        }
        Ok(meta.path)
    }

    pub fn unmount(&self, name: &str, force: bool) -> Result<()> {
        let meta = self.clone_meta(name)?.ok_or_else(|| self.no_clone(name))?;
        if self.shared_volume() {
            bail!(
                "clones share the repo's volume; `clove unmount` without arguments unmounts it when nothing uses it"
            );
        }
        stop_daemons(&meta.path, &meta.mount);
        self.store()?
            .clone_detach(&self.layout(), name, &meta.mount, force)
    }
}

/// git's fsmonitor daemon (core.fsmonitor) keeps running in a worktree and
/// holds its volume. It's a cache, so stop it before unmounting.
fn stop_fsmonitor(wt: &Path) {
    if wt.join(".git").exists() {
        let _ = git::cmd(wt).args(["fsmonitor--daemon", "stop"]).output();
    }
}

/// Stops what would hold a clone's volume with nobody to close it: git's
/// fsmonitor and daemons started from the clone (see `stop_orphan_daemons`).
pub(crate) fn stop_daemons(wt: &Path, mount: &Path) {
    stop_fsmonitor(wt);
    backend::stop_orphan_daemons(mount, std::time::Duration::from_secs(5));
}
