use anyhow::{Context, Result, bail};
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// <sys/clonefile.h>; libc doesn't export it.
#[cfg(target_os = "macos")]
const CLONE_NOFOLLOW: u32 = 0x0001;

/// Copy-on-write clone of a single file (or directory) with `clonefile(2)`.
/// O(1) for a file, which is the whole point: an image clone costs one syscall.
#[cfg(target_os = "macos")]
pub(crate) fn clonefile(src: &Path, dst: &Path) -> Result<()> {
    let s = CString::new(src.as_os_str().as_bytes())?;
    let d = CString::new(dst.as_os_str().as_bytes())?;
    // CLONE_NOFOLLOW: a symlink is cloned as the link, not as what it points to.
    // SAFETY: both pointers are valid NUL-terminated strings for the call.
    let rc = unsafe { libc::clonefile(s.as_ptr(), d.as_ptr(), CLONE_NOFOLLOW) };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        bail!(
            "clonefile {} -> {}: {err} (both paths must be on the same APFS volume)",
            src.display(),
            dst.display()
        );
    }
    Ok(())
}

/// Runs a command and returns trimmed stdout, failing with stderr on non-zero exit.
pub(crate) fn run(cmd: &mut Command) -> Result<String> {
    let out = output(cmd)?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn output(cmd: &mut Command) -> Result<Output> {
    let desc = describe(cmd);
    let out = cmd.output().with_context(|| format!("running {desc}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let msg = if stderr.trim().is_empty() {
            stdout.trim().to_string()
        } else {
            stderr.trim().to_string()
        };
        bail!("{desc} failed ({}): {msg}", out.status);
    }
    Ok(out)
}

pub(crate) fn describe(cmd: &Command) -> String {
    let mut s = cmd.get_program().to_string_lossy().to_string();
    for a in cmd.get_args() {
        s.push(' ');
        s.push_str(&a.to_string_lossy());
    }
    s
}

/// `f` over `items` on up to `workers` threads, answers in `items`' order.
pub(crate) fn par_map<T: Sync, R: Send>(items: &[T], workers: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    if items.len() < 2 || workers < 2 {
        return items.iter().map(f).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut out: Vec<(usize, R)> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers.min(items.len()))
            .map(|_| {
                s.spawn(|| {
                    let mut mine = vec![];
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(item) = items.get(i) else { break };
                        mine.push((i, f(item)));
                    }
                    mine
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
            .collect()
    });
    out.sort_by_key(|(i, _)| *i);
    out.into_iter().map(|(_, r)| r).collect()
}

pub fn which(bin: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(bin))
        .find(|p| p.is_file())
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// Expands `~` and `{key}` placeholders.
pub(crate) fn expand(template: &str, vars: &[(&str, &str)]) -> PathBuf {
    let mut s = template.to_string();
    if let Some(rest) = s.strip_prefix("~/") {
        s = format!("{}/{rest}", home().display());
    }
    for (k, v) in vars {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    PathBuf::from(s)
}

/// Allocated bytes on disk (what `du` reports), not the apparent size.
#[cfg(target_os = "macos")]
pub(crate) fn allocated_bytes(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).map(|m| m.blocks() * 512).unwrap_or(0)
}

/// Bytes of `path` not shared with any clone: what deleting it would free.
/// Uses APFS's ATTR_CMNEXT_PRIVATESIZE; falls back to allocated size.
#[cfg(target_os = "macos")]
pub(crate) fn private_bytes(path: &Path) -> u64 {
    // The kernel walks every extent of the file for this, under a lock all
    // callers share: on a big image one call takes seconds of system time,
    // and concurrent calls only make each other slower. One at a time.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = ONE.lock().unwrap_or_else(|e| e.into_inner());
    private_bytes_now(path)
}

#[cfg(target_os = "macos")]
fn private_bytes_now(path: &Path) -> u64 {
    let Ok(c) = CString::new(path.as_os_str().as_bytes()) else {
        return 0;
    };
    // SAFETY: zeroed attrlist is valid; we set the fields getattrlist reads.
    let mut al: libc::attrlist = unsafe { std::mem::zeroed() };
    al.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
    al.forkattr = libc::ATTR_CMNEXT_PRIVATESIZE;
    #[repr(C, packed(4))]
    struct Buf {
        len: u32,
        private: libc::off_t,
    }
    let mut buf = Buf { len: 0, private: 0 };
    // SAFETY: buf is large enough for the one attribute requested.
    let rc = unsafe {
        libc::getattrlist(
            c.as_ptr(),
            (&mut al as *mut libc::attrlist).cast(),
            (&mut buf as *mut Buf).cast(),
            std::mem::size_of::<Buf>(),
            libc::FSOPT_ATTR_CMN_EXTENDED,
        )
    };
    if rc != 0 {
        return allocated_bytes(path);
    }
    let private = buf.private;
    private.max(0) as u64
}

/// (free, total) bytes of the filesystem holding `path`, as an unprivileged
/// user can use them.
// statvfs field widths differ between macOS and Linux.
#[allow(clippy::useless_conversion)]
pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
    let c = CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: zeroed statvfs is valid; statvfs fills it.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: c is a valid C string and st a valid out pointer.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let frsize = u64::from(st.f_frsize);
    Some((u64::from(st.f_bavail) * frsize, u64::from(st.f_blocks) * frsize))
}

pub(crate) fn random_hex(bytes: usize) -> Result<String> {
    use std::io::Read;
    let mut buf = vec![0u8; bytes];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut buf)?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// An env var set to anything but empty or `0`.
pub(crate) fn env_flag(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty() && v != "0")
}

