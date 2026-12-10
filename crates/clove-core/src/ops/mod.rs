//! The operations on a repo and its clones, one module per verb:
//! `golden` (init, refresh, fetch, deinit), `deinit` (deinit --all), `create` (new), `setup`,
//! `registration` (git worktree admin dirs), `teardown`, `remove`, `mount`, `status`
//! (info, list, freshness) and `gc`. Fork, rewind and rename live in
//! `checkpoint` and `rename`; the spare in `spare`.
//!
//! Layout under `~/.clove/repos/<id>/`:
//!   repo.json                 RepoRecord
//!   golden/current -> gen-N   symlink, swapped atomically by refresh
//!   golden/gen-N/             image + HEAD + index + meta.json (one snapshot)
//!   clones/<name>/            image (clonefile of a golden image) + meta.json
//!   mnt/golden                golden mount point (only while warming)
//!   refresh.lock              held by a golden build: its pid, command and step
//!   refresh-progress.json     that build's steps and their states (the last one's once it ends)
//!   refresh-last.log          its output, as `clove refresh` prints it
//! Clones mount at `<clone_root>/<name>` and the worktree is `<mount>/<repo>`.
//! On Linux the images live in one btrfs pool per repo instead (see backend).

use crate::repo::Clove;
use crate::util::FileLock;
use anyhow::Result;

mod create;
mod deinit;
mod gc;
mod golden;
mod inflight;
mod mount;
mod progress;
mod registration;
mod remove;
mod setup;
mod status;
mod teardown;
#[cfg(test)]
mod tests;

pub(crate) use create::CREATING_LOCK;
pub use create::NewOptions;
pub use deinit::{DeinitAll, DeinitClone, DeinitPlan};
pub use golden::RefreshOptions;
pub use inflight::{
    CancelledRefresh, REFRESH_WAIT, RefreshProgress, WAIT_STEP, signalled, trap_cancel_signals,
};
pub(crate) use mount::stop_daemons;
pub use progress::{Outcome as RefreshOutcome, RefreshRun, RefreshStep, StepState as RefreshStepState};
pub(crate) use registration::{admin_registration_matches, drop_admin_registration, lock_clone, lock_reason};
pub(crate) use remove::kept_branch;
pub use remove::{PENDING_FILE, Removal, RemoveOptions};
pub use status::{BranchCandidate, Freshness, GoldenStatus, RepoStatus, RepoSummary};
pub use teardown::Teardown;

/// How lock waits read: `clove new --json` prints these to stderr.
pub const LOCK_WAIT: &str = "waiting for the repo lock: ";

/// Whether `e` is a [`Clove::lock_reporting`] notice.
pub fn is_lock_wait(e: &crate::events::Event) -> bool {
    matches!(e, crate::events::Event::Info { message } if message.starts_with(LOCK_WAIT))
}

impl Clove {
    /// The repo lock: which clones exist and which golden generation is current.
    pub(crate) fn lock(&self) -> Result<FileLock> {
        self.lock_reporting(&crate::events::Silent)
    }

    /// Like [`Clove::lock`], saying who holds it while it waits.
    pub(crate) fn lock_reporting(&self, r: &dyn crate::events::Reporter) -> Result<FileLock> {
        std::fs::create_dir_all(&self.state)?;
        let path = self.lock_path();
        let lock = FileLock::acquire_patiently(
            &path,
            std::time::Duration::from_secs(1),
            std::time::Duration::from_secs(15),
            |waited| {
                let holder = crate::util::LockHolder::read(&path);
                r.event(crate::events::Event::Info {
                    message: format!(
                        "{LOCK_WAIT}{} (waited {}; Ctrl-C to cancel)",
                        crate::util::LockHolder::describe(holder.as_ref()),
                        crate::util::human_age(waited.as_secs())
                    ),
                });
            },
        )?;
        lock.note_holder();
        Ok(lock)
    }
}
