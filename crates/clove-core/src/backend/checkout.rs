//! macOS: the repo's main checkout is the golden worktree. A clone is a
//! `clonefile(2)` copy of every top-level entry of the main checkout but
//! `.git`, so dependencies, build output and ignored files come along at no
//! disk cost, and the clone is a plain folder: a regular git worktree that git,
//! editors and other tools can create, inspect and remove as usual.
//!
//! Trash entries and checkpoints are copies of the clone's folder kept under
//! `<clone root>/.trove`, on the clones' own volume, since `clonefile` and
//! `rename` can't cross volumes.

use super::Store;
use super::recycle;
use crate::layout::Layout;
use crate::util::clonefile;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

pub(super) static CHECKOUT: Checkout = Checkout;

/// The spare's HEAD commit and index, in its state folder; a claimed clone's
/// in its own.
pub(crate) const SPARE_HEAD: &str = "HEAD";
pub(crate) const SPARE_INDEX: &str = "index";

pub(super) struct Checkout;

/// Holds trash entries and checkpoints, next to the clones.
pub(crate) fn store_dir(l: &Layout) -> PathBuf {
    l.clone_root().join(".trove")
}

fn trash_tree(l: &Layout, id: &str) -> PathBuf {
    store_dir(l).join("trash").join(id)
}

fn checkpoint_tree(l: &Layout, name: &str, id: &str) -> PathBuf {
    store_dir(l).join("checkpoints").join(name).join(id)
}

fn checkpoints_of(l: &Layout, name: &str) -> PathBuf {
    store_dir(l).join("checkpoints").join(name)
}

fn trash_checkpoints(l: &Layout, id: &str) -> PathBuf {
    store_dir(l).join("trash-checkpoints").join(id)
}

/// A plain worktree on its way to becoming a clone at its own path.
pub(crate) fn adopting_dir(l: &Layout, name: &str) -> PathBuf {
    store_dir(l).join("adopting").join(name)
}

fn aside(l: &Layout, name: &str) -> PathBuf {
    store_dir(l).join("rewinding").join(name)
}

/// Copies the main checkout `src` into a new folder `dst`: one `clonefile`
/// per top-level entry, which clones a whole directory tree in the kernel.
/// `.git` stays behind (the clone gets its own `.git` file), and so does
/// the clone root when it lies inside the checkout: a tree can't be cloned
/// into itself, and clones don't hold other clones. (APFS serializes the
/// work, so cloning entries side by side gains nothing.)
pub(crate) fn clone_checkout(src: &Path, dst: &Path, clone_root: &Path) -> Result<()> {
    if dst.exists() {
        if std::fs::read_dir(dst)?.next().is_some() {
            bail!("{} exists and is not empty", dst.display());
        }
    } else {
        std::fs::create_dir_all(dst).with_context(|| format!("create {}", dst.display()))?;
    }
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let skip = canon(clone_root);
    clone_entries(&canon(src), dst, &skip, true)
}

pub(crate) fn clone_entries(src: &Path, dst: &Path, skip: &Path, top: bool) -> Result<()> {
    for e in std::fs::read_dir(src).with_context(|| format!("read {}", src.display()))? {
        let e = e?;
        let (from, to) = (e.path(), dst.join(e.file_name()));
        if (top && e.file_name() == ".git") || from == skip {
            continue;
        }
        if skip.starts_with(&from) && e.file_type()?.is_dir() {
            std::fs::create_dir(&to)?;
            clone_entries(&from, &to, skip, false)?;
        } else {
            clonefile(&from, &to)?;
        }
    }
    Ok(())
}

/// A new copy of the main checkout at `mount`: a retired clone brought up to
/// date when there is one (see [`recycle`]), else a fresh clone. An empty
/// folder at `mount` is fine for either.
fn new_copy(l: &Layout, mount: &Path) -> Result<()> {
    if mount.is_dir() && std::fs::read_dir(mount)?.next().is_none() {
        std::fs::remove_dir(mount)?;
    }
    if !mount.exists() && recycle::reuse(l, &l.source, mount, &l.clone_root()) {
        return Ok(());
    }
    clone_checkout(&l.source, mount, &l.clone_root())
}