/// Replaces `path` so readers see the old or the new content, never a mix,
/// even with several clove processes writing it or after a crash. The parent
/// must exist. A new file gets mode 0o666 minus the umask; an existing one
/// keeps its permissions.
pub(crate) fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    write_atomic_mode(path, data, 0o666)
}

/// [`write_atomic`], creating a new file with `mode` (minus the umask).
pub(crate) fn write_atomic_mode(path: &Path, data: &[u8], mode: u32) -> Result<()> {
    use std::io::{ErrorKind, Write};
    use std::os::unix::fs::OpenOptionsExt;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let (tmp, mut file) = loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = parent.join(format!(".clove-{}-{n}.tmp", std::process::id()));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&tmp)
        {
            Ok(file) => break (tmp, file),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).with_context(|| format!("create {}", tmp.display())),
        }
    };
    let result = (|| -> std::io::Result<()> {
        file.write_all(data)?;
        match std::fs::metadata(path) {
            Ok(meta) => file.set_permissions(meta.permissions())?,
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.with_context(|| format!("write {}", path.display()))
}

/// Advisory exclusive lock on a file, released on drop.
pub struct FileLock(std::fs::File);

impl FileLock {
    pub fn acquire(path: &Path) -> Result<Self> {
        use std::os::fd::AsRawFd;
        let f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)
            .with_context(|| format!("open lock {}", path.display()))?;
        // SAFETY: fd is valid for the lifetime of `f`.
        let rc = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) };
        if rc != 0 {
            bail!("lock {}: {}", path.display(), std::io::Error::last_os_error());
        }
        Ok(Self(f))
    }

    /// Fails immediately when another process holds the lock.
    pub fn try_acquire(path: &Path) -> Result<Self> {
        let f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)?;
        Self::try_lock(f, path)
    }

    /// Like [`FileLock::try_acquire`], but fails when `path` is missing
    /// instead of creating it.
    pub fn try_acquire_existing(path: &Path) -> Result<Self> {
        let f = std::fs::OpenOptions::new().write(true).open(path)?;
        Self::try_lock(f, path)
    }

    /// Like [`FileLock::acquire`], calling `waiting` with the time waited so
    /// far after `first` and then every `every`, while someone else holds it.
    pub fn acquire_patiently(
        path: &Path,
        first: std::time::Duration,
        every: std::time::Duration,
        mut waiting: impl FnMut(std::time::Duration),
    ) -> Result<Self> {
        if let Ok(lock) = Self::try_acquire(path) {
            return Ok(lock);
        }
        let start = std::time::Instant::now();
        let (tx, rx) = std::sync::mpsc::channel();
        let owned = path.to_path_buf();
        // A blocking flock keeps the kernel's wake-up order; polling with
        // LOCK_NB would lose to every blocked waiter.
        std::thread::spawn(move || {
            let _ = tx.send(Self::acquire(&owned));
        });
        let mut next = first;
        loop {
            match rx.recv_timeout(next.saturating_sub(start.elapsed())) {
                Ok(lock) => return lock,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    waiting(start.elapsed());
                    next += every;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    bail!("lock {}: waiter died", path.display())
                }
            }
        }
    }

    /// Records who holds the lock, for those waiting on it ([`LockHolder::read`]).
    pub fn note_holder(&self) {
        use std::io::{Seek, Write};
        let mut f = &self.0;
        let line = format!("{} {} {}\n", std::process::id(), now_unix(), process_label());
        let _ = f.set_len(0);
        let _ = f.seek(std::io::SeekFrom::Start(0));
        let _ = f.write_all(line.as_bytes());
    }

    fn try_lock(f: std::fs::File, path: &Path) -> Result<Self> {
        use std::os::fd::AsRawFd;
        // SAFETY: fd is valid for the lifetime of `f`.
        let rc = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            bail!("{} is held by another clove process", path.display());
        }
        Ok(Self(f))
    }
}

