//! The golden image: init, refresh (a new generation swapped in at the end),
//! fetching the base, and deinit.

use super::inflight::{Cancel, Held, REFRESH_LOCK, cancelled, is_cancelled};
use super::progress::UNCHANGED_SINCE;
use super::registration::admin_name_of;
use super::setup::step_hash;
use crate::backend::{self, Backend, Store};
use crate::events::{Event, Reporter, Timing, timed};
use crate::git;
use crate::layout::Layout;
use crate::repo::{Clove, GoldenMeta, RepoRecord, write_json};
use crate::steps::{StepRun, run_step};
use crate::util::{FileLock, now_unix};
use anyhow::{Context, Result, bail};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Default)]
pub struct RefreshOptions {
    /// Rerun every warm step, even those whose inputs did not change.
    pub full: bool,
}

/// Unmounts the golden image when an operation bails halfway.
struct GoldenGuard {
    layout: Layout,
    store: &'static dyn Store,
    armed: bool,
}

impl Drop for GoldenGuard {
    fn drop(&mut self) {
        if self.armed {
            self.store.golden_abort(&self.layout);
        }
    }
}

impl Clove {
    /// The refresh lock, waiting quietly: deinit only.
    fn refresh_lock(&self) -> Result<FileLock> {
        std::fs::create_dir_all(&self.state)?;
        let lock = FileLock::acquire(&self.state.join(REFRESH_LOCK))?;
        lock.note_holder();
        Ok(lock)
    }

    /// Builds the golden image: a checkout of `base` with every warm step run.
    pub fn init(&self, r: &dyn Reporter) -> Result<GoldenMeta> {
        let had = self.current_generation()?.is_some();
        let held = self.hold_refresh(r)?;
        let res = self.init_held(&held, had, &held.reporter(r));
        held.ended(&res);
        res
    }

    fn init_held(&self, held: &Held, had: bool, r: &dyn Reporter) -> Result<GoldenMeta> {
        if held.waited_since.is_some()
            && !had
            && let Some(meta) = self.golden_meta()?
        {
            r.event(Event::Info {
                message: format!(
                    "the other process built the golden image (gen {})",
                    meta.generation
                ),
            });
            return Ok(meta);
        }
        if self.current_generation()?.is_some() {
            bail!(
                "{} already has a golden image; use `clove refresh` to update it",
                self.name
            );
        }
        if self.config.golden == crate::config::Golden::Checkout
            && cfg!(target_os = "macos")
            && !backend::test_store_chosen()
        {
            return self.init_checkout(held, r);
        }
        held.plan(&self.planned_steps(&["create image", "mount"]));
        let backend = Backend::detect()?;
        let store = backend.store()?;
        let mut timings = vec![];
        std::fs::create_dir_all(&self.state)?;
        // Time Machine would back up every image; they are caches. tmutil can
        // take 10s+, so don't hold init (and its progress UI) on it.
        #[cfg(target_os = "macos")]
        if let Ok(mut child) = std::process::Command::new("tmutil")
            .arg("addexclusion")
            .arg(&self.state)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            std::thread::spawn(move || child.wait());
        }

        let generation = 1;
        let gen_dir = self.golden_gen_dir(generation);
        let _ = std::fs::remove_dir_all(self.golden_dir());
        std::fs::create_dir_all(&gen_dir)?;
        store.golden_reset(&self.layout())?;

        timed(r, &mut timings, "create image", || {
            store.golden_create(&self.layout(), generation)
        })?;
        timed(r, &mut timings, "mount", || {
            store.golden_attach(&self.layout(), generation)
        })?;
        // After attach: on Linux, udisks decides where the volume mounts.
        let mount = store.golden_mount(&self.layout());
        let mut guard = GoldenGuard {
            layout: self.layout(),
            store,
            armed: true,
        };
        // Keep Spotlight off the volume; clones inherit the marker.
        #[cfg(target_os = "macos")]
        let _ = std::fs::write(mount.join(".metadata_never_index"), "");