/// A copy of the folder `src`, `.git` file included, at `dst`.
fn clone_tree(src: &Path, dst: &Path) -> Result<()> {
    if let Some(p) = dst.parent() {
        std::fs::create_dir_all(p)?;
    }
    clonefile(src, dst)
}

/// Deletes a clone-sized tree without waiting: renames it into
/// `.trove/deleting` and leaves the unlinking to the deleter. APFS has no way
/// to drop a folder in one step, so each file is unlinked on its own (a
/// minute or more for a big node_modules). The space comes back as it runs.
pub(crate) fn delete_soon(l: &Layout, p: &Path) -> Result<()> {
    if !p.exists() {
        return Ok(());
    }
    let bin = store_dir(l).join("deleting");
    std::fs::create_dir_all(&bin)?;
    let id = format!("{}-{}", std::process::id(), crate::util::now_unix());
    let mut to = bin.join(&id);
    let mut n = 0;
    while to.exists() {
        n += 1;
        to = bin.join(format!("{id}-{n}"));
    }
    if std::fs::rename(p, &to).is_err() {
        return remove_tree(p);
    }
    if start_deleter(&bin, DELETER).is_err() {
        return remove_tree(&to);
    }
    Ok(())
}

/// What became of a request to start the deleter.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Deleter {
    /// Nothing is waiting.
    Idle,
    /// Started, with this process id.
    Started(u32),
    /// One is at work already; it takes what is waiting along.
    Running,
}

