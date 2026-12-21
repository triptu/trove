//! Storage backends. Each one gives ops a golden worktree to warm, numbered
//! golden generations, and O(1) clones of a generation.
//!
//! - macOS (`Asif`, `Sparse`): one disk image per clone. A clone is a
//!   `clonefile(2)` copy of the golden image file, mounted on its own.
//! - Linux (`Btrfs`): one btrfs image per repo, mounted once at the clone
//!   root. The golden worktree and each clone are subvolumes inside it.

#[cfg(target_os = "linux")]
pub(crate) mod btrfs;
#[cfg(target_os = "macos")]
pub(crate) mod checkout;
#[cfg(target_os = "macos")]
pub(crate) mod recycle;
#[cfg(test)]
pub(crate) mod dir;
#[cfg(target_os = "macos")]
mod image;
#[cfg(target_os = "linux")]
mod sys_linux;
#[cfg(target_os = "macos")]
mod sys_macos;

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
compile_error!("clove supports macOS and Linux");

#[cfg(target_os = "linux")]
pub(crate) use sys_linux::fs_used_bytes;
#[cfg(target_os = "linux")]
pub(crate) use sys_linux::proc_info;
#[cfg(target_os = "linux")]
pub(crate) use sys_linux::{is_mounted, users, users_of};
#[cfg(target_os = "macos")]
pub(crate) use sys_macos::proc_info;
#[cfg(target_os = "macos")]
pub(crate) use sys_macos::{fs_type, is_mounted, users, users_of};

use crate::layout::Layout;
use crate::repo::Clove;
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    /// Apple Sparse Image Format via `diskutil image` (macOS 26+). Fastest.
    Asif,
    /// Classic `.sparseimage` via `hdiutil`, for older macOS.
    Sparse,
    /// One btrfs image per repo; clones are subvolume snapshots (Linux).
    Btrfs,
    /// No image: the main checkout is the golden worktree and each clone is a
    /// `clonefile(2)` copy of it in a plain folder (macOS).
    Checkout,
    /// Plain folders, copied; tests only (see `dir`).
    #[cfg(test)]
    Dir,
}

/// Tests run the operations on plain folders (`dir`), whatever the config says.
pub(crate) fn test_store_chosen() -> bool {
    #[cfg(test)]
    return dir::chosen();
    #[cfg(not(test))]
    false
}

impl Backend {
    pub fn detect() -> Result<Self> {
        #[cfg(test)]
        if dir::chosen() {
            return Ok(Self::Dir);
        }
        #[cfg(target_os = "macos")]
        return image::detect();
        #[cfg(target_os = "linux")]
        return btrfs::detect();
    }

    /// The backend this OS uses, without probing tools. For cleanup paths
    /// that run before a repo has a record.
    fn platform_default() -> Self {
        if cfg!(target_os = "macos") {
            Self::Asif
        } else {
            Self::Btrfs
        }
    }

    /// The golden worktree is the main checkout itself, not an image.
    pub fn is_checkout(self) -> bool {
        self == Self::Checkout
    }

    pub fn file_name(self) -> &'static str {
        match self {
            Self::Asif => "image.asif",
            Self::Sparse => "image.sparseimage",
            Self::Btrfs => "pool.btrfs",
            Self::Checkout => "checkout",
            #[cfg(test)]
            Self::Dir => "tree",
        }
    }

    /// The implementation of this backend on this OS.
    pub(crate) fn store(self) -> Result<&'static dyn Store> {
        match self {
            #[cfg(target_os = "macos")]
            Self::Asif => Ok(&image::ASIF),
            #[cfg(target_os = "macos")]
            Self::Sparse => Ok(&image::SPARSE),
            #[cfg(target_os = "linux")]
            Self::Btrfs => Ok(&btrfs::POOL),
            #[cfg(target_os = "macos")]
            Self::Checkout => Ok(&checkout::CHECKOUT),
            #[cfg(test)]
            Self::Dir => Ok(&dir::DIR),
            #[allow(unreachable_patterns)]
            other => bail!(
                "this repo's golden image uses the {other:?} backend, which this OS can't open; \
                 `clove deinit` and `clove init` again"
            ),
        }
    }
}

