//! Moves a git index from one checkout to a `clonefile` copy of it without
//! git re-reading every file. A clone has the same contents and mtimes but new
//! inode numbers and ctimes, so git would hash all of it again (seconds in a
//! big repo). For each entry whose stat data still matches the source file
//! (git would call it clean), this writes the copy's stat data instead.
//! Entries that don't match keep the source's, and git checks them as usual.

use anyhow::{Context, Result, bail};
use sha1::Digest as _;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

const STAT_LEN: usize = 40;
const S_IFMT: u32 = 0o170000;
const S_IFREG: u32 = 0o100000;
const S_IFLNK: u32 = 0o120000;
const EXTENDED: u16 = 0x4000;
const SKIP_WORKTREE: u16 = 0x4000;
const INTENT_TO_ADD: u16 = 0x2000;
/// Caches tied to one worktree's directories; git rebuilds them.
const DROPPED: [&[u8; 4]; 3] = [b"UNTR", b"FSMN", b"EOIE"];

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Moved {
    pub entries: usize,
    /// Entries given the copy's stat data; the rest git checks itself.
    pub trusted: usize,
}

struct Entry {
    /// Offset of the entry's stat data in the index.
    at: usize,
    path: Vec<u8>,
}

fn be32(b: &[u8], at: usize) -> Result<u32> {
    let s = b.get(at..at + 4).context("index ends early")?;
    Ok(u32::from_be_bytes(s.try_into().unwrap_or_default()))
}

fn be16(b: &[u8], at: usize) -> Result<u16> {
    let s = b.get(at..at + 2).context("index ends early")?;
    Ok(u16::from_be_bytes(s.try_into().unwrap_or_default()))
}

/// Entries and where the extensions start, for index versions 2 to 4.
fn parse(b: &[u8], hash_len: usize) -> Result<(Vec<Entry>, usize, u32)> {
    if b.get(..4) != Some(b"DIRC") {
        bail!("not a git index");
    }
    let version = be32(b, 4)?;
    if !(2..=4).contains(&version) {
        bail!("index version {version} not supported");
    }
    let count = be32(b, 8)? as usize;
    let mut entries = Vec::with_capacity(count);
    let mut at = 12;
    let mut prev: Vec<u8> = vec![];
    for _ in 0..count {
        let flags = be16(b, at + STAT_LEN + hash_len)?;
        let mut name_at = at + STAT_LEN + hash_len + 2;
        if version >= 3 && flags & EXTENDED != 0 {
            name_at += 2;
        }
        let (path, next) = if version == 4 {
            let (strip, used) = varint(b, name_at)?;
            let start = name_at + used;
            let end = start
                + b[start..]
                    .iter()
                    .position(|&c| c == 0)
                    .context("unterminated path")?;
            let keep = prev.len().checked_sub(strip).context("bad path prefix")?;
            let mut p = prev[..keep].to_vec();
            p.extend_from_slice(&b[start..end]);
            (p, end + 1)
        } else {
            let end = name_at
                + b[name_at..]
                    .iter()
                    .position(|&c| c == 0)
                    .context("unterminated path")?;
            let len = end - at;
            (b[name_at..end].to_vec(), at + ((len + 8) & !7))
        };
        prev.clone_from(&path);
        entries.push(Entry { at, path });
        at = next;
    }
    Ok((entries, at, version))
}

/// Git's offset varint (index v4 path prefixes).
fn varint(b: &[u8], mut at: usize) -> Result<(usize, usize)> {
    let start = at;
    let mut c = *b.get(at).context("index ends early")?;
    let mut v = (c & 0x7f) as usize;
    while c & 0x80 != 0 {
        at += 1;
        c = *b.get(at).context("index ends early")?;
        v = ((v + 1) << 7) | (c & 0x7f) as usize;
    }
    Ok((v, at + 1 - start))
}

