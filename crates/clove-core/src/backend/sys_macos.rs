//! macOS mount queries (statfs), detaching with diskutil, volume users via lsof.

use super::VolumeUser;
use crate::error::Refusal;
use crate::util::{output, run};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Unmounts and detaches the image mounted at `mount_point`. With `force`,
/// processes holding files open lose them.
pub fn detach(mount_point: &Path, force: bool) -> Result<()> {
    if !is_mounted(mount_point) {
        return Ok(());
    }
    let want = mount_point
        .canonicalize()
        .unwrap_or_else(|_| mount_point.to_path_buf());
    let image = attached().into_iter().find(|a| a.mounts.contains(&want));
    unmount(mount_point, force)?;
    match image {
        Some(a) => eject_image(&a),
        None => Ok(()),
    }
}

/// An image as `hdiutil info` lists it.
#[derive(Debug, PartialEq)]
struct Attached {
    image: PathBuf,
    /// The whole disk the image is attached as.
    dev: String,
    mounts: Vec<PathBuf>,
}

fn attached() -> Vec<Attached> {
    Command::new("hdiutil")
        .arg("info")
        .output()
        .map(|o| parse_hdiutil_info(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}

fn parse_hdiutil_info(text: &str) -> Vec<Attached> {
    let mut out = vec![];
    for block in text.split("\n====").skip(1) {
        let (mut image, mut dev, mut mounts) = (None, None, vec![]);
        for line in block.lines() {
            if line.starts_with("image-path") {
                image = line.split_once(": ").map(|(_, p)| PathBuf::from(p.trim()));
            } else if line.starts_with("/dev/") {
                let mut f = line.split('\t').map(str::trim);
                dev = dev.or(f.next().map(String::from));
                mounts.extend(f.nth(1).filter(|m| !m.is_empty()).map(PathBuf::from));
            }
        }
        if let (Some(image), Some(dev)) = (image, dev) {
            out.push(Attached { image, dev, mounts });
        }
    }
    out
}

/// `diskutil eject` of a mount point can unmount the volume yet fail to
/// detach the image, when something holds its disk for a moment (seen on CI
/// runners). The image then stays attached with nothing mounted, and every
/// later attach of it fails with "no mountable file systems". Eject the
/// image's disk until `hdiutil info` no longer lists it.
fn eject_image(a: &Attached) -> Result<()> {
    let mut last = None;
    for wait_ms in [0, 300, 700, 1500, 3000, 5000] {
        std::thread::sleep(std::time::Duration::from_millis(wait_ms));
        if !attached().iter().any(|b| b.dev == a.dev && b.image == a.image) {
            return Ok(());
        }
        match output(Command::new("diskutil").arg("eject").arg(&a.dev)) {
            Ok(_) => return Ok(()),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("still attached")))
        .with_context(|| format!("detach {} ({})", a.image.display(), a.dev))
}

/// Ejects `image` if it is attached with nothing mounted, as an unmount that
/// did not detach leaves it.
pub fn eject_unmounted(image: &Path) -> Result<()> {
    let image = image.canonicalize().unwrap_or_else(|_| image.to_path_buf());
    match attached()
        .into_iter()
        .find(|a| a.image == image && a.mounts.is_empty())
    {
        Some(a) => eject_image(&a),
        None => Ok(()),
    }
}

#[cfg(test)]
pub(super) fn attached_dev(image: &Path) -> Option<String> {
    let image = image.canonicalize().ok()?;
    attached().into_iter().find(|a| a.image == image).map(|a| a.dev)
}

fn unmount(mount_point: &Path, force: bool) -> Result<()> {
    let mut plain = output(Command::new("diskutil").arg("eject").arg(mount_point));
    // Nobody we can see holds it: a system service (Spotlight on a fresh
    // volume) does, briefly. Wait it out before calling the volume busy.
    for wait_ms in [300, 700, 1500] {
        if plain.is_ok() || !is_mounted(mount_point) || !users(mount_point).is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(wait_ms));
        plain = output(Command::new("diskutil").arg("eject").arg(mount_point));
    }
    if plain.is_ok() || !is_mounted(mount_point) {
        return Ok(());
    }
    if !force {
        let busy = Refusal::Busy {
            users: users(mount_point),
        };
        return plain.map(|_| ()).context(busy);
    }
    // A volume mounted moments ago can be held by Spotlight or fseventsd for a
    // beat, and even a forced unmount refuses then: stop what we can, retry.
    let mut last: Result<()> = Ok(());
    for attempt in 0..4 {
        if attempt > 0 {
            super::stop_users(mount_point, std::time::Duration::from_millis(500));
            std::thread::sleep(std::time::Duration::from_millis(500 * attempt));
        }
        last = run(Command::new("diskutil")
            .args(["unmount", "force"])
            .arg(mount_point))
        .map(|_| ());
        if last.is_ok() || !is_mounted(mount_point) {
            last = Ok(());
            break;
        }
    }
    last
}

/// Commits everything written to the volume mounted at `mount_point` down
/// to its image file: F_FULLFSYNC makes APFS write a checkpoint and flush the
/// device, which the disk image driver passes to the backing file. Without
/// it, a `clonefile` of a mounted image misses the last second of writes.
pub fn flush(mount_point: &Path) -> Result<()> {
    use std::os::fd::AsRawFd;
    let dir = std::fs::File::open(mount_point).with_context(|| format!("open {}", mount_point.display()))?;
    // SAFETY: fcntl on an fd we own; F_FULLFSYNC takes no argument.
    let rc = unsafe { libc::fcntl(dir.as_raw_fd(), libc::F_FULLFSYNC) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error())
            .with_context(|| format!("flush {}", mount_point.display()));
    }
    Ok(())
}