impl Clove {
    /// The store for this repo's recorded backend, or the OS default before init.
    pub(crate) fn store(&self) -> Result<&'static dyn Store> {
        match self.record()? {
            Some(r) => r.backend.store(),
            None => Backend::platform_default().store(),
        }
    }
}

impl Clove {
    /// Clones share one mounted volume per repo (Linux) rather than one each.
    pub fn shared_volume(&self) -> bool {
        self.record()
            .ok()
            .flatten()
            .map_or(Backend::platform_default(), |r| r.backend)
            == Backend::Btrfs
    }

    /// Unmounts the repo's shared volume unless something uses it (`force`
    /// unmounts lazily). Errors on macOS, where each clone is its own volume.
    pub fn unmount_volume(&self, force: bool) -> Result<()> {
        if !self.store()?.unmount_volume(&self.layout(), force)? {
            bail!("each clone is its own volume here; unmount clones by name");
        }
        Ok(())
    }

    /// Linux: the /etc/fstab line that lets this repo's image mount at its
    /// clone root without sudo, when /etc/fstab doesn't have it yet.
    pub fn missing_fstab_line(&self) -> Option<String> {
        #[cfg(target_os = "linux")]
        if self.shared_volume() {
            let image = btrfs::image_path(&self.layout());
            if btrfs::fstab_target(&image).is_none() {
                return Some(btrfs::fstab_line(&image, &self.config.clone_root));
            }
        }
        None
    }

    /// Appends `line` to /etc/fstab through `sudo tee -a` (asks for a password).
    pub fn add_fstab_line(&self, line: &str) -> Result<()> {
        #[cfg(target_os = "linux")]
        return btrfs::add_fstab_line(line);
        #[cfg(not(target_os = "linux"))]
        bail!("no /etc/fstab line needed here ({line})")
    }
}

/// What ops needs from a backend. Golden generations are numbered as in
/// `golden/gen-N`; a clone is named, and `mount` is where its volume (macOS)
/// or subvolume (btrfs) appears. A store sees only the repo's [`Layout`].
///
/// Callers delete `golden/gen-N`, `clones/<name>` and checkpoint folders
/// themselves after the matching `*_drop`/`*_delete`, so a backend that keeps
/// its storage inside them (macOS images) has nothing to delete there.
pub(crate) trait Store: Sync {
    /// Directory holding the golden worktree (`<this>/<repo>`) while warming.
    fn golden_mount(&self, l: &Layout) -> PathBuf;
    /// Clears what an interrupted init or refresh left at the golden mount.
    fn golden_reset(&self, l: &Layout) -> Result<()>;
    /// Creates generation `g` empty (init).
    fn golden_create(&self, l: &Layout, g: u32) -> Result<()>;
    /// Makes generation `to` a writable copy of `from` (refresh).
    fn golden_derive(&self, l: &Layout, from: u32, to: u32) -> Result<()>;
    /// Makes generation `g` available at the golden mount.
    fn golden_attach(&self, l: &Layout, g: u32) -> Result<()>;
    /// Freezes generation `g` after warming, so clones can be taken from it.
    fn golden_seal(&self, l: &Layout, g: u32) -> Result<()>;
    /// Best-effort undo when init or refresh bails.
    fn golden_abort(&self, l: &Layout);
    /// True when an interrupted refresh left the golden image attached.
    fn golden_stuck(&self, l: &Layout) -> bool;
    /// Deletes generation `g`'s storage outside `golden/gen-N` (if any).
    fn golden_drop(&self, l: &Layout, g: u32) -> Result<()>;
    fn golden_bytes(&self, l: &Layout, g: u32) -> u64;