/// The last process that took a lock with [`FileLock::note_holder`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockHolder {
    pub pid: u32,
    /// Unix time it took the lock.
    pub since: u64,
    /// Its command, like `clove refresh --all-repos`.
    pub what: String,
}

impl LockHolder {
    pub fn read(path: &Path) -> Option<Self> {
        Self::parse(&std::fs::read_to_string(path).ok()?)
    }

    pub(crate) fn parse(s: &str) -> Option<Self> {
        let mut it = s.lines().next()?.splitn(3, ' ');
        Some(Self {
            pid: it.next()?.parse().ok()?,
            since: it.next()?.parse().ok()?,
            what: it.next().unwrap_or("").trim().to_string(),
        })
    }

    /// "`clove gc` (pid 12) has held it for 3m", or a vaguer line when the
    /// record is missing or left by a process that is gone.
    pub fn describe(holder: Option<&Self>) -> String {
        // SAFETY: signal 0 only checks that the pid exists.
        match holder.filter(|h| unsafe { libc::kill(h.pid as i32, 0) } == 0) {
            Some(h) => format!(
                "`{}` (pid {}) has held it for {}",
                if h.what.is_empty() { "clove" } else { &h.what },
                h.pid,
                human_age(now_unix().saturating_sub(h.since))
            ),
            None => "another clove process holds it".into(),
        }
    }
}

/// This process's command line, short: `clove refresh --all-repos --if-stale`.
pub(crate) fn process_label() -> String {
    let mut args = std::env::args();
    let exe = args
        .next()
        .map(|a| {
            Path::new(&a)
                .file_name()
                .map_or(a.clone(), |n| n.to_string_lossy().to_string())
        })
        .unwrap_or_default();
    let rest: Vec<String> = args.filter(|a| !a.contains('\n')).take(4).collect();
    let s = std::iter::once(exe).chain(rest).collect::<Vec<_>>().join(" ");
    s.chars().take(120).collect()
}

impl Drop for FileLock {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        // SAFETY: fd is still open.
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

pub fn human_bytes(b: u64) -> String {
    const UNITS: [&str; 5] = ["B", "K", "M", "G", "T"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b}B")
    } else if v < 10.0 {
        format!("{v:.1}{}", UNITS[i])
    } else {
        format!("{v:.0}{}", UNITS[i])
    }
}

/// `500ms`, `1.2s`, `2m05s`.
pub fn human_ms(ms: f64) -> String {
    if ms < 1000.0 {
        format!("{}ms", ms.round() as u64)
    } else if ms < 60_000.0 {
        format!("{:.1}s", ms / 1000.0)
    } else {
        format!(
            "{}m{:02}s",
            (ms / 60_000.0) as u64,
            ((ms % 60_000.0) / 1000.0) as u64
        )
    }
}

/// Shortens `$HOME/...` to `~/...`. An empty or `/` home (a service's
/// environment) would match every path.
pub fn tilde(p: &Path) -> String {
    let home = home();
    match p.strip_prefix(&home) {
        Ok(rest) if !home.as_os_str().is_empty() && home != Path::new("/") => {
            format!("~/{}", rest.display())
        }
        _ => p.display().to_string(),
    }
}