fn statfs(path: &Path) -> Option<libc::statfs> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: zeroed statfs is a valid out-parameter; c is NUL-terminated.
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statfs(c.as_ptr(), &mut st) };
    (rc == 0).then_some(st)
}

fn c_chars(buf: &[libc::c_char]) -> String {
    let bytes: Vec<u8> = buf.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// True when a filesystem is mounted exactly at `path`.
pub fn is_mounted(path: &Path) -> bool {
    let Some(st) = statfs(path) else { return false };
    let on = PathBuf::from(c_chars(&st.f_mntonname));
    let want = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    on == want
}

/// Filesystem type name of the volume holding `path` ("apfs", "hfs", ...).
pub fn fs_type(path: &Path) -> Option<String> {
    statfs(path).map(|st| c_chars(&st.f_fstypename))
}

/// Processes using the filesystem mounted at `mount_point`. clove's own UIs
/// holding only directory fds don't count: those are FSEvents watch roots,
/// opened `O_EVTONLY`, which never keep a volume from unmounting.
pub fn users(mount_point: &Path) -> Vec<VolumeUser> {
    users_of(&[mount_point.to_path_buf()]).pop().unwrap_or_default()
}

/// [`users`] of several mounts, in their order, with each user's listening
/// TCP ports. One lsof: it walks every process whatever the mount count.
pub fn users_of(mounts: &[PathBuf]) -> Vec<Vec<VolumeUser>> {
    let live: Vec<&PathBuf> = mounts.iter().filter(|m| is_mounted(m)).collect();
    if live.is_empty() {
        // Plain folders (checkout clones): processes working inside one.
        let dirs: Vec<PathBuf> = mounts
            .iter()
            .map(|m| {
                if m.is_dir() {
                    m.canonicalize().unwrap_or_else(|_| m.clone())
                } else {
                    PathBuf::new()
                }
            })
            .collect();
        if dirs.iter().all(|d| d.as_os_str().is_empty()) {
            return vec![vec![]; mounts.len()];
        }
        return cwd_users(&dirs);
    }
    // `-i` ORs with the mounts: listening sockets of every process come too,
    // and only those of a mount's users are kept.
    let Ok(out) = Command::new("lsof")
        .args(["-n", "-P", "-F", "pcftn", "-iTCP", "-sTCP:LISTEN", "+f", "--"])
        .args(&live)
        .output()
    else {
        return vec![vec![]; mounts.len()];
    };
    let real: Vec<PathBuf> = mounts
        .iter()
        .map(|m| m.canonicalize().unwrap_or_else(|_| m.clone()))
        .collect();
    parse_users(
        &String::from_utf8_lossy(&out.stdout),
        &real,
        std::process::id() as i32,
    )
}

/// Processes whose working directory is inside one of `dirs` (empty paths
/// match nothing). One lsof over every process's cwd: fast, unlike `+D`.
fn cwd_users(dirs: &[PathBuf]) -> Vec<Vec<VolumeUser>> {
    let mut out = vec![vec![]; dirs.len()];
    let Ok(o) = Command::new("lsof")
        .args(["-n", "-P", "-F", "pcn", "-d", "cwd"])
        .output()
    else {
        return out;
    };
    let me = std::process::id() as i32;
    let (mut pid, mut command) = (0, String::new());
    for line in String::from_utf8_lossy(&o.stdout).lines() {
        let Some((tag, v)) = line.split_at_checked(1) else {
            continue;
        };
        match tag {
            "p" => pid = v.parse().unwrap_or(0),
            "c" => command = v.to_string(),
            "n" if pid != 0 && pid != me && command != "lsof" => {
                let at = Path::new(v);
                if let Some(i) = dirs
                    .iter()
                    .position(|d| !d.as_os_str().is_empty() && at.starts_with(d))
                {
                    out[i].push(VolumeUser {
                        pid,
                        command: command.clone(),
                        ports: vec![],
                    });
                }
            }
            _ => {}
        }
    }
    out
}

/// lsof `-F pcftn` output, split by mount (longest path prefix wins).
fn parse_users(lsof: &str, mounts: &[PathBuf], me: i32) -> Vec<Vec<VolumeUser>> {
    struct Seen {
        pid: i32,
        command: String,
        ports: Vec<u16>,
        /// Per mount: (has a file there, holds only numbered directory fds).
        on: Vec<(bool, bool)>,
    }
    let mut seen: Vec<Seen> = vec![];
    let (mut fd, mut kind) = (String::new(), String::new());
    for line in lsof.lines() {
        let Some((tag, v)) = line.split_at_checked(1) else {
            continue;
        };
        match tag {
            "p" => seen.push(Seen {
                pid: v.parse().unwrap_or(0),
                command: String::new(),
                ports: vec![],
                on: vec![(false, true); mounts.len()],
            }),
            "c" => {
                if let Some(cur) = seen.last_mut() {
                    cur.command = v.to_string();
                }
            }
            "f" => fd = v.to_string(),
            "t" => kind = v.to_string(),
            "n" => {
                let Some(cur) = seen.last_mut() else { continue };
                if kind.starts_with("IPv") {
                    if let Some(p) = v.rsplit(':').next().and_then(|p| p.parse().ok())
                        && !cur.ports.contains(&p)
                    {
                        cur.ports.push(p);
                    }
                    continue;
                }
                let hit = if mounts.len() == 1 {
                    Some(0)
                } else {
                    mounts
                        .iter()
                        .enumerate()
                        .filter(|(_, m)| Path::new(v).starts_with(m))
                        .max_by_key(|(_, m)| m.as_os_str().len())
                        .map(|(i, _)| i)
                };
                if let Some(i) = hit {
                    let watch = kind == "DIR" && fd.bytes().all(|b| b.is_ascii_digit());
                    cur.on[i].0 = true;
                    cur.on[i].1 &= watch;
                }
            }
            _ => {}
        }
    }
    let mut out = vec![vec![]; mounts.len()];
    for s in &seen {
        if s.pid == 0 || s.pid == me || s.command == "lsof" {
            // lsof inherits our cwd, which may be inside the volume.
            continue;
        }
        for (i, (has, only_dirs)) in s.on.iter().enumerate() {
            if *has && !(*only_dirs && matches!(s.command.as_str(), "clove" | "clove-desktop")) {
                out[i].push(VolumeUser {
                    pid: s.pid,
                    command: s.command.clone(),
                    ports: s.ports.clone(),
                });
            }
        }
    }
    out
}

/// What the kernel says about a process, without spawning `ps`. The short
/// info works for any process; start time and arguments only for our own.
pub(crate) fn proc_info(pid: i32) -> Option<super::ProcInfo> {
    // SAFETY: zeroed POD out-parameters of the sizes passed.
    let mut short: libc::proc_bsdshortinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdshortinfo>() as i32;
    let n = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDT_SHORTBSDINFO,
            0,
            (&raw mut short).cast(),
            size,
        )
    };
    if n != size {
        return None;
    }
    let mut full: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let fsize = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    let started =
        (unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut full).cast(), fsize) }
            == fsize)
            .then_some(full.pbi_start_tvsec);
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: buf holds the size we pass.
    let len = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    let exe = (len > 0).then(|| {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(&buf[..len as usize]))
    });
    Some(super::ProcInfo {
        ppid: short.pbsi_ppid as i32,
        uid: short.pbsi_uid,
        comm: c_chars(&short.pbsi_comm),
        exe,
        started,
        args: proc_args(pid),
    })
}