        self.fetch_base(r, &mut timings, &self.config.base, Some(self.config.fetch))?;
        let wt = mount.join(&self.name);
        self.drop_registration(&wt)?;
        timed(r, &mut timings, "checkout", || {
            git::run_ok(
                &self.root,
                &[
                    "worktree",
                    "add",
                    "--quiet",
                    "--detach",
                    &wt.to_string_lossy(),
                    &self.config.base,
                ],
            )
        })?;
        git::run_ok(
            &self.root,
            &[
                "worktree",
                "lock",
                "--reason",
                "clove golden image (detached between refreshes)",
                &wt.to_string_lossy(),
            ],
        )?;
        let admin = admin_name_of(&wt)?;
        let record = RepoRecord {
            root: self.root.clone(),
            name: self.name.clone(),
            backend,
            golden_admin: admin,
            created_at: now_unix(),
        };
        self.save_record(&record)?;

        let meta = self
            .warm_and_snapshot(r, &mut timings, generation, &wt, None, &held.cancel)
            .inspect_err(|e| self.after_cancel(e, held))
            .map_err(|e| self.cancel_message(e, None))?;
        timed(r, &mut timings, "unmount", || {
            self.unmount_golden(r, store, generation)
        })?;
        guard.armed = false;
        self.set_current_generation(generation)?;
        self.clear_cancelled();
        Ok(GoldenMeta { timings, ..meta })
    }

    /// Updates the golden image to the latest base. Works on a clone of the
    /// current image and swaps it in at the end, so `new` keeps working meanwhile
    /// and existing clones are never affected.
    pub fn refresh(&self, r: &dyn Reporter) -> Result<GoldenMeta> {
        self.refresh_with(&RefreshOptions::default(), r)
    }

    /// Like [`refresh`](Self::refresh). Warm steps whose `watch` paths did not
    /// change since the previous golden commit are skipped unless `full`.
    pub fn refresh_with(&self, opts: &RefreshOptions, r: &dyn Reporter) -> Result<GoldenMeta> {
        let before = self.current_generation()?;
        let held = self.hold_refresh(r)?;
        let res = self.refresh_held(&held, opts, before, &held.reporter(r));
        held.ended(&res);
        res
    }

    fn refresh_held(
        &self,
        held: &Held,
        opts: &RefreshOptions,
        before: Option<u32>,
        r: &dyn Reporter,
    ) -> Result<GoldenMeta> {
        let record = self.require_record()?;
        let prev = self.golden_meta()?;
        // Followed another refresh: when it left the image fresh, that is
        // what this one would have built.
        if let (Some(since), Some(meta)) = (held.waited_since, &prev)
            && !opts.full
            && before != Some(meta.generation)
            && self.freshness()?.is_some_and(|f| !f.stale)
        {
            r.event(Event::Info {
                message: format!(
                    "the other refresh built gen {}, which is fresh: nothing left to do",
                    meta.generation
                ),
            });
            let waited = crate::util::now_unix().saturating_sub(since);
            return Ok(GoldenMeta {
                timings: vec![Timing {
                    step: super::WAIT_STEP.into(),
                    ms: waited as f64 * 1000.0,
                }],
                ..meta.clone()
            });
        }
        if record.backend.is_checkout() {
            return self.refresh_checkout(held, opts, prev, r);
        }
        let cancel = &held.cancel;
        held.plan(&self.planned_steps(&["clone golden", "mount"]));
        let cur = self
            .current_generation()?
            .context("golden image missing; run `clove init`")?;
        let next = cur + 1;
        let cur_dir = self.golden_gen_dir(cur);
        let next_dir = self.golden_gen_dir(next);
        let _ = std::fs::remove_dir_all(&next_dir);
        std::fs::create_dir_all(&next_dir)?;
        let mut timings = vec![];
        let store = record.backend.store()?;
        let mount = store.golden_mount(&self.layout());
        let wt = mount.join(&self.name);
        store.golden_reset(&self.layout())?;

        let result = (|| -> Result<GoldenMeta> {
            timed(r, &mut timings, "clone golden", || {
                store.golden_derive(&self.layout(), cur, next)
            })?;
            cancel.check()?;
            timed(r, &mut timings, "mount", || {
                store.golden_attach(&self.layout(), next)
            })?;
            let mut guard = GoldenGuard {
                layout: self.layout(),
                store,
                armed: true,
            };
            self.restore_golden_admin(&record.golden_admin, &wt, &cur_dir)?;
            self.fetch_base(r, &mut timings, &self.config.base, Some(self.config.fetch))?;
            cancel.check()?;
            timed(r, &mut timings, "checkout", || {
                git::run_ok(
                    &wt,
                    &["checkout", "--quiet", "--force", "--detach", &self.config.base],
                )
            })?;
            let prev = if opts.full { None } else { prev.as_ref() };
            let meta = self.warm_and_snapshot(r, &mut timings, next, &wt, prev, cancel)?;
            timed(r, &mut timings, "unmount", || self.unmount_golden(r, store, next))?;
            guard.armed = false;
            Ok(meta)
        })();

        match result {
            Ok(meta) => {
                {
                    let _lock = self.lock()?;
                    self.set_current_generation(next)?;
                }
                // Clones are independent files, and `new` only reads the
                // current generation: old ones can go, outside the lock.
                self.prune_generations(store, next);
                self.clear_cancelled();
                Ok(GoldenMeta { timings, ..meta })
            }
            Err(e) => {
                let _ = store.golden_drop(&self.layout(), next);
                let _ = std::fs::remove_dir_all(&next_dir);
                let _ = self.restore_golden_admin(&record.golden_admin, &wt, &cur_dir);
                self.after_cancel(&e, held);
                Err(self.cancel_message(e, Some(cur)))
            }
        }
    }

    /// `init` with the main checkout as the golden worktree: nothing to build
    /// apart, only the warm steps run in the main checkout.
    fn init_checkout(&self, held: &Held, r: &dyn Reporter) -> Result<GoldenMeta> {
        let mut planned: Vec<String> = self.planned_steps(&[]);
        planned.retain(|s| s != "checkout" && s != "copy files" && s != "unmount");
        held.plan(&planned);
        let mut timings = vec![];
        let generation = 1;
        let _ = std::fs::remove_dir_all(self.golden_dir());
        std::fs::create_dir_all(self.golden_gen_dir(generation))?;
        self.save_record(&RepoRecord {
            root: self.root.clone(),
            name: self.name.clone(),
            backend: Backend::Checkout,
            golden_admin: String::new(),
            created_at: now_unix(),
        })?;
        self.fetch_base(r, &mut timings, &self.config.base, Some(self.config.fetch))?;
        let meta = self
            .warm_and_snapshot(r, &mut timings, generation, &self.root, None, &held.cancel)
            .inspect_err(|e| self.after_cancel(e, held))
            .map_err(|e| self.cancel_message(e, None))?;
        self.set_current_generation(generation)?;
        self.clear_cancelled();
        Ok(GoldenMeta { timings, ..meta })
    }

    /// `refresh` with the main checkout as the golden worktree: fast-forwards
    /// it to the base when that is safe, then reruns the warm steps whose
    /// inputs changed. Clones made meanwhile copy it as it is at that moment.
    fn refresh_checkout(
        &self,
        held: &Held,
        opts: &RefreshOptions,
        prev: Option<GoldenMeta>,
        r: &dyn Reporter,
    ) -> Result<GoldenMeta> {
        let mut planned: Vec<String> = self.planned_steps(&[]);
        planned.retain(|s| s != "copy files" && s != "unmount");
        held.plan(&planned);
        let cur = self
            .current_generation()?
            .context("golden record missing; run `trove init`")?;
        let next = cur + 1;
        let next_dir = self.golden_gen_dir(next);
        let _ = std::fs::remove_dir_all(&next_dir);
        std::fs::create_dir_all(&next_dir)?;
        let mut timings = vec![];
        let result = (|| -> Result<GoldenMeta> {
            self.fetch_base(r, &mut timings, &self.config.base, Some(self.config.fetch))?;
            held.cancel.check()?;
            timed(r, &mut timings, "checkout", || self.advance_main_checkout(r))?;
            let prev = if opts.full { None } else { prev.as_ref() };
            self.warm_and_snapshot(r, &mut timings, next, &self.root, prev, &held.cancel)
        })();
        match result {
            Ok(meta) => {
                {
                    let _lock = self.lock()?;
                    self.set_current_generation(next)?;
                    // The regular moment to drop records of clones a tool deleted by hand.
                    self.forget_gone_clones();
                }
                self.prune_generations(self.store()?, next);
                self.clear_cancelled();
                Ok(GoldenMeta { timings, ..meta })
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(&next_dir);
                self.after_cancel(&e, held);
                Err(self.cancel_message(e, Some(cur)))
            }
        }
    }

    /// Fast-forwards the main checkout to the base when it is on the base's
    /// branch with no changes to tracked files and no merge or rebase going on.
    /// Otherwise leaves it as it is and says why: someone is working there.
    fn advance_main_checkout(&self, r: &dyn Reporter) -> Result<()> {
        let base = &self.config.base;
        let target = git::commit_of(&self.root, base).with_context(|| format!("{base} not found"))?;
        let head = git::head_commit(&self.root)?;
        if head == target {
            return Ok(());
        }
        let short = base.rsplit_once('/').map_or(base.as_str(), |(_, b)| b);
        let branch = git::current_branch(&self.root);
        let keep = |why: String| {
            r.event(Event::Info {
                message: format!("main checkout left as is: {why}; clones still check out their own branch"),
            });
            Ok(())
        };
        if branch.as_deref() != Some(short) {
            return keep(format!(
                "it is on {}, not {short}",
                branch.as_deref().unwrap_or("a detached HEAD")
            ));
        }
        if [
            "MERGE_HEAD",
            "rebase-merge",
            "rebase-apply",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
        ]
        .iter()
        .any(|f| self.common_dir.join(f).exists())
        {
            return keep("a merge or rebase is in progress".into());
        }
        if !git::ok(&self.root, &["merge-base", "--is-ancestor", "HEAD", base]) {
            return keep(format!("{short} has commits {base} lacks"));
        }
        if !git::out(&self.root, &["status", "--porcelain", "--untracked-files=no"])?
            .trim()
            .is_empty()
        {
            return keep("it has uncommitted changes".into());
        }
        git::run_ok(&self.root, &["merge", "--ff-only", "--quiet", base])
    }

    /// The steps a build runs, in order, after its image steps (`first`).
    fn planned_steps(&self, first: &[&str]) -> Vec<String> {
        let mut v: Vec<String> = first.iter().map(|s| s.to_string()).collect();
        if self.config.fetch && git::split_remote_ref(&self.root, &self.config.base).is_some() {
            v.push("fetch".into());
        }
        v.push("checkout".into());
        if !self.resolve_copy().is_empty() {
            v.push("copy files".into());
        }
        v.extend(
            self.config
                .steps
                .iter()
                .filter(|s| s.warm.is_some())
                .map(|s| format!("warm {}", s.name)),
        );
        v.extend(["index".into(), "unmount".into()]);
        v
    }

    /// A build stopped on request: remember it, so auto refresh doesn't
    /// start the same one again before the base moves.
    fn after_cancel(&self, e: &anyhow::Error, held: &Held) {
        if is_cancelled(e) && held.cancel.by_user() {
            self.note_cancelled();
        }
    }

    fn cancel_message(&self, e: anyhow::Error, cur: Option<u32>) -> anyhow::Error {
        if !is_cancelled(&e) {
            return e;
        }
        cancelled(match cur {
            Some(g) => format!("refresh cancelled: the golden image stays at gen {g}"),
            None => "cancelled: no golden image was built".into(),
        })
    }

    /// Unmounts (or seals) the golden volume, stopping daemons the warm steps left behind.
    fn unmount_golden(&self, r: &dyn Reporter, store: &dyn Store, generation: u32) -> Result<()> {
        let mount = store.golden_mount(&self.layout());
        // Name them before stopping them: `java` alone says little.
        let names: Vec<String> = backend::users(&mount).iter().map(backend::describe).collect();
        let stopped = backend::stop_users(&mount, std::time::Duration::from_secs(10));
        if !stopped.is_empty() {
            let mut names = names;
            names.dedup();
            r.event(Event::Info {
                message: format!(
                    "stopped background servers the warm steps left running: {}",
                    names.join(", ")
                ),
            });
        }
        store.golden_seal(&self.layout(), generation)
    }

    fn prune_generations(&self, store: &dyn Store, keep: u32) {
        if let Ok(rd) = std::fs::read_dir(self.golden_dir()) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                if n.starts_with("gen-") && n != format!("gen-{keep}") {
                    if let Ok(g) = n[4..].parse::<u32>() {
                        let _ = store.golden_drop(&self.layout(), g);
                    }
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
        }
    }

    fn warm_and_snapshot(
        &self,
        r: &dyn Reporter,
        timings: &mut Vec<Timing>,
        generation: u32,
        wt: &Path,
        prev: Option<&GoldenMeta>,
        cancel: &Cancel,
    ) -> Result<GoldenMeta> {
        let gen_dir = &self.golden_gen_dir(generation);
        let mut env = self.step_env(wt, "golden");
        // git run by the steps themselves: no fsmonitor daemon in the image.
        if !env.contains_key("GIT_CONFIG_COUNT") {
            env.insert("GIT_CONFIG_COUNT".into(), "1".into());
            env.insert("GIT_CONFIG_KEY_0".into(), "core.fsmonitor".into());
            env.insert("GIT_CONFIG_VALUE_0".into(), "false".into());
        }
        let checkout = self.require_record()?.backend.is_checkout();
        // Clones of the main checkout carry its ignored files already.
        let copied = if checkout { vec![] } else { self.resolve_copy() };
        if !copied.is_empty() {
            timed(r, timings, "copy files", || {
                self.copy_into(wt, &copied).map(|_| ())
            })?;
        }
        let mut hashes = BTreeMap::new();
        let mut failed = vec![];
        for (i, step) in self.config.steps.iter().enumerate() {
            let hash = step_hash(step);
            hashes.insert(step.name.clone(), hash.clone());
            let Some(cmd) = &step.warm else { continue };
            cancel.check()?;
            let label = format!("warm {}", step.name);
            // Skip a step when its definition and its watched inputs are unchanged
            // since the previous golden image, whose output this clone carries.
            if let Some(p) = prev
                && !step.watch.is_empty()
                && p.step_hashes.get(&step.name) == Some(&hash)
                && !p.failed_steps.contains(&step.name)
            {
                let mut args = vec!["diff", "--quiet", p.commit.as_str(), "HEAD", "--"];
                args.extend(step.watch.iter().map(String::as_str));
                if git::ok(wt, &args) {
                    r.event(Event::Skip {
                        step: label,
                        reason: format!("{UNCHANGED_SINCE}{}", p.generation),
                    });
                    continue;
                }
            }
            let res = timed(r, timings, &label, || {
                run_step(
                    r,
                    StepRun {
                        label: &label,
                        command: cmd,
                        cwd: wt,
                        exec: self.config.exec,
                        step,
                        env: &env,
                        log: &self.logs_dir().join(format!("golden-{}.log", step.name)),
                        cancel: Some(&cancel.as_fn()),
                    },
                )
            });
            match res {
                Err(e) if self.config.best_effort(i) && !is_cancelled(&e) => {
                    r.event(Event::Warn {
                        message: format!(
                            "{e:#}\n{} is a detected nested project: the golden image is built without it",
                            step.name
                        ),
                    });
                    failed.push(step.name.clone());
                }
                res => res?,
            }
        }
        cancel.check()?;
        // Stat data in the index must match the image so clones skip the rehash.
        timed(r, timings, "index", || {
            let _ = git::out(wt, &["update-index", "-q", "--refresh"]);
            Ok(())
        })?;
        let dirty = git::is_dirty(wt)?;
        if dirty && !checkout {
            r.event(Event::Warn {
                message: "warm steps modified tracked files in the golden image; clones will start with those changes".into(),
            });
        }
        // A checkout-backed clone reads HEAD and index from the main checkout
        // when it is made (see `new_clone`).
        if !checkout {
            let record = self.require_record()?;
            let admin = self.admin_dir(&record.golden_admin);
            for f in ["HEAD", "index"] {
                std::fs::copy(admin.join(f), gen_dir.join(f))
                    .with_context(|| format!("snapshot golden {f}"))?;
            }
        }
        let meta = GoldenMeta {
            generation,
            commit: git::head_commit(wt)?,
            base: self.config.base.clone(),
            created_at: now_unix(),
            timings: timings.clone(),
            steps: self.config.steps.iter().map(|s| s.name.clone()).collect(),
            dirty,
            step_hashes: hashes,
            copied,
            failed_steps: failed,
        };
        write_json(&gen_dir.join("meta.json"), &meta)?;
        self.record_golden(&meta);
        Ok(meta)
    }

    /// Fetches the configured base now (for staleness checks), ignoring the interval.
    pub fn fetch(&self) -> Result<()> {
        let mut t = vec![];
        self.fetch_base(&crate::events::Silent, &mut t, &self.config.base, Some(true))
    }

    /// Fetches the base unless it was fetched within `fetch_interval`. The
    /// background service runs when FETCH_HEAD changes, so a forced fetch there
    /// would retrigger it forever.
    pub fn fetch_if_due(&self) -> Result<()> {
        let mut t = vec![];
        self.fetch_base(&crate::events::Silent, &mut t, &self.config.base, None)
    }

    pub(crate) fn fetch_base(
        &self,
        r: &dyn Reporter,
        timings: &mut Vec<Timing>,
        base: &str,
        enabled: Option<bool>,
    ) -> Result<()> {
        if !enabled.unwrap_or(self.config.fetch) {
            return Ok(());
        }
        let Some((remote, branch)) = git::split_remote_ref(&self.root, base) else {
            return Ok(());
        };
        // A base we do not have yet (a new remote branch) is always fetched.
        if enabled.is_none() && git::ref_exists(&self.root, base) {
            let age = std::fs::metadata(self.common_dir.join("FETCH_HEAD"))
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .map(|d| d.as_secs());
            if let Some(age) = age.filter(|a| *a < self.config.fetch_interval) {
                r.event(Event::Skip {
                    step: "fetch".into(),
                    reason: format!("fetched {} ago (--fetch to force)", crate::util::human_age(age)),
                });
                return Ok(());
            }
        }
        let res = timed(r, timings, "fetch", || {
            git::run_ok(&self.root, &["fetch", "--quiet", &remote, &branch])
        });
        if let Err(e) = res {
            r.event(Event::Warn {
                message: format!("fetch {base} failed, using the local copy: {e:#}"),
            });
        }
        Ok(())
    }

    /// Removes the golden image and clove's records. Refuses while clones exist.
    pub fn deinit(&self, r: &dyn Reporter) -> Result<()> {
        let _refresh = self.refresh_lock()?;
        if !self.clone_names()?.is_empty() {
            bail!(
                "remove the clones first (`clove ls`), or `clove deinit --all`: removes them, empties the trash and deinits"
            );
        }
        let trashed = self.trash_entries().len();
        if trashed > 0 {
            bail!(
                "the trash holds {trashed} removed clone{}; `clove trash empty` deletes them for good, or `clove deinit --all` does it all",
                if trashed == 1 { "" } else { "s" }
            );
        }
        let mut t = vec![];
        let store = self.store()?;
        self.drop_trash_git();
        timed(r, &mut t, "delete golden", || {
            // A mounted spare lives in the state folder, which goes next.
            self.discard_spare(false)?;
            if backend::is_mounted(&self.spare_mount()) {
                bail!("a spare clone is being made; try again in a few seconds");
            }
            store.golden_reset(&self.layout())?;
            // A checkout-backed repo has no golden registration: its name is
            // empty, and `admin_dir("")` is every worktree's registration.
            if let Some(rec) = self.record()?
                && !rec.golden_admin.is_empty()
            {
                let _ = std::fs::remove_dir_all(self.admin_dir(&rec.golden_admin));
            }
            store.deinit(&self.layout())?;
            std::fs::remove_dir_all(&self.state)?;
            // The clones folder clove made; only removed when empty.
            let _ = std::fs::remove_dir(&self.config.clone_root);
            Ok(())
        })
    }
}