    /// O(1) copy of generation `g` for clone `name`.
    fn clone_create(&self, l: &Layout, g: u32, name: &str, mount: &Path) -> Result<()>;
    fn clone_attach(&self, l: &Layout, name: &str, mount: &Path) -> Result<()>;
    fn clone_detach(&self, l: &Layout, name: &str, mount: &Path, force: bool) -> Result<()>;
    /// Deletes the clone's storage outside `clones/<name>` (if any).
    fn clone_delete(&self, l: &Layout, name: &str, mount: &Path) -> Result<()>;
    fn clone_attached(&self, l: &Layout, name: &str, mount: &Path) -> bool;
    /// Moves a detached clone's storage that lives outside `clones/<name>`
    /// into trash entry `id` (the state folder moves separately). No copy.
    fn clone_trash(&self, _l: &Layout, _mount: &Path, _id: &str) -> Result<()> {
        Ok(())
    }
    /// Puts trash entry `id`'s storage back as the clone at `mount`.
    fn clone_untrash(&self, _l: &Layout, _id: &str, _mount: &Path) -> Result<()> {
        Ok(())
    }
    /// Moves clone `name`'s checkpoint storage that lives outside its state
    /// folder into trash entry `id`, if it isn't there yet. No copy.
    fn checkpoints_trash(&self, _l: &Layout, _name: &str, _id: &str) -> Result<()> {
        Ok(())
    }
    /// Puts trash entry `id`'s checkpoint storage back as clone `name`'s.
    fn checkpoints_untrash(&self, _l: &Layout, _id: &str, _name: &str) -> Result<()> {
        Ok(())
    }
    /// Whether entry `id` still holds storage outside its folder.
    fn trash_holds(&self, _l: &Layout, _id: &str) -> bool {
        false
    }
    /// Deletes entry `id`'s storage outside its folder (if any).
    fn trash_delete(&self, _l: &Layout, _id: &str) -> Result<()> {
        Ok(())
    }
    /// Bytes only entry `id` holds, its checkpoints included: what deleting it frees.
    fn trash_bytes(&self, l: &Layout, id: &str) -> u64;
    /// (bytes the clone references, bytes only it holds).
    fn clone_bytes(&self, l: &Layout, name: &str, mount: &Path) -> (u64, u64);

    /// Checkpoint `id` of clone `name`: an O(1), frozen copy of its storage as
    /// it is now, mounted or not. Writes still in the kernel are flushed first.
    fn checkpoint_create(&self, l: &Layout, name: &str, mount: &Path, id: &str) -> Result<()>;
    /// Makes checkpoint `id` the clone's storage again and mounts it. The old
    /// storage is gone after. Refuses while the clone is busy, unless `force`.
    fn checkpoint_restore(&self, l: &Layout, name: &str, mount: &Path, id: &str, force: bool) -> Result<()>;
    /// A `checkpoint_restore` died after moving the clone's storage aside and
    /// before putting the checkpoint's copy in its place: the clone has none.
    fn rewind_interrupted(&self, _l: &Layout, _name: &str, _mount: &Path) -> bool {
        false
    }
    /// Moves that storage back: the clone is as it was before the rewind.
    fn rewind_undo(&self, _l: &Layout, _name: &str, _mount: &Path) -> Result<()> {
        Ok(())
    }
    /// Moves checkpoint storage from `from` to `to` (state dirs move separately).
    fn checkpoint_rename(&self, l: &Layout, name: &str, from: &str, to: &str) -> Result<()>;
    /// After clone `from` was renamed `to`: moves its checkpoints' storage
    /// that lives outside its state dir (which moved with it).
    fn checkpoints_follow(&self, _l: &Layout, _from: &str, _to: &str) -> Result<()> {
        Ok(())
    }
    /// Deletes the checkpoint's storage outside its state dir (if any).
    fn checkpoint_delete(&self, l: &Layout, name: &str, id: &str) -> Result<()>;
    /// Bytes only this checkpoint holds: what dropping it frees.
    fn checkpoint_bytes(&self, l: &Layout, name: &str, id: &str) -> u64;
    /// O(1) copy of clone `from`, as it is now, as the storage of clone `to`
    /// (not mounted yet). Like `clone_create`, from a clone instead of a golden.
    fn clone_fork(&self, l: &Layout, from: &str, from_mount: &Path, to: &str, to_mount: &Path) -> Result<()>;

    /// Spare: a copy of generation `g` made and mounted ahead of time, so
    /// `new` only moves it into place. Ok(false) when the backend has none.
    fn spare_create(&self, _l: &Layout, _g: u32) -> Result<bool> {
        Ok(false)
    }
    fn spare_attach(&self, _l: &Layout) -> Result<()> {
        Ok(())
    }
    fn spare_attached(&self, _l: &Layout) -> bool {
        false
    }
    /// Makes the spare clone `name`, mounted at `mount`. On error the spare
    /// stays where it was.
    fn spare_claim(&self, _l: &Layout, _name: &str, _mount: &Path) -> Result<()> {
        bail!("this backend keeps no spare")
    }
    /// Detaches the spare and deletes its storage.
    fn spare_discard(&self, _l: &Layout) -> Result<()> {
        Ok(())
    }

