//! A removed clone is kept, up to [`KEEP`] of them, and becomes the next
//! clone instead of being deleted. Deleting a clone unlinks its hundreds of
//! thousands of files one by one, and fseventsd handles an event for each,
//! for every clone an agent ever made. Bringing a used clone back to the main
//! checkout touches only what differs: what the main checkout changed since
//! and what the clone's user added.
//!
//! [`sync`] makes the result the same as a fresh clone: an entry whose size,
//! modification time and mode match the main checkout's is kept (cloning keeps
//! the time, and editing or rewriting a file changes it); any other is
//! replaced by a clone of the main checkout's, which shares its blocks again;
//! and what the main checkout lacks goes.

use super::checkout::{clone_entries, delete_soon, store_dir};
use crate::layout::Layout;
use crate::util::clonefile;
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::Metadata;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// Retired clones kept for reuse. A day can bring a hundred new clones, and
/// one is reused per new clone; the pool only has to cover a burst.
pub(crate) const KEEP: usize = 8;

/// Under this much free space a retired clone is deleted, not kept: what it
/// added holds disk until it is reused.
const KEEP_FREE_MIN: u64 = 8 << 30;

fn pool(l: &Layout) -> PathBuf {
    store_dir(l).join("recycle")
}

/// The trees waiting in the pool, most recently retired first: the closest
/// to the main checkout as it is now.
fn waiting(pool: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(pool)
        .map(|r| {
            r.flatten()
                .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|p| std::cmp::Reverse(std::fs::symlink_metadata(p).map(|m| m.ctime()).unwrap_or(0)));
    v
}

fn free_bytes(p: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs fills `s`; `c` is a valid NUL-terminated path.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0).then(|| s.f_bavail as u64 * s.f_frsize as u64)
}

/// Retires a clone's folder: into the pool while it has room and the disk
/// has space, else deleted like before.
pub(crate) fn retire(l: &Layout, p: &Path) -> Result<()> {
    if !p.is_dir() {
        return delete_soon(l, p);
    }
    let pool = pool(l);
    let roomy = crate::util::env_flag("CLOVE_NO_DISK_PRESSURE")
        || free_bytes(p).is_none_or(|f| f >= KEEP_FREE_MIN);
    if roomy && std::fs::create_dir_all(&pool).is_ok() && waiting(&pool).len() < KEEP {
        let id = format!("{}-{}", std::process::id(), crate::util::now_unix());
        let mut to = pool.join(&id);
        let mut n = 0;
        while to.exists() {
            n += 1;
            to = pool.join(format!("{id}-{n}"));
        }
        if std::fs::rename(p, &to).is_ok() {
            return Ok(());
        }
    }
    delete_soon(l, p)
}

/// Makes `dst`, which must not exist yet, a copy of the main checkout `src`
/// from a retired clone. False when the pool has none, or bringing one up to
/// date failed (it is then deleted, and `dst` is left absent).
pub(crate) fn reuse(l: &Layout, src: &Path, dst: &Path, clone_root: &Path) -> bool {
    for tree in waiting(&pool(l)) {
        // Another trove may take the same tree; the rename decides who has it.
        if std::fs::rename(&tree, dst).is_err() {
            continue;
        }
        return match sync(src, dst, clone_root, &|p| delete_soon(l, p)) {
            Ok(_) => true,
            Err(_) => {
                let _ = delete_soon(l, dst);
                false
            }
        };
    }
    false
}

/// What [`sync`] did, by entry.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Synced {
    pub kept: u64,
    pub replaced: u64,
    pub removed: u64,
}

/// Brings `dst`, an earlier copy of the main checkout `src`, back to what a
/// fresh [`super::checkout::clone_checkout`] of `src` would be. `drop_dir`
/// disposes of a folder `src` lacks (the deleter, in use).
pub(crate) fn sync(
    src: &Path,
    dst: &Path,
    clone_root: &Path,
    drop_dir: &dyn Fn(&Path) -> Result<()>,
) -> Result<Synced> {
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let mut s = Synced::default();
    sync_dir(&canon(src), dst, &canon(clone_root), true, drop_dir, &mut s)?;
    Ok(s)
}

fn sync_dir(
    src: &Path,
    dst: &Path,
    skip: &Path,
    top: bool,
    drop_dir: &dyn Fn(&Path) -> Result<()>,
    s: &mut Synced,
) -> Result<()> {
    let mut want: HashMap<OsString, PathBuf> = HashMap::new();
    for e in std::fs::read_dir(src).with_context(|| format!("read {}", src.display()))? {
        let e = e?;
        let from = e.path();
        // The clone's own `.git` file is written when it becomes a clone.
        if (top && e.file_name() == ".git") || from == skip {
            continue;
        }
        want.insert(e.file_name(), from);
    }
    for e in std::fs::read_dir(dst).with_context(|| format!("read {}", dst.display()))? {
        let e = e?;
        let to = e.path();
        match want.remove(&e.file_name()) {
            None => {
                drop_entry(&to, drop_dir)?;
                s.removed += 1;
            }
            Some(from) => {
                let (a, b) = (std::fs::symlink_metadata(&from)?, std::fs::symlink_metadata(&to)?);
                if a.is_dir() && b.is_dir() {
                    sync_dir(&from, &to, skip, false, drop_dir, s)?;
                } else if same(&from, &a, &to, &b) {
                    s.kept += 1;
                } else {
                    drop_entry(&to, drop_dir)?;
                    place(&from, &to, skip, s)?;
                }
            }
        }
    }
    for (name, from) in want {
        place(&from, &dst.join(name), skip, s)?;
    }
    Ok(())
}