pub fn human_age(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m", secs / 60),
        3600..=86_399 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(human_ms(8.2), "8ms");
        assert_eq!(human_ms(500.0), "500ms");
        assert_eq!(human_ms(999.4), "999ms");
        assert_eq!(human_ms(1240.0), "1.2s");
        assert_eq!(human_ms(125_000.0), "2m05s");
    }

    #[test]
    fn tilde_shortens_only_under_home() {
        let h = home();
        if h.as_os_str().is_empty() || h == Path::new("/") {
            return;
        }
        assert_eq!(tilde(&h.join("src/mono")), "~/src/mono");
        assert_eq!(tilde(Path::new("/opt/x")), "/opt/x");
    }

    #[test]
    fn expands_templates() {
        let p = expand(
            "{repo_parent}/{repo}.clove",
            &[("repo", "mono"), ("repo_parent", "/src")],
        );
        assert_eq!(p, PathBuf::from("/src/mono.clove"));
    }

    #[test]
    fn concurrent_atomic_writes_never_mix() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("meta.json");
        write_atomic(&path, b"first").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let bodies: Vec<Vec<u8>> = (0..8u8).map(|i| vec![b'a' + i; 64 << 10]).collect();
        std::thread::scope(|s| {
            for b in &bodies {
                let path = &path;
                s.spawn(move || {
                    for _ in 0..20 {
                        write_atomic(path, b).unwrap();
                    }
                });
            }
        });
        let got = std::fs::read(&path).unwrap();
        assert!(bodies.contains(&got), "a torn write");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let left: Vec<_> = std::fs::read_dir(d.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(left, ["meta.json"]);
    }

    #[test]
    fn human_units() {
        assert_eq!(human_bytes(512), "512B");
        assert_eq!(human_bytes(3 * 1024 * 1024 * 1024 / 2), "1.5G");
        assert_eq!(human_age(7200), "2h");
    }

    #[test]
    fn a_lock_holder_reads_back_and_a_dead_one_is_vague() {
        let h = LockHolder::parse("42 1700000000 clove refresh --all-repos\n").unwrap();
        assert_eq!(
            h,
            LockHolder {
                pid: 42,
                since: 1_700_000_000,
                what: "clove refresh --all-repos".into()
            }
        );
        assert_eq!(LockHolder::parse("").map(|h| h.pid), None);
        assert_eq!(LockHolder::parse("x 1 y"), None);
        let me = LockHolder {
            pid: std::process::id(),
            since: now_unix() - 130,
            what: "clove gc".into(),
        };
        assert!(
            LockHolder::describe(Some(&me)).starts_with("`clove gc` (pid "),
            "{}",
            LockHolder::describe(Some(&me))
        );
        assert!(LockHolder::describe(Some(&me)).ends_with("for 2m"));
        let gone = LockHolder {
            pid: i32::MAX as u32,
            ..me
        };
        assert_eq!(
            LockHolder::describe(Some(&gone)),
            "another clove process holds it"
        );
        assert_eq!(LockHolder::describe(None), "another clove process holds it");
    }
}

#[cfg(all(test, target_os = "macos"))]
mod private_size_tests {
    #[test]
    fn clone_shares_blocks() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a");
        std::fs::write(&a, vec![7u8; 4 << 20]).unwrap();
        let b = d.path().join("b");
        super::clonefile(&a, &b).unwrap();
        assert!(
            super::private_bytes(&b) < 1 << 20,
            "fresh clone shares its blocks"
        );
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&b).unwrap();
            f.write_all(&vec![9u8; 4 << 20]).unwrap();
            // APFS allocates on flush; measuring before it can read low.
            f.sync_all().unwrap();
        }
        assert!(super::private_bytes(&b) >= 4 << 20);
    }

    /// `cargo test -p clove-core --release -- --ignored private_size_under_load --nocapture`
    /// A clone with 100k extents of its own, measured by 20 threads at once
    /// (a UI's refetches piling up), raw and one call at a time.
    #[test]
    #[ignore]
    fn private_size_under_load() {
        use std::io::{Seek, SeekFrom, Write};
        use std::time::Instant;
        const BLOCKS: u64 = 100_000;
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        let blk = vec![7u8; 4096];
        let mut f = std::fs::File::create(&a).unwrap();
        for i in 0..BLOCKS {
            f.seek(SeekFrom::Start(i * 8192)).unwrap();
            f.write_all(&blk).unwrap();
        }
        f.sync_all().unwrap();
        super::clonefile(&a, &b).unwrap();
        let mut f = std::fs::OpenOptions::new().write(true).open(&b).unwrap();
        for i in (0..BLOCKS).step_by(2) {
            f.seek(SeekFrom::Start(i * 8192)).unwrap();
            f.write_all(&[9u8; 4096]).unwrap();
        }
        f.sync_all().unwrap();
        let run = |name: &str, measure: fn(&std::path::Path) -> u64| {
            let start = Instant::now();
            std::thread::scope(|s| {
                for _ in 0..20 {
                    s.spawn(|| {
                        for _ in 0..5 {
                            measure(&b);
                        }
                    });
                }
            });
            let ms = start.elapsed().as_millis();
            println!("{name}: 100 calls on 20 threads in {ms} ms");
        };
        let one = Instant::now();
        super::private_bytes_now(&b);
        println!("one call alone: {} ms", one.elapsed().as_millis());
        run("raw", super::private_bytes_now);
        run("one at a time", super::private_bytes);
    }
}