    /// Unmounts the volume all clones share, when the backend has one.
    /// Ok(false) when clones are mounted one by one (macOS).
    fn unmount_volume(&self, l: &Layout, force: bool) -> Result<bool>;

    /// Releases repo-wide storage before `deinit` deletes the state folder.
    fn deinit(&self, l: &Layout) -> Result<()>;
}

/// A process with files (or its cwd) open on a volume.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct VolumeUser {
    pub pid: i32,
    pub command: String,
    /// TCP ports it listens on.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<u16>,
}

/// A process as the kernel describes it (`proc_pidinfo`, /proc).
#[derive(Debug, Clone)]
pub(crate) struct ProcInfo {
    pub ppid: i32,
    pub uid: u32,
    /// The kernel's short name (16 chars; a version number for some CLIs).
    pub comm: String,
    pub exe: Option<PathBuf>,
    /// Unix seconds; None when the kernel won't say (another user's process).
    pub started: Option<u64>,
    /// argv; None when the kernel won't say.
    pub args: Option<Vec<String>>,
}

/// A human name for a process holding a volume, from its full command line.
pub(crate) fn describe(u: &VolumeUser) -> String {
    let args = proc_info(u.pid)
        .and_then(|i| i.args)
        .map(|a| a.join(" "))
        .unwrap_or_default();
    friendly_name(&u.command, &args)
}

/// "git fsmonitor", "turbo daemon (node)": what a daemon is, from its
/// command line; else `command`.
pub(crate) fn friendly_name(command: &str, args: &str) -> String {
    let args = args.to_lowercase();
    let named = [
        ("fsmonitor--daemon", "git fsmonitor"),
        ("bazel", "bazel"),
        ("gradle", "gradle daemon"),
        ("kotlin-daemon", "kotlin daemon"),
        ("turbo", "turbo daemon"),
        ("nx/", "nx daemon"),
        ("watchman", "watchman"),
    ];
    match named.iter().find(|(needle, _)| args.contains(needle)) {
        Some((_, name)) if !name.contains(command) => format!("{name} ({command})"),
        Some((_, name)) => name.to_string(),
        None => command.to_string(),
    }
}

/// Stops every process using the volume: SIGTERM, then SIGKILL after `grace`.
/// Only for volumes clove owns outright (the golden image while warming), where
/// anything still running is a daemon a warm step started (bazel, gradle, turbo).
pub(crate) fn stop_users(mount_point: &Path, grace: std::time::Duration) -> Vec<VolumeUser> {
    let users = users(mount_point);
    stop(&users, grace);
    users
}

/// Background servers started from inside `mount` (a turbo, nx or bazel
/// daemon): their executable lives there and init is their parent, so no
/// terminal or editor owns them, and they can't outlive the volume. Left
/// alone, they hold a removed clone forever (and some spin once their files
/// are gone). Stops them and returns them.
pub(crate) fn stop_orphan_daemons(mount: &Path, grace: std::time::Duration) -> Vec<VolumeUser> {
    let roots = [
        mount.to_path_buf(),
        mount.canonicalize().unwrap_or(mount.to_path_buf()),
    ];
    let orphans: Vec<VolumeUser> = users(mount)
        .into_iter()
        .filter(|u| {
            proc_parent_and_exe(u.pid)
                .is_some_and(|(ppid, exe)| ppid == 1 && roots.iter().any(|r| exe.starts_with(r)))
        })
        .collect();
    stop(&orphans, grace);
    orphans
}

pub(crate) fn proc_args(pid: i32) -> Option<Vec<String>> {
    proc_info(pid)?.args
}

/// Every process: (pid, parent pid, executable).
pub(crate) fn processes() -> Vec<(i32, i32, PathBuf)> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_dir("/proc")
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
                    .filter_map(|pid| proc_parent_and_exe(pid).map(|(pp, exe)| (pid, pp, exe)))
                    .collect()
            })
            .unwrap_or_default()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let Ok(out) = std::process::Command::new("ps")
            .args(["-axo", "pid=,ppid=,comm="])
            .output()
        else {
            return vec![];
        };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(parse_ps_line)
            .collect()
    }
}