/// Whether the copy is still the main checkout's entry, unchanged.
fn same(from: &Path, a: &Metadata, to: &Path, b: &Metadata) -> bool {
    if a.file_type() != b.file_type() || a.mode() != b.mode() {
        return false;
    }
    if a.file_type().is_symlink() {
        return std::fs::read_link(from).ok() == std::fs::read_link(to).ok();
    }
    a.len() == b.len() && a.mtime() == b.mtime() && a.mtime_nsec() == b.mtime_nsec()
}

fn place(from: &Path, to: &Path, skip: &Path, s: &mut Synced) -> Result<()> {
    if skip.starts_with(from) && std::fs::symlink_metadata(from)?.is_dir() {
        std::fs::create_dir(to)?;
        clone_entries(from, to, skip, false)?;
    } else {
        clonefile(from, to)?;
    }
    s.replaced += 1;
    Ok(())
}

fn drop_entry(p: &Path, drop_dir: &dyn Fn(&Path) -> Result<()>) -> Result<()> {
    if std::fs::symlink_metadata(p)?.is_dir() {
        drop_dir(p)
    } else {
        std::fs::remove_file(p).with_context(|| format!("remove {}", p.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn write(p: &Path, s: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    }

    /// Every entry under `root` but a top-level `.git`, with file contents.
    fn listing(root: &Path) -> Vec<(String, String)> {
        let mut out = vec![];
        let mut stack = vec![root.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                let rel = p.strip_prefix(root).unwrap().to_string_lossy().to_string();
                if rel == ".git" {
                    continue;
                }
                let m = std::fs::symlink_metadata(&p).unwrap();
                let what = if m.file_type().is_symlink() {
                    format!("-> {}", std::fs::read_link(&p).unwrap().display())
                } else if m.is_dir() {
                    stack.push(p.clone());
                    "dir".into()
                } else {
                    std::fs::read_to_string(&p).unwrap()
                };
                out.push((rel, what));
            }
        }
        out.sort();
        out
    }

    #[test]
    fn a_used_copy_becomes_a_fresh_one_touching_only_what_differs() {
        let t = tempfile::tempdir().unwrap();
        let t = t.path().canonicalize().unwrap();
        let (src, dst, root) = (t.join("main"), t.join("clone"), t.join("clones"));
        write(&src.join("a.txt"), "a\n");
        write(&src.join("dir/b.txt"), "b\n");
        write(&src.join("dir/sub/c.txt"), "c\n");
        write(&src.join("node_modules/pkg/index.js"), "x\n");
        write(&src.join(".git/HEAD"), "ref: refs/heads/main\n");
        symlink("a.txt", src.join("link")).unwrap();
        super::super::checkout::clone_checkout(&src, &dst, &root).unwrap();
        std::fs::write(dst.join(".git"), "gitdir: /gone\n").unwrap();
        let kept_inode = std::fs::metadata(dst.join("a.txt")).unwrap().ino();

        // The clone's user changed, added and removed things...
        std::thread::sleep(std::time::Duration::from_millis(20));
        write(&dst.join("dir/b.txt"), "edited\n");
        write(&dst.join("untracked.txt"), "mine\n");
        write(&dst.join("dist/out.js"), "built\n");
        std::fs::remove_dir_all(dst.join("dir/sub")).unwrap();
        std::fs::remove_dir_all(dst.join("node_modules/pkg")).unwrap();
        write(&dst.join("node_modules/pkg"), "a file where a folder was\n");
        // ...and the main checkout moved on.
        write(&src.join("new.txt"), "new\n");
        write(&src.join("dir/sub/c.txt"), "c2\n");

        let dropped = std::cell::RefCell::new(vec![]);
        let got = sync(&src, &dst, &root, &|p| {
            dropped.borrow_mut().push(p.file_name().unwrap().to_owned());
            std::fs::remove_dir_all(p).map_err(Into::into)
        })
        .unwrap();

        assert_eq!(listing(&dst), listing(&src));
        assert!(!dst.join(".git").exists(), "the old .git file goes");
        assert_eq!(
            std::fs::metadata(dst.join("a.txt")).unwrap().ino(),
            kept_inode,
            "an unchanged file is the same file, not a new copy"
        );
        assert_eq!(*dropped.borrow(), vec![OsString::from("dist")]);
        assert_eq!(
            got,
            Synced {
                kept: 2,      // a.txt, link
                replaced: 4,  // dir/b.txt, dir/sub, node_modules/pkg, new.txt
                removed: 3,   // .git, untracked.txt, dist
            }
        );
    }

    #[test]
    fn a_half_deleted_copy_is_made_whole() {
        let t = tempfile::tempdir().unwrap();
        let t = t.path().canonicalize().unwrap();
        let (src, dst, root) = (t.join("main"), t.join("clone"), t.join("clones"));
        for i in 0..20 {
            write(&src.join(format!("pkgs/p{i}/f.js")), &format!("{i}\n"));
        }
        super::super::checkout::clone_checkout(&src, &dst, &root).unwrap();
        for i in 0..12 {
            std::fs::remove_dir_all(dst.join(format!("pkgs/p{i}"))).unwrap();
        }
        sync(&src, &dst, &root, &|p| std::fs::remove_dir_all(p).map_err(Into::into)).unwrap();
        assert_eq!(listing(&dst), listing(&src));
    }
}