/// The stat data git keeps, as git truncates it.
fn stat_of(m: &std::fs::Metadata) -> [u32; 10] {
    [
        m.ctime() as u32,
        m.ctime_nsec() as u32,
        m.mtime() as u32,
        m.mtime_nsec() as u32,
        m.dev() as u32,
        m.ino() as u32,
        m.mode(),
        m.uid(),
        m.gid(),
        m.size() as u32,
    ]
}

/// What git compares to call an entry clean: times, owner, inode, size and
/// file type (`dev` only on some builds, so not required here).
fn matches(saved: &[u32; 10], now: &[u32; 10]) -> bool {
    let same = |i: usize| saved[i] == now[i];
    (0..4).all(same) && (5..10).filter(|&i| i != 6).all(same) && saved[6] & S_IFMT == now[6] & S_IFMT
}

/// Writes `dst_index`: the index of the checkout at `src_root` (`src_index`),
/// with stat data from the copy at `dst_root` wherever the source file is
/// unchanged. Errors leave `dst_index` alone; the caller can copy the index as is.
pub fn move_index(
    src_root: &Path,
    src_index: &Path,
    dst_root: &Path,
    dst_index: &Path,
    hash_len: usize,
) -> Result<Moved> {
    let mut b = std::fs::read(src_index).with_context(|| format!("read {}", src_index.display()))?;
    let index_mtime = std::fs::metadata(src_index).map(|m| (m.mtime(), m.mtime_nsec()))?;
    let (entries, ext_at, _version) = parse(&b, hash_len)?;
    let trailer_at = b.len().checked_sub(hash_len).context("index too short")?;
    if ext_at > trailer_at {
        bail!("index entries run past the checksum");
    }

    let stat_len = STAT_LEN;
    let decode = |b: &[u8], at: usize| -> [u32; 10] {
        let mut s = [0u32; 10];
        for (i, v) in s.iter_mut().enumerate() {
            *v = u32::from_be_bytes(b[at + i * 4..at + i * 4 + 4].try_into().unwrap_or_default());
        }
        s
    };
    let wanted = |e: &Entry| -> Option<[u32; 10]> {
        let saved = decode(&b, e.at);
        let flags = u16::from_be_bytes(b[e.at + stat_len + hash_len..][..2].try_into().ok()?);
        let kind = saved[6] & S_IFMT;
        if (flags >> 12) & 3 != 0 || (kind != S_IFREG && kind != S_IFLNK) {
            return None;
        }
        if flags & EXTENDED != 0 {
            let ext = u16::from_be_bytes(b[e.at + stat_len + hash_len + 2..][..2].try_into().ok()?);
            if ext & (SKIP_WORKTREE | INTENT_TO_ADD) != 0 {
                return None;
            }
        }
        // Racily clean: written in the same instant as the index, so its stat
        // data proves nothing. Git rehashes it; so do we.
        if (saved[2] as i64, saved[3] as i64) >= (index_mtime.0, index_mtime.1) {
            return None;
        }
        let rel = std::ffi::OsStr::from_bytes(&e.path);
        let src = src_root.join(rel).symlink_metadata().ok()?;
        if !matches(&saved, &stat_of(&src)) {
            return None;
        }
        let dst = stat_of(&dst_root.join(rel).symlink_metadata().ok()?);
        (dst[9] == saved[9] && dst[6] & S_IFMT == kind).then_some(dst)
    };

    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
    let chunk = entries.len().div_ceil(threads).max(1);
    let updates: Vec<(usize, [u32; 10])> = std::thread::scope(|s| {
        let handles: Vec<_> = entries
            .chunks(chunk)
            .map(|part| {
                s.spawn(|| {
                    part.iter()
                        .filter_map(|e| wanted(e).map(|st| (e.at, st)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    });
    for (at, st) in &updates {
        for (i, v) in st.iter().enumerate() {
            // Keep the entry's mode: git stores a normalized one.
            if i != 6 {
                b[at + i * 4..at + i * 4 + 4].copy_from_slice(&v.to_be_bytes());
            }
        }
    }

    let mut out = b[..ext_at].to_vec();
    let mut at = ext_at;
    while at + 8 <= trailer_at {
        let sig: &[u8] = &b[at..at + 4];
        let size = be32(&b, at + 4)? as usize;
        let end = at + 8 + size;
        if end > trailer_at {
            bail!("index extension runs past the checksum");
        }
        if sig == b"link" {
            bail!("split index not supported");
        }
        if !DROPPED.iter().any(|d| sig == d.as_slice()) {
            out.extend_from_slice(&b[at..end]);
        }
        at = end;
    }
    let trailer = &b[trailer_at..];
    if trailer.iter().all(|&c| c == 0) {
        out.extend_from_slice(trailer);
    } else if hash_len == 20 {
        out.extend_from_slice(&sha1::Sha1::digest(&out));
    } else {
        out.extend_from_slice(&sha2::Sha256::digest(&out));
    }
    crate::util::write_atomic(dst_index, &out)?;
    Ok(Moved {
        entries: entries.len(),
        trusted: updates.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).to_string()
    }

    fn repo(version: &str) -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        git(r, &["init", "-q"]);
        git(r, &["config", "index.version", version]);
        for p in ["a.txt", "dir/b.txt", "dir/deeper/c.txt", "dir/deeper/d.txt"] {
            let f = r.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, p).unwrap();
        }
        std::os::unix::fs::symlink("a.txt", r.join("link")).unwrap();
        git(r, &["add", "-A"]);
        git(
            r,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "init",
            ],
        );
        // Past the racy window: entries written in the index's own second.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        git(r, &["update-index", "--really-refresh"]);
        t
    }

    fn copy_tree(src: &Path, dst: &Path) {
        Command::new("cp")
            .args(["-a"])
            .arg(src)
            .arg(dst)
            .status()
            .unwrap();
        std::fs::remove_dir_all(dst.join(".git")).unwrap();
    }

    #[test]
    fn trusts_unchanged_files_and_leaves_changed_ones_to_git() {
        for version in ["2", "3", "4"] {
            let src = repo(version);
            std::fs::write(src.path().join("dir/b.txt"), "changed after the index").unwrap();
            let t = tempfile::tempdir().unwrap();
            let dst = t.path().join("copy");
            copy_tree(src.path(), &dst);
            let index = t.path().join("index");
            let moved = move_index(src.path(), &src.path().join(".git/index"), &dst, &index, 20).unwrap();
            assert_eq!(moved.entries, 5, "v{version}");
            assert_eq!(moved.trusted, 4, "v{version}: all but the changed file");
            // The copy, with the moved index, reads as the source does.
            std::fs::write(
                dst.join(".git"),
                format!("gitdir: {}\n", src.path().join(".git").display()),
            )
            .unwrap();
            let status = Command::new("git")
                .current_dir(&dst)
                .env("GIT_INDEX_FILE", &index)
                .env("GIT_WORK_TREE", &dst)
                .args(["status", "--porcelain", "--untracked-files=no"])
                .output()
                .unwrap();
            assert_eq!(
                String::from_utf8_lossy(&status.stdout),
                " M dir/b.txt\n",
                "v{version}"
            );
            git(src.path(), &["fsck", "--no-dangling"]);
        }
    }

    #[test]
    fn writes_a_checksum_git_accepts() {
        let src = repo("2");
        let t = tempfile::tempdir().unwrap();
        let dst = t.path().join("copy");
        copy_tree(src.path(), &dst);
        let index = t.path().join("index");
        move_index(src.path(), &src.path().join(".git/index"), &dst, &index, 20).unwrap();
        let out = Command::new("git")
            .current_dir(src.path())
            .env("GIT_INDEX_FILE", &index)
            .args(["ls-files", "--debug"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
}