/// Unlinks the trees waiting in `$0`, one after the other, and looks again
/// for ones that arrived meanwhile. Ends after a pass that removed nothing:
/// the folder is empty, or what is left cannot be removed.
///
/// Each tree goes at macOS's utility priority: it gives way to whatever the
/// user and other agents run, and takes about twice as long (measured: 90 s
/// against 44 s for a 370,000-entry node_modules). The background band below
/// it is no use here: the same tree took 37 minutes on a busy machine. Before
/// each tree it looks at the free space again: under `URGENT_FREE_KB`, or with
/// TROVE_DELETE_FAST set, the tree goes at full speed, because the disk needs
/// the room more than the machine needs the quiet.
const DELETER: &str = r#"
quiet() {
  [ -z "$TROVE_DELETE_FAST" ] || return 1
  free=$(/bin/df -k "$0" | /usr/bin/awk 'NR==2 {print $4}')
  [ "${free:-0}" -ge "${URGENT_FREE_KB:-8388608}" ]
}
while :; do
  removed=0
  for d in "$0"/*; do
    [ -e "$d" ] || [ -L "$d" ] || continue
    if quiet; then /usr/sbin/taskpolicy -c utility ${RM:-/bin/rm} -rf "$d"; else ${RM:-/bin/rm} -rf "$d"; fi
    [ -e "$d" ] || [ -L "$d" ] || removed=1
  done
  [ "$removed" = 1 ] || exit 0
done
"#;

/// The lock the one deleter of `bin` holds for as long as it runs.
fn deleter_lock(bin: &Path) -> PathBuf {
    bin.with_extension("lock")
}

/// Starts the deleter for `bin` unless one runs already. There is one per
/// folder at a time: several, each handed everything that waits, walk the
/// same trees and get in each other's way, and APFS unlinks no faster for it.
///
/// It runs in its own session, so whatever started trove (an agent's command,
/// a hook) can end, and be killed with its whole process group, without
/// stopping it.
fn start_deleter(bin: &Path, script: &str) -> std::io::Result<Deleter> {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    // Dot files are not ours: Finder leaves a .DS_Store in a folder it showed.
    let waiting = std::fs::read_dir(bin)?
        .flatten()
        .any(|e| !e.file_name().to_string_lossy().starts_with('.'));
    if !waiting {
        return Ok(Deleter::Idle);
    }
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(deleter_lock(bin))?;
    let fd = lock.as_raw_fd();
    // SAFETY: fd is open for the life of `lock`.
    if unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Ok(Deleter::Running);
    }
    let mut cmd = std::process::Command::new("/bin/sh");
    cmd.arg("-c")
        .arg(script)
        .arg(bin)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    // SAFETY: setsid and fcntl are async-signal-safe and touch no memory.
    unsafe {
        cmd.pre_exec(move || {
            libc::setsid();
            // The deleter keeps the lock: it is released when its last process ends.
            libc::fcntl(fd, libc::F_SETFD, 0);
            Ok(())
        });
    }
    cmd.spawn().map(|c| Deleter::Started(c.id()))
}

/// Restarts deletes an earlier deleter left unfinished (it was killed, the
/// machine restarted, or a tree arrived as it ended). Cheap when there are
/// none, and when one is running.
pub(crate) fn resume_deletes(l: &Layout) {
    let _ = start_deleter(&store_dir(l).join("deleting"), DELETER);
}

fn remove_tree(p: &Path) -> Result<()> {
    match std::fs::remove_dir_all(p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).with_context(|| format!("remove {}", p.display()))
        }
        _ => Ok(()),
    }
}

fn rename(from: &Path, to: &Path) -> Result<()> {
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::rename(from, to).with_context(|| format!("move {} to {}", from.display(), to.display()))
}

impl Store for Checkout {
    /// The folder holding the main checkout, so `<this>/<repo>` is the main checkout.
    fn golden_mount(&self, l: &Layout) -> PathBuf {
        l.source
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| l.source.clone())
    }

    fn golden_reset(&self, _l: &Layout) -> Result<()> {
        Ok(())
    }

    fn golden_create(&self, _l: &Layout, _g: u32) -> Result<()> {
        Ok(())
    }

    fn golden_derive(&self, _l: &Layout, _from: u32, _to: u32) -> Result<()> {
        Ok(())
    }

    fn golden_attach(&self, _l: &Layout, _g: u32) -> Result<()> {
        Ok(())
    }

    fn golden_seal(&self, _l: &Layout, _g: u32) -> Result<()> {
        Ok(())
    }

    fn golden_abort(&self, _l: &Layout) {}

    fn golden_stuck(&self, _l: &Layout) -> bool {
        false
    }

    fn golden_drop(&self, _l: &Layout, _g: u32) -> Result<()> {
        Ok(())
    }

    fn golden_bytes(&self, _l: &Layout, _g: u32) -> u64 {
        0
    }

    fn clone_create(&self, l: &Layout, _g: u32, _name: &str, mount: &Path) -> Result<()> {
        new_copy(l, mount)
    }

    fn clone_attach(&self, _l: &Layout, _name: &str, mount: &Path) -> Result<()> {
        if !mount.is_dir() {
            bail!("{} is gone", mount.display());
        }
        Ok(())
    }

    fn clone_detach(&self, _l: &Layout, _name: &str, _mount: &Path, _force: bool) -> Result<()> {
        Ok(())
    }

    fn clone_delete(&self, l: &Layout, _name: &str, mount: &Path) -> Result<()> {
        recycle::retire(l, mount)
    }

    fn clone_attached(&self, _l: &Layout, _name: &str, mount: &Path) -> bool {
        mount.is_dir()
    }

    fn clone_trash(&self, l: &Layout, mount: &Path, id: &str) -> Result<()> {
        rename(mount, &trash_tree(l, id))
    }

    fn clone_untrash(&self, l: &Layout, id: &str, mount: &Path) -> Result<()> {
        if mount.is_dir() {
            std::fs::remove_dir(mount).with_context(|| format!("{} is not empty", mount.display()))?;
        }
        rename(&trash_tree(l, id), mount)
    }

    fn checkpoints_trash(&self, l: &Layout, name: &str, id: &str) -> Result<()> {
        let from = checkpoints_of(l, name);
        if from.is_dir() {
            rename(&from, &trash_checkpoints(l, id))?;
        }
        Ok(())
    }

    fn checkpoints_untrash(&self, l: &Layout, id: &str, name: &str) -> Result<()> {
        let from = trash_checkpoints(l, id);
        if from.is_dir() {
            rename(&from, &checkpoints_of(l, name))?;
        }
        Ok(())
    }

    fn trash_holds(&self, l: &Layout, id: &str) -> bool {
        trash_tree(l, id).exists()
    }

    fn trash_delete(&self, l: &Layout, id: &str) -> Result<()> {
        recycle::retire(l, &trash_tree(l, id))?;
        delete_soon(l, &trash_checkpoints(l, id))
    }

    fn trash_bytes(&self, l: &Layout, id: &str) -> u64 {
        private_tree_bytes(&trash_tree(l, id))
    }

    fn clone_bytes(&self, _l: &Layout, _name: &str, mount: &Path) -> (u64, u64) {
        (0, private_tree_bytes(mount))
    }

    fn checkpoint_create(&self, l: &Layout, name: &str, mount: &Path, id: &str) -> Result<()> {
        let to = checkpoint_tree(l, name, id);
        remove_tree(&to)?;
        clone_tree(mount, &to)
    }

    fn checkpoint_restore(&self, l: &Layout, name: &str, mount: &Path, id: &str, _force: bool) -> Result<()> {
        let saved = checkpoint_tree(l, name, id);
        if !saved.is_dir() {
            bail!("checkpoint {id} has no copy at {}", saved.display());
        }
        let aside = aside(l, name);
        delete_soon(l, &aside)?;
        rename(mount, &aside)?;
        if let Err(e) = clone_tree(&saved, mount) {
            let _ = rename(&aside, mount);
            return Err(e);
        }
        delete_soon(l, &aside)
    }

    fn rewind_interrupted(&self, l: &Layout, name: &str, mount: &Path) -> bool {
        !mount.exists() && aside(l, name).is_dir()
    }

    fn rewind_undo(&self, l: &Layout, name: &str, mount: &Path) -> Result<()> {
        rename(&aside(l, name), mount)
    }

    fn checkpoint_rename(&self, l: &Layout, name: &str, from: &str, to: &str) -> Result<()> {
        let src = checkpoint_tree(l, name, from);
        if src.exists() {
            rename(&src, &checkpoint_tree(l, name, to))?;
        }
        Ok(())
    }

    fn checkpoints_follow(&self, l: &Layout, from: &str, to: &str) -> Result<()> {
        let src = checkpoints_of(l, from);
        if src.exists() {
            rename(&src, &checkpoints_of(l, to))?;
        }
        Ok(())
    }

    fn checkpoint_delete(&self, l: &Layout, name: &str, id: &str) -> Result<()> {
        delete_soon(l, &checkpoint_tree(l, name, id))
    }

    fn checkpoint_bytes(&self, l: &Layout, name: &str, id: &str) -> u64 {
        private_tree_bytes(&checkpoint_tree(l, name, id))
    }

    fn clone_fork(
        &self,
        _l: &Layout,
        _from: &str,
        from_mount: &Path,
        _to: &str,
        to_mount: &Path,
    ) -> Result<()> {
        if to_mount.is_dir() {
            std::fs::remove_dir(to_mount).with_context(|| format!("{} is not empty", to_mount.display()))?;
        }
        clone_tree(from_mount, to_mount)
    }

    /// Cheap, under the repo lock: the copy itself is made by `spare_attach`,
    /// outside it, since a big checkout takes many seconds to clone.
    fn spare_create(&self, l: &Layout, _g: u32) -> Result<bool> {
        resume_deletes(l);
        std::fs::create_dir_all(l.spare_dir())?;
        Ok(true)
    }

    /// Clones the main checkout into the spare's folder, with the HEAD and
    /// index that go with it, read just before.
    fn spare_attach(&self, l: &Layout) -> Result<()> {
        let (dir, mount) = (l.spare_dir(), l.spare_mount());
        let head = crate::git::head_commit(&l.source)?;
        let staged = dir.join("index.new");
        std::fs::copy(l.source.join(".git/index"), &staged).context("snapshot the main checkout's index")?;
        delete_soon(l, &mount)?;
        new_copy(l, &mount)?;
        let hash_len = match crate::git::out(&l.source, &["rev-parse", "--show-object-format"]).as_deref() {
            Ok("sha256") => 32,
            _ => 20,
        };
        if crate::index_stat::move_index(&l.source, &staged, &mount, &dir.join(SPARE_INDEX), hash_len)
            .is_err()
        {
            std::fs::rename(&staged, dir.join(SPARE_INDEX))?;
        }
        let _ = std::fs::remove_file(&staged);
        std::fs::write(dir.join(SPARE_HEAD), format!("{head}\n"))?;
        Ok(())
    }

    fn spare_attached(&self, l: &Layout) -> bool {
        l.spare_mount().is_dir() && l.spare_dir().join(SPARE_HEAD).is_file()
    }

    /// Moves the spare's folder into place and its HEAD and index into the
    /// clone's state folder, where `new` expects them.
    fn spare_claim(&self, l: &Layout, name: &str, mount: &Path) -> Result<()> {
        let dir = l.spare_dir();
        if mount.is_dir() {
            std::fs::remove_dir(mount).with_context(|| format!("{} is not empty", mount.display()))?;
        }
        rename(&l.spare_mount(), mount)?;
        for f in [SPARE_HEAD, SPARE_INDEX] {
            if let Err(e) = rename(&dir.join(f), &l.clone_dir(name).join(f)) {
                let _ = rename(mount, &l.spare_mount());
                return Err(e);
            }
        }
        Ok(())
    }

    fn spare_discard(&self, l: &Layout) -> Result<()> {
        for f in [SPARE_HEAD, SPARE_INDEX] {
            let _ = std::fs::remove_file(l.spare_dir().join(f));
        }
        recycle::retire(l, &l.spare_mount())
    }

    fn unmount_volume(&self, _l: &Layout, _force: bool) -> Result<bool> {
        Ok(false)
    }

    fn deinit(&self, l: &Layout) -> Result<()> {
        remove_tree(&store_dir(l))
    }
}

/// What deleting a clone-sized tree would free. Not measured: a tree is
/// hundreds of thousands of files, and `new`, `rm` and `ls` ask for it inline.
/// Almost all of it is shared with the main checkout anyway.
fn private_tree_bytes(_p: &Path) -> u64 {
    0
}

#[cfg(test)]
mod deleter_tests {
    use super::*;
    use std::os::fd::AsRawFd;
    use std::time::{Duration, Instant};

    fn bin_with(trees: &[&str]) -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let bin = t.path().canonicalize().unwrap().join("deleting");
        for name in trees {
            let deep = bin.join(name).join("node_modules/pkg");
            std::fs::create_dir_all(&deep).unwrap();
            std::fs::write(deep.join("index.js"), "x").unwrap();
        }
        (t, bin)
    }

    fn left(bin: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(bin)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        v.sort();
        v
    }

    /// Waits for the deleter of `bin` to end: its lock is free again.
    fn ended(bin: &Path) {
        let lock = std::fs::File::create(deleter_lock(bin)).unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        // SAFETY: the fd is open for the life of `lock`.
        while unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            assert!(Instant::now() < until, "the deleter never ended");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The deleter, waiting for a `go` file beside the folder before it starts,
    /// so a test decides when it unlinks. It ends by itself when the folder is
    /// gone, so a failed test leaves no process behind.
    fn held_back() -> String {
        format!("until [ -e \"$0/../go\" ]; do [ -d \"$0\" ] || exit 0; sleep 0.02; done\n{DELETER}")
    }

    /// Starts the deleter. Tests run side by side, and a process another one
    /// forks holds a copy of every open file until it execs, this folder's lock
    /// among them: for that instant the lock looks taken, so this asks again.
    fn started(bin: &Path, script: &str) {
        let until = Instant::now() + Duration::from_secs(20);
        while !matches!(start_deleter(bin, script).unwrap(), Deleter::Started(_)) {
            assert!(Instant::now() < until, "the deleter never started");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn nothing_waiting_starts_nothing() {
        let (_t, bin) = bin_with(&[]);
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join(".DS_Store"), "finder").unwrap();
        assert_eq!(start_deleter(&bin, DELETER).unwrap(), Deleter::Idle);
        assert!(!deleter_lock(&bin).exists());
    }

    #[test]
    fn one_deleter_at_a_time_and_it_takes_late_arrivals() {
        let (_t, bin) = bin_with(&["a"]);
        // The first waits for `go`, so the test decides when it starts unlinking.
        let script = held_back();
        started(&bin, &script);
        // A tree that arrives while it runs starts no second one.
        let late = bin.join("b/src");
        std::fs::create_dir_all(&late).unwrap();
        std::fs::write(late.join("main.rs"), "x").unwrap();
        assert_eq!(start_deleter(&bin, DELETER).unwrap(), Deleter::Running);
        assert_eq!(left(&bin), ["a", "b"]);

        std::fs::write(bin.parent().unwrap().join("go"), "").unwrap();
        ended(&bin);
        assert!(left(&bin).is_empty(), "{:?}", left(&bin));
        // With the lock free again, the next request starts one.
        std::fs::create_dir_all(bin.join("c")).unwrap();
        started(&bin, DELETER);
        ended(&bin);
        assert!(left(&bin).is_empty());
    }

    #[test]
    fn a_tree_goes_at_utility_priority_unless_the_disk_is_low() {
        use std::os::unix::fs::PermissionsExt;
        // An rm that notes the priority it runs at, then removes.
        let (t, bin) = bin_with(&[]);
        let noted = t.path().join("pri");
        let rm = t.path().join("rm");
        std::fs::write(
            &rm,
            format!(
                "#!/bin/sh\n/bin/ps -o pri= -p $$ >> {}\nexec /bin/rm \"$@\"\n",
                noted.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&rm, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Free space is never under 0 KB and always under 2^62 KB.
        for (urgent_under_kb, quiet) in [("0", true), ("4611686018427387904", false)] {
            std::fs::create_dir_all(bin.join("a/src")).unwrap();
            let script = format!("RM={}\nURGENT_FREE_KB={urgent_under_kb}\n{DELETER}", rm.display());
            started(&bin, &script);
            ended(&bin);
            assert!(left(&bin).is_empty());
            let pri = std::fs::read_to_string(&noted).unwrap();
            // macOS runs utility work at priority 20 and the default at 31.
            assert_eq!(pri.trim() == "20", quiet, "priority {pri}");
            std::fs::remove_file(&noted).unwrap();
        }
    }

    #[test]
    fn gives_up_on_a_tree_it_cannot_remove() {
        use std::os::unix::fs::PermissionsExt;
        let (_t, bin) = bin_with(&["stuck", "fine"]);
        let held = bin.join("stuck/node_modules");
        let mode = |m| std::fs::set_permissions(&held, std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o555);
        started(&bin, DELETER);
        ended(&bin);
        assert_eq!(left(&bin), ["stuck"]);
        // Once it can be removed, the next one takes it.
        mode(0o755);
        started(&bin, DELETER);
        ended(&bin);
        assert!(left(&bin).is_empty());
    }
}