/// `  123     1 /path/may have spaces/bin` from `ps -o pid=,ppid=,comm=`.
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn parse_ps_line(l: &str) -> Option<(i32, i32, PathBuf)> {
    let (pid, rest) = l.trim_start().split_once(char::is_whitespace)?;
    let (ppid, exe) = rest.trim_start().split_once(char::is_whitespace)?;
    Some((pid.parse().ok()?, ppid.parse().ok()?, PathBuf::from(exe.trim())))
}

/// Stops these processes: TERM, then KILL after `grace`.
pub(crate) fn stop_processes(pids: &[i32], grace: std::time::Duration) {
    let users: Vec<VolumeUser> = pids
        .iter()
        .map(|&pid| VolumeUser {
            pid,
            ..Default::default()
        })
        .collect();
    stop(&users, grace);
}

fn proc_parent_and_exe(pid: i32) -> Option<(i32, PathBuf)> {
    proc_info(pid).and_then(|i| Some((i.ppid, i.exe?)))
}

fn proc_uid(pid: i32) -> Option<u32> {
    proc_info(pid).map(|i| i.uid)
}

/// Whether clove may signal this process at all: the user's own, never
/// launchd or clove itself. A last guard behind every caller's own checks.
pub(crate) fn may_stop(pid: i32) -> bool {
    // SAFETY: getuid has no preconditions.
    let me = unsafe { libc::getuid() };
    pid > 1 && pid as u32 != std::process::id() && proc_uid(pid) == Some(me)
}

fn stop(users: &[VolumeUser], grace: std::time::Duration) {
    let users: Vec<&VolumeUser> = users.iter().filter(|u| may_stop(u.pid)).collect();
    if users.is_empty() {
        return;
    }
    for u in &users {
        // SAFETY: kill(2) with a pid we just read; no memory involved.
        unsafe { libc::kill(u.pid, libc::SIGTERM) };
    }
    let deadline = std::time::Instant::now() + grace;
    while std::time::Instant::now() < deadline {
        // SAFETY: signal 0 only checks existence.
        if users.iter().all(|u| unsafe { libc::kill(u.pid, 0) } != 0) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    for u in &users {
        // SAFETY: as above.
        unsafe { libc::kill(u.pid, libc::SIGKILL) };
    }
}

#[cfg(test)]
mod daemon_tests {
    use super::*;

    #[test]
    fn reads_a_process_parent_and_executable() {
        // The real binary: a PATH `sleep` may be a coreutils multicall link.
        let mut child = std::process::Command::new("/bin/sleep").arg("5").spawn().unwrap();
        let (ppid, exe) = proc_parent_and_exe(child.id() as i32).unwrap();
        child.kill().unwrap();
        let _ = child.wait();
        assert_eq!(ppid, std::process::id() as i32);
        assert!(exe.to_string_lossy().ends_with("sleep"), "{}", exe.display());
    }

    #[test]
    fn parses_ps_lines_with_spaces_in_paths() {
        assert_eq!(
            parse_ps_line("  4242     1 /Users/a b/x.clove/c/bin/turbo"),
            Some((4242, 1, PathBuf::from("/Users/a b/x.clove/c/bin/turbo")))
        );
        assert_eq!(parse_ps_line("garbage"), None);
    }

    #[test]
    fn never_stops_launchd_itself_or_another_users_process() {
        assert!(!may_stop(0));
        assert!(!may_stop(1));
        assert!(!may_stop(std::process::id() as i32));
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        assert!(may_stop(child.id() as i32), "our own child");
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn lists_this_process() {
        let me = std::process::id() as i32;
        let exe = std::env::current_exe().unwrap();
        let found = processes().into_iter().find(|(p, _, _)| *p == me).unwrap();
        assert_eq!(found.2.file_name(), exe.file_name());
    }

    #[test]
    fn a_daemon_with_a_live_parent_is_not_an_orphan() {
        let tmp = tempfile::tempdir().unwrap();
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .current_dir(tmp.path())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let stopped = stop_orphan_daemons(tmp.path(), std::time::Duration::from_secs(1));
        let alive = child.try_wait().unwrap().is_none();
        child.kill().unwrap();
        let _ = child.wait();
        assert!(stopped.is_empty());
        assert!(alive);
    }
}