/// argv through `KERN_PROCARGS2`: argc, the exec path, padding, then argv.
fn proc_args(pid: i32) -> Option<Vec<String>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size: libc::size_t = 0;
    // SAFETY: a size query (null buffer), then a read into a buffer of that size.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 || size < 4 {
        return None;
    }
    let mut buf = vec![0u8; size];
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return None;
    }
    parse_procargs(&buf[..size])
}

fn parse_procargs(buf: &[u8]) -> Option<Vec<String>> {
    let argc = i32::from_ne_bytes(buf.get(..4)?.try_into().ok()?) as usize;
    let rest = &buf[4..];
    // Skip the exec path and the NULs padding it.
    let path_end = rest.iter().position(|&b| b == 0)?;
    let start = path_end + rest[path_end..].iter().position(|&b| b != 0)?;
    let args: Vec<String> = rest[start..]
        .split(|&b| b == 0)
        .take(argc)
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    (!args.is_empty()).then_some(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hdiutil_info() {
        let info = "framework       : 710\ndriver          : 710\n\
            ================================================\n\
            image-path      : /s/clones/a/image.sparseimage\n\
            shadow-path     : <none>\n\
            /dev/disk8\tGUID_partition_scheme\t\n\
            /dev/disk8s1\tEFI\t\n\
            /dev/disk8s2\tApple_APFS\t\n\
            /dev/disk9\tEF57347C-0000-11AA-AA11-0030654\t\n\
            /dev/disk9s1\t41504653-0000-11AA-AA11-0030654\t/c/a b\n\
            ================================================\n\
            image-path      : /s/clones/b/image.asif\n\
            /dev/disk10\tGUID_partition_scheme\t\n\
            /dev/disk11s1\t41504653-0000-11AA-AA11-0030654\t\n";
        assert_eq!(
            parse_hdiutil_info(info),
            vec![
                Attached {
                    image: "/s/clones/a/image.sparseimage".into(),
                    dev: "/dev/disk8".into(),
                    mounts: vec!["/c/a b".into()],
                },
                Attached {
                    image: "/s/clones/b/image.asif".into(),
                    dev: "/dev/disk10".into(),
                    mounts: vec![],
                },
            ]
        );
    }

    #[test]
    fn clove_watchers_dont_count_as_users() {
        let lsof = "p1\ncclove-desktop\nf512\ntDIR\nn/v\nf513\ntDIR\nn/v/a\n\
                    p2\ncclove\nfcwd\ntDIR\nn/v\n\
                    p3\nczsh\nfcwd\ntDIR\nn/v\n\
                    p4\ncnode\nf20\ntDIR\nn/v\n\
                    p5\nclsof\nfcwd\ntDIR\nn/v\n\
                    p6\ncclove\nf7\ntREG\nn/v/x\n";
        let got: Vec<(i32, String)> = parse_users(lsof, &[PathBuf::from("/v")], 99)
            .remove(0)
            .into_iter()
            .map(|u| (u.pid, u.command))
            .collect();
        // The app's watch roots go; a clove with its cwd inside, any other
        // process, and a clove with an open file stay.
        assert_eq!(
            got,
            vec![
                (2, "clove".into()),
                (3, "zsh".into()),
                (4, "node".into()),
                (6, "clove".into())
            ]
        );
    }

    #[test]
    fn splits_users_by_mount_with_their_listening_ports() {
        let mounts = [PathBuf::from("/c/feat"), PathBuf::from("/c/feat-b")];
        let lsof = "p10\nczsh\nfcwd\ntDIR\nn/c/feat-b/app\n\
                    p11\ncnode\nfcwd\ntDIR\nn/c/feat/app\nf20\ntIPv6\nn*:3000\nf21\ntIPv4\nn127.0.0.1:9229\n\
                    p12\ncpostgres\nf5\ntIPv4\nn*:5432\n\
                    p13\ncvim\nf4\ntREG\nn/c/feat/a.rs\nf5\ntREG\nn/c/feat-b/b.rs\n";
        let got: Vec<Vec<(i32, Vec<u16>)>> = parse_users(lsof, &mounts, 1)
            .into_iter()
            .map(|us| us.into_iter().map(|u| (u.pid, u.ports)).collect())
            .collect();
        // Not `/c/feat` for `/c/feat-b/app`; a listener on no clone is left out.
        assert_eq!(
            got,
            vec![
                vec![(11, vec![3000, 9229]), (13, vec![])],
                vec![(10, vec![]), (13, vec![])],
            ]
        );
    }

    #[test]
    fn reads_our_own_process() {
        let me = std::process::id() as i32;
        let info = proc_info(me).unwrap();
        assert_eq!(info.uid, unsafe { libc::getuid() });
        assert!(info.started.is_some());
        let exe = std::env::current_exe().unwrap();
        assert_eq!(info.exe.as_deref().and_then(Path::file_name), exe.file_name());
        let args = info.args.unwrap();
        assert_eq!(args[0], std::env::args().next().unwrap());
        // launchd: no arguments for another user's process, but its parent.
        assert_eq!(proc_info(1).map(|i| i.ppid), Some(0));
    }

    #[test]
    fn parses_procargs() {
        let mut b = 2i32.to_ne_bytes().to_vec();
        b.extend(b"/bin/zsh\0\0\0\0-zsh\0-l\0HOME=/x\0");
        assert_eq!(parse_procargs(&b), Some(vec!["-zsh".into(), "-l".into()]));
        assert_eq!(parse_procargs(&[1, 0]), None);
    }
}
