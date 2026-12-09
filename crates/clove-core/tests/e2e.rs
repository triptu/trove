//! End-to-end on real disk images. One scenario, because the env vars that
//! point clove at a temp state dir are process-wide. macOS only for now: it
//! drives diskutil, and the btrfs backend gets its own once its design settles.

#![cfg(target_os = "macos")]

use clove_core::opencode::{WorktreeEntry, list_worktrees};
use clove_core::spare::SpareState;
use clove_core::{Clove, Event, NewOptions, RefreshOptions, RemoveOptions, Silent, Verdict};
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::time::Instant;

fn sh(dir: &Path, script: &str) {
    let out = Command::new("sh")
        .arg("-c")
        .arg(script)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{script}\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Ejects every volume mounted under the test dir, so a failing assertion
/// does not leave disk images attached.
struct UnmountOnDrop(std::path::PathBuf);

impl Drop for UnmountOnDrop {
    fn drop(&mut self) {
        let out = Command::new("mount").output().unwrap();
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if let Some((dev, rest)) = line.split_once(" on ")
                && let Some((point, _)) = rest.split_once(" (")
                && point.starts_with(&*self.0.to_string_lossy())
            {
                let _ = Command::new("diskutil")
                    .args(["unmount", "force", point])
                    .output();
                // By device: once unmounted, the path names nothing to eject.
                let _ = Command::new("diskutil").args(["eject", dev]).output();
            }
        }
    }
}

const CONFIG: &str = r#"
golden = "image"
image_size = "2G"
[refresh]
auto = false
max_behind = 0
[[step]]
name = "deps"
warm = "mkdir -p deps && cp lock.txt deps/installed && echo warmed > deps/warm-ran"
setup = "cp lock.txt deps/installed && echo ran >> deps/setup-ran"
watch = ["lock.txt"]
"#;

#[test]
fn full_lifecycle() {
    let tmp = tempfile::Builder::new()
        .prefix("clove-e2e")
        .tempdir_in(std::env::temp_dir())
        .unwrap();
    let t = tmp.path().canonicalize().unwrap();
    let _unmount = UnmountOnDrop(t.clone());
    // SAFETY: single-threaded at this point; the only test in this binary.
    unsafe {
        std::env::set_var("CLOVE_HOME", t.join("state"));
        std::env::set_var("CLOVE_CLONE_ROOT", t.join("app/clones"));
        std::env::set_var("CLOVE_CONFIG", t.join("no-user-config.toml"));
        std::env::set_var("CLOVE_NO_DISK_PRESSURE", "1");
        std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
        std::env::set_var("GIT_DISCOVERY_ACROSS_FILESYSTEM", "1");
        std::env::set_var("GIT_AUTHOR_NAME", "t");
        std::env::set_var("GIT_AUTHOR_EMAIL", "t@t");
        std::env::set_var("GIT_COMMITTER_NAME", "t");
        std::env::set_var("GIT_COMMITTER_EMAIL", "t@t");
    }

    // origin + a checkout of it
    let remote = t.join("remote.git");
    sh(&t, &format!("git init -q --bare -b main {}", remote.display()));
    let seed = t.join("seed");
    sh(&t, &format!("git clone -q {} seed", remote.display()));
    std::fs::write(seed.join(".clove.toml"), CONFIG).unwrap();
    std::fs::write(seed.join(".gitignore"), "deps/\n.env\nclones/\n").unwrap();
    std::fs::write(seed.join("lock.txt"), "v1\n").unwrap();
    std::fs::write(seed.join("app.txt"), "hello\n").unwrap();
    sh(
        &seed,
        "git add -A && git commit -qm init && git push -q origin main",
    );
    let root = t.join("app");
    sh(&t, &format!("git clone -q {} app", remote.display()));

    // a local-only file, ignored by git: clones should get it
    std::fs::write(root.join(".env"), "SECRET=1\n").unwrap();
    let c = Clove::discover(&root).unwrap();
    assert_eq!(c.config.base, "origin/main");

    // the preview reads only
    let p = clove_core::preview::init_preview(&root).unwrap();
    assert!(!p.initialized);
    assert_eq!(p.base, "origin/main");
    assert!(p.base_found);
    assert_eq!(p.steps.len(), 1);
    assert!(!p.steps_detected);
    assert_eq!(p.copy, vec![".env".to_string()]);
    assert_eq!(p.image_size, "2G");
    assert!(!c.state.exists());
    let offered = |exclude| {
        clove_core::candidates::scan(&clove_core::candidates::ScanOptions {
            roots: vec![t.clone()],
            max_depth: 1,
            budget: std::time::Duration::from_secs(10),
            exclude,
        })
        .into_iter()
        .map(|c| c.name)
        .collect::<Vec<_>>()
    };
    let managed = || {
        clove_core::known_repos()
            .into_iter()
            .map(|r| r.root)
            .collect::<std::collections::BTreeSet<_>>()
    };
    let mut before = offered(managed());
    before.sort();
    assert_eq!(before, ["app", "seed"], "remote.git is bare");

    // init
    let g = c.init(&Silent).expect("init");
    assert!(clove_core::preview::init_preview(&root).unwrap().initialized);
    assert_eq!(offered(managed()), ["seed"], "managed repos aren't offered");
    assert_eq!(g.generation, 1);
    assert!(!g.dirty, "golden should be clean");
    assert_eq!(g.copied, vec![".env".to_string()]);
    assert!(!c.freshness().unwrap().unwrap().stale, "fresh right after init");

    // A broken snapshot fails after reserving the clone and copying its image.
    let snapshot_head = c.golden_gen_dir(g.generation).join("HEAD");
    let saved_head = snapshot_head.with_extension("saved");
    std::fs::rename(&snapshot_head, &saved_head).unwrap();
    let result = c.new_clone_with_request(
        &NewOptions {
            name: Some("broken-snapshot".into()),
            ..Default::default()
        },
        Some("broken-snapshot-request"),
        &Silent,
    );
    std::fs::rename(&saved_head, &snapshot_head).unwrap();
    assert!(result.unwrap_err().to_string().contains("copy HEAD from"));
    assert!(!c.clone_dir("broken-snapshot").exists());
    assert!(!c.clone_mount("broken-snapshot").exists());

    // new: O(1) clone, setup skipped because lock.txt is unchanged
    let start = Instant::now();
    let a = c
        .new_clone(
            &NewOptions {
                branch: Some("feat/a".into()),
                ..Default::default()
            },
            &Silent,
        )
        .expect("new a");
    let took = start.elapsed();
    eprintln!("new feat/a took {took:?}: {:?}", a.timings);
    assert_eq!(a.name, "feat-a");
    assert!(a.mounted);
    assert_eq!(a.branch.as_deref(), Some("feat/a"));
    assert!(
        c.new_clone(
            &NewOptions {
                branch: Some("feat/a".into()),
                ..Default::default()
            },
            &Silent,
        )
        .is_err()
    );
    assert_eq!(
        std::fs::read_to_string(a.path.join("deps/installed")).unwrap(),
        "v1\n"
    );
    assert!(!a.path.join("deps/setup-ran").exists(), "setup should be skipped");
    assert_eq!(git(&a.path, &["status", "--porcelain"]), "", "clone starts clean");
    let root_entry = WorktreeEntry {
        directory: root.clone(),
        kind: "root",
    };
    assert_eq!(
        list_worktrees(&root).unwrap(),
        [
            root_entry.clone(),
            WorktreeEntry {
                directory: a.path.clone(),
                kind: "worktree",
            },
        ]
    );
    c.require_clean_clone(&a.name).unwrap();
    let link = a.path.join(".git");
    let gitfile = std::fs::read(&link).unwrap();
    std::fs::remove_file(&link).unwrap();
    // Git finds the clean parent repo, even though this is a different checkout.
    assert_eq!(
        git(&a.path, &["rev-parse", "--show-toplevel"]),
        root.to_str().unwrap()
    );
    assert_eq!(git(&a.path, &["status", "--porcelain"]), "");
    let err = c.require_clean_clone(&a.name).unwrap_err();
    assert!(err.to_string().contains("cannot safely inspect"));
    assert!(!format!("{err:#}").contains("uncommitted changes"));
    std::fs::write(&link, "gitdir: missing\n").unwrap();
    let err = c.require_clean_clone(&a.name).unwrap_err();
    assert!(err.to_string().contains("cannot safely inspect"));
    assert!(!format!("{err:#}").contains("uncommitted changes"));
    std::fs::write(&link, gitfile).unwrap();
    c.unmount(&a.name, false).unwrap();
    assert_eq!(list_worktrees(&root).unwrap(), [root_entry]);
    c.mount(&a.name).unwrap();
    assert!(git(&root, &["worktree", "list"]).contains(&a.path.display().to_string()));
    let clone_ms = a.timings.iter().find(|t| t.step == "clone image").unwrap().ms;
    assert!(clone_ms < 1000.0, "clone image took {clone_ms}ms");

    // ps: a process inside the clone shows up, with no app over it; stop ends it
    let mut held = Command::new("/bin/sleep")
        .arg("60")
        .current_dir(&a.path)
        .spawn()
        .unwrap();
    let pid = held.id() as i32;
    let reaper = std::thread::spawn(move || held.wait());
    let mut outside = Command::new("/bin/sleep").arg("60").spawn().unwrap();
    let procs = c.processes(&[]).unwrap();
    let sleep = procs["feat-a"]
        .iter()
        .find(|p| p.pid == pid)
        .expect("sleep listed");
    assert_eq!(sleep.command, "sleep");
    assert_eq!(sleep.args, "sleep 60");
    assert_eq!(sleep.keep, None);
    assert!(sleep.age_secs.is_some());
    let stopped = c
        .stop_processes("feat-a", Some(&[pid, outside.id() as i32]), false)
        .unwrap();
    assert_eq!(stopped.stopped, vec![pid]);
    // Not using the clone: never signalled.
    assert_eq!(stopped.refused.len(), 1);
    assert!(
        outside.try_wait().unwrap().is_none(),
        "the other sleep still runs"
    );
    let _ = outside.kill();
    let _ = outside.wait();
    let _ = reaper.join();
    assert!(
        c.processes(&["feat-a".into()]).unwrap()["feat-a"]
            .iter()
            .all(|p| p.pid != pid)
    );

    // a commit in the clone is visible from the main checkout
    std::fs::write(a.path.join("app.txt"), "changed\n").unwrap();
    sh(&a.path, "git commit -qam change");
    assert!(git(&root, &["log", "--oneline", "feat/a"]).contains("change"));

    // second clone from a base where lock.txt changed: setup runs
    sh(
        &seed,
        "echo v2 > lock.txt && git commit -qam bump && git push -q origin main:bump",
    );
    let b = c
        .new_clone(
            &NewOptions {
                branch: Some("feat-b".into()),
                base: Some("origin/bump".into()),
                ..Default::default()
            },
            &Silent,
        )
        .expect("new b");
    assert_eq!(
        std::fs::read_to_string(b.path.join("deps/installed")).unwrap(),
        "v2\n"
    );
    assert!(b.path.join("deps/setup-ran").exists(), "setup should run");

    // pr:N fetches the pull request head into pr/N
    sh(
        &seed,
        "echo pr >> app.txt && git commit -qam pr && git push -q origin HEAD:refs/pull/7/head && git reset -q --hard HEAD~1",
    );
    let pr = c
        .new_clone(
            &NewOptions {
                branch: Some("pr:7".into()),
                ..Default::default()
            },
            &Silent,
        )
        .expect("new pr:7");
    assert_eq!(pr.branch.as_deref(), Some("pr/7"));
    assert!(
        std::fs::read_to_string(pr.path.join("app.txt"))
            .unwrap()
            .contains("pr")
    );
    c.remove(
        "pr-7",
        &RemoveOptions {
            force: false,
            delete_branch: true,
            branch_merged: false,
            unlock: false,
            ..Default::default()
        },
        &Silent,
    )
    .unwrap();

    // a spare mounted ahead of time becomes the next clone: no copy, no mount
    assert_eq!(c.fill_spare(false).unwrap(), SpareState::Ready(1));
    assert_eq!(
        c.fill_spare(false).unwrap(),
        SpareState::Ready(1),
        "kept when usable"
    );
    let s = c
        .new_clone_with_request(
            &NewOptions {
                branch: Some("from-spare".into()),
                ..Default::default()
            },
            Some("from-spare-request"),
            &Silent,
        )
        .expect("new from spare");
    let steps: Vec<&str> = s.timings.iter().map(|t| t.step.as_str()).collect();
    assert!(
        steps.contains(&"claim spare") && !steps.contains(&"mount"),
        "{steps:?}"
    );
    assert!(s.mounted);
    assert_eq!(
        git(&s.path, &["status", "--porcelain"]),
        "",
        "claimed clone starts clean"
    );
    assert!(git(&root, &["worktree", "list"]).contains(&s.path.display().to_string()));
    assert_eq!(c.spare_state(), SpareState::Missing, "claimed spares are gone");
    // it remounts from its own image, like any clone
    c.unmount("from-spare", false).unwrap();
    assert!(!c.info("from-spare", false).unwrap().mounted);
    c.mount("from-spare").unwrap();
    assert!(c.info("from-spare", false).unwrap().mounted);
    c.abort_clone_by_request(
        "from-spare-request",
        clove_core::history::By::OpencodeHook,
        &Silent,
    )
    .unwrap();
    assert!(!c.clone_dir("from-spare").exists());
    assert!(!c.clone_mount("from-spare").exists());
    assert!(c.created().iter().any(|creation| creation.name == "from-spare"));

    // isolation between clones
    std::fs::write(a.path.join("deps/only-a"), "x").unwrap();
    assert!(!b.path.join("deps/only-a").exists());

    // clones get the current copy of local-only files
    assert_eq!(
        std::fs::read_to_string(a.path.join(".env")).unwrap(),
        "SECRET=1\n"
    );
    std::fs::write(root.join(".env"), "SECRET=2\n").unwrap();
    let e = c
        .new_clone(
            &NewOptions {
                branch: Some("env-check".into()),
                ..Default::default()
            },
            &Silent,
        )
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(e.path.join(".env")).unwrap(),
        "SECRET=2\n"
    );
    c.remove(
        "env-check",
        &RemoveOptions {
            force: false,
            delete_branch: true,
            branch_merged: false,
            unlock: false,
            ..Default::default()
        },
        &Silent,
    )
    .unwrap();

    // `setup` after the clone's branch moved reruns only the changed steps
    std::fs::remove_file(a.path.join("deps/setup-ran")).ok();
    sh(&a.path, "echo v3 > lock.txt && git commit -qam lock3");
    c.setup_clone("feat-a", false, &Silent).unwrap();
    assert_eq!(
        std::fs::read_to_string(a.path.join("deps/installed")).unwrap(),
        "v3\n"
    );
    assert!(a.path.join("deps/setup-ran").exists());
    std::fs::remove_file(a.path.join("deps/setup-ran")).unwrap();
    c.setup_clone("feat-a", false, &Silent).unwrap();
    assert!(
        !a.path.join("deps/setup-ran").exists(),
        "nothing changed since last setup"
    );

    // unmount / mount round trip keeps state
    c.unmount("feat-a", false).unwrap();
    assert!(!c.info("feat-a", false).unwrap().mounted);
    let p = c.mount("feat-a").unwrap();
    assert!(p.join("deps/only-a").exists());

    // refresh picks up the new base; clones are unaffected
    sh(
        &seed,
        "git push -q origin main:main --force && echo more >> app.txt && git commit -qam more && git push -q origin HEAD:main",
    );
    c.fetch().unwrap();
    let f = c.freshness().unwrap().unwrap();
    assert!(
        f.stale && f.behind.unwrap_or(0) >= 1,
        "behind with max_behind = 0: {f:?}"
    );
    // lock.txt changed on the base, so the deps step makes it stale on its own
    assert_eq!(f.changed_steps, ["deps"], "{f:?}");
    assert!(
        f.reason
            .as_deref()
            .unwrap_or("")
            .starts_with("deps inputs changed"),
        "{f:?}"
    );
    // lock.txt changed on main (the bump commit), so the deps warm step runs
    let g2 = c.refresh(&Silent).expect("refresh");
    assert!(g2.timings.iter().any(|t| t.step == "warm deps"));
    assert!(!c.freshness().unwrap().unwrap().stale);
    assert_eq!(g2.generation, 2);
    assert_eq!(g2.commit, git(&root, &["rev-parse", "origin/main"]));
    assert!(c.info("feat-a", true).unwrap().mounted);
    // incremental: a commit that leaves lock.txt alone skips the deps warm step
    sh(
        &seed,
        "echo again >> app.txt && git commit -qam again && git push -q origin HEAD:main",
    );
    c.fetch().unwrap();
    let f = c.freshness().unwrap().unwrap();
    assert!(f.changed_steps.is_empty(), "lock.txt untouched: {f:?}");
    assert!(f.stale, "still stale by commit count with max_behind = 0: {f:?}");
    let events = Mutex::new(vec![]);
    let collect = |e: Event| events.lock().unwrap().push(e);
    c.refresh(&collect).expect("incremental refresh");
    let skipped = events
        .lock()
        .unwrap()
        .iter()
        .any(|e| matches!(e, Event::Skip { step, .. } if step == "warm deps"));
    assert!(skipped, "warm deps should be skipped when lock.txt is unchanged");
    // --full reruns everything
    let before = c.fill_spare(false).unwrap();
    assert!(matches!(before, SpareState::Ready(_)), "{before:?}");
    let g3 = c.refresh_with(&RefreshOptions { full: true }, &Silent).unwrap();
    assert!(g3.timings.iter().any(|t| t.step == "warm deps"));
    // the spare from gen 1 is stale now: gc names it, a fill replaces it
    assert!(
        matches!(c.spare_state(), SpareState::Stale(_)),
        "{:?}",
        c.spare_state()
    );
    assert!(c.gc(false).unwrap().iter().any(|a| a.contains("spare")));
    assert_eq!(c.fill_spare(false).unwrap(), SpareState::Ready(g3.generation));
    let n = c
        .new_clone(
            &NewOptions {
                detach: true,
                name: Some("peek".into()),
                ..Default::default()
            },
            &Silent,
        )
        .unwrap();
    assert!(
        std::fs::read_to_string(n.path.join("app.txt"))
            .unwrap()
            .contains("more")
    );
    assert!(
        n.timings.iter().any(|t| t.step == "claim spare"),
        "{:?}",
        n.timings
    );

    // prune without GitHub: only local proofs count. peek is a detached checkout
    // of base history, so it can go; branches with no PR stay.
    let (checks, warning) = c.merge_checks(true).unwrap();
    assert!(warning.is_some(), "no GitHub remote here");
    for m in &checks {
        let want = if m.clone == "peek" {
            Verdict::Prune
        } else {
            Verdict::Keep
        };
        assert_eq!(m.verdict, want, "{m:?}");
    }
    assert!(c.prune_cache().is_some_and(|p| p.checks.len() == checks.len()));

    // Branch suggestions for `new`: not the base, not one a clone has.
    let cands: Vec<String> = c.branch_candidates().into_iter().map(|b| b.name).collect();
    assert!(!cands.iter().any(|b| b == "main" || b == "feat/a"), "{cands:?}");

    // Broken outside clove: registration deleted (git worktree remove -f -f,
    // prune), or the worktree deleted while mounted. Both are flagged, and gc
    // finishes removing them, unless the clone holds uncommitted work: that
    // one gets its registration back and stays.
    for (name, how) in [
        ("gone-admin", "unregistered"),
        ("gone-tree", "worktree deleted"),
        ("gone-work", "unregistered"),
    ] {
        let b = c
            .new_clone(
                &NewOptions {
                    detach: true,
                    name: Some(name.into()),
                    ..Default::default()
                },
                &Silent,
            )
            .unwrap();
        if name == "gone-work" {
            std::fs::write(b.path.join("app.txt"), "unsaved work\n").unwrap();
        }
        if how == "unregistered" {
            std::fs::remove_dir_all(root.join(".git/worktrees").join(format!("clove-{name}"))).unwrap();
        } else {
            std::fs::remove_dir_all(&b.path).unwrap();
        }
        let issue = c.info(name, false).unwrap().issue.unwrap_or_default();
        assert!(issue.contains(how), "{name}: {issue}");
    }
    let plan = c.gc(false).unwrap();
    assert!(
        plan.iter().any(|a| a.contains("remove clone gone-admin")),
        "{plan:?}"
    );
    assert!(
        plan.iter().any(|a| a.contains("remove clone gone-tree")),
        "{plan:?}"
    );
    let done = c.gc(true).unwrap();
    assert!(
        done.iter()
            .any(|a| a.starts_with("kept clone gone-work: ") && a.contains("uncommitted changes")),
        "{done:?}"
    );
    let names = c.clone_names().unwrap();
    let gone: Vec<_> = names.iter().filter(|n| n.starts_with("gone-")).collect();
    assert_eq!(gone, ["gone-work"]);
    let kept = c.info("gone-work", false).unwrap();
    assert_eq!(kept.issue, None);
    assert_eq!(git(&kept.path, &["status", "--porcelain"]), "M app.txt");
    c.remove(
        "gone-work",
        &RemoveOptions {
            force: true,
            ..Default::default()
        },
        &Silent,
    )
    .unwrap();
    // A healthy clone's lock tells git users what to run instead.
    let lock = std::fs::read_to_string(root.join(".git/worktrees/clove-peek/locked")).unwrap();
    assert!(lock.contains("clove rm peek"), "{lock}");

    // Auto-prune: a merged, clean clone goes once git has been quiet in it
    // for an hour; a just-touched one stays. Each removal is in the history.
    for b in ["done/old", "done/fresh"] {
        let info = c
            .new_clone(
                &NewOptions {
                    branch: Some(b.into()),
                    ..Default::default()
                },
                &Silent,
            )
            .unwrap();
        sh(
            &info.path,
            &format!("echo {b} > done.txt && git add done.txt && git commit -qm {b}"),
        );
    }
    let checks = c
        .merge_checks_with(false, |asks| {
            let prs = asks
                .iter()
                .filter(|(_, b)| b.starts_with("done/"))
                .map(|(k, b)| {
                    let pr = clove_core::Pr {
                        number: 7,
                        state: clove_core::PrState::Merged,
                        head_oid: git(&root, &["rev-parse", b]),
                        title: String::new(),
                        url: String::new(),
                        attention: None,
                    };
                    (k.clone(), pr)
                })
                .collect();
            (prs, None)
        })
        .unwrap()
        .clones;
    sh(
        &root,
        &format!(
            "touch -t 202001010000 {d} {a}/index {a}/HEAD {a}/logs/HEAD",
            d = c.clone_dir("done-old").display(),
            a = c.clone_admin("done-old").display()
        ),
    );
    let gone = c.auto_prune_checks(&checks, &Silent);
    assert_eq!(gone, ["done-old"], "{checks:?}");
    let h = c.history();
    assert_eq!(
        (h[0].name.as_str(), h[0].by),
        ("done-old", clove_core::history::By::AutoPrune)
    );
    assert!(h[0].branch_deleted && h[0].restore().is_some(), "{:?}", h[0]);
    let why = c.resolve("done/old").unwrap_err().to_string();
    assert!(
        why.contains("auto-pruned done-old") && why.contains("clove restore done-old"),
        "{why}"
    );
    c.remove("done-fresh", &RemoveOptions::default(), &Silent)
        .unwrap();

    // Update: the clone's branch comes onto the new base and setup reruns
    // for the changed lockfile. A conflicting edit stops with the file
    // listed; abort puts the branch back; continue finishes once fixed.
    {
        use clove_core::update::{Strategy, Update, UpdateOptions};
        let read = |p: std::path::PathBuf| std::fs::read_to_string(p).unwrap();
        let up = |opts: &UpdateOptions| c.update("feat-up", opts, &Silent);
        let u = c
            .new_clone(
                &NewOptions {
                    branch: Some("feat/up".into()),
                    ..Default::default()
                },
                &Silent,
            )
            .unwrap();
        sh(
            &u.path,
            "echo mine > mine.txt && git add mine.txt && git commit -qm mine",
        );
        sh(
            &seed,
            "git pull -q --rebase origin main && echo v-update > lock.txt && git commit -qam lock && git push -q origin main",
        );
        // A refresh moves the golden image on; the update brings the clone
        // onto it, so the clone counts as the new generation.
        let made_from = c.info("feat-up", false).unwrap().golden_generation;
        let current = c.refresh(&Silent).unwrap().generation;
        assert!(current > made_from);
        let r = up(&UpdateOptions::default()).unwrap();
        assert!(matches!(r, Update::Updated { commits: Some(1), .. }), "{r:?}");
        assert_eq!(c.info("feat-up", false).unwrap().golden_generation, current);
        assert_eq!(
            read(u.path.join("deps/installed")),
            "v-update\n",
            "setup reran for the new lockfile"
        );
        assert!(matches!(
            up(&UpdateOptions::default()).unwrap(),
            Update::UpToDate { .. }
        ));

        sh(&u.path, "echo clone > app.txt && git commit -qam clone-edit");
        sh(
            &seed,
            "echo base > app.txt && git commit -qam base && git push -q origin main",
        );
        match up(&UpdateOptions::default()).unwrap() {
            Update::Conflict { files, strategy, .. } => {
                assert_eq!(files, ["app.txt"]);
                assert_eq!(strategy, Strategy::Rebase);
            }
            other => panic!("expected a conflict: {other:?}"),
        }
        assert_eq!(
            c.info("feat-up", false).unwrap().operation,
            Some(Strategy::Rebase)
        );
        assert!(
            up(&UpdateOptions::default()).is_err(),
            "mid-rebase: update refuses"
        );
        c.update_abort("feat-up").unwrap();
        assert_eq!(c.info("feat-up", false).unwrap().operation, None);
        assert_eq!(
            read(u.path.join("app.txt")),
            "clone\n",
            "abort puts the branch back"
        );

        assert!(matches!(
            up(&UpdateOptions::default()).unwrap(),
            Update::Conflict { .. }
        ));
        // The resolver runs in the clone with the prompt as its last argument.
        let prompt = c.resolve_prompt("feat-up").unwrap();
        assert!(
            prompt.contains("app.txt") && prompt.contains("clove update --continue feat-up"),
            "{prompt}"
        );
        let mut with_resolver = Clove::open(&root).unwrap();
        with_resolver.config.update.resolver = Some("printf %s > resolver-saw.txt".into());
        let (who, mut cmd) = with_resolver.resolver_command("feat-up").unwrap();
        assert_eq!(who, "Printf");
        assert!(cmd.status().unwrap().success());
        assert_eq!(read(u.path.join("resolver-saw.txt")), prompt);
        std::fs::remove_file(u.path.join("resolver-saw.txt")).unwrap();
        std::fs::write(u.path.join("app.txt"), "both\n").unwrap();
        assert!(c.update_continue("feat-up", &Silent).is_err(), "not added yet");
        sh(&u.path, "git add app.txt");
        let r = c.update_continue("feat-up", &Silent).unwrap();
        assert!(matches!(r, Update::Updated { commits: None, .. }), "{r:?}");
        assert_eq!(git(&u.path, &["log", "-1", "--format=%s"]), "clone-edit");
        assert_eq!(c.info("feat-up", false).unwrap().operation, None);

        // Uncommitted changes: refused, unless set aside and reapplied.
        sh(
            &seed,
            "echo x > other.txt && git add other.txt && git commit -qm other && git push -q origin main",
        );
        std::fs::write(u.path.join("mine.txt"), "dirty\n").unwrap();
        let e = up(&UpdateOptions::default()).unwrap_err().to_string();
        assert!(e.contains("uncommitted"), "{e}");
        let r = up(&UpdateOptions {
            autostash: true,
            ..Default::default()
        })
        .unwrap();
        assert!(matches!(r, Update::Updated { .. }), "{r:?}");
        assert_eq!(read(u.path.join("mine.txt")), "dirty\n");
        assert!(u.path.join("other.txt").exists());
        c.remove(
            "feat-up",
            &RemoveOptions {
                force: true,
                delete_branch: true,
                ..Default::default()
            },
            &Silent,
        )
        .unwrap();
    }

    // Rename: folder, mount point, git registration and branch move together,
    // and git keeps working in the clone afterwards.
    {
        use clove_core::{BranchChoice, RenameOptions};
        let opts = |branch| RenameOptions {
            branch,
            ..Default::default()
        };
        let gen_ = c.new_clone(&NewOptions::default(), &Silent).unwrap();
        let generated = gen_.name.clone();
        assert_eq!(gen_.branch.as_deref(), Some(generated.as_str()));
        let old_path = gen_.path.clone();
        let d = c
            .rename(&generated, "login", &opts(BranchChoice::Auto), &Silent)
            .unwrap();
        assert_eq!(d.clone.name, "login");
        assert_eq!(
            d.clone.branch.as_deref(),
            Some("login"),
            "named after it: follows"
        );
        assert!(d.branch_renamed && d.branch_note.is_none());
        assert_eq!(d.clone.path, c.clone_worktree("login"));
        assert!(d.clone.mounted);
        assert!(!old_path.exists() && !c.clone_mount(&generated).exists());
        assert!(!c.clone_dir(&generated).exists() && !c.clone_admin(&generated).exists());
        let p = d.clone.path.clone();
        assert_eq!(git(&p, &["status", "--porcelain"]), "");
        assert_eq!(git(&p, &["branch", "--show-current"]), "login");
        sh(
            &p,
            "echo signed > login.txt && git add login.txt && git commit -qm login",
        );
        assert!(git(&root, &["log", "--oneline", "login"]).contains("login"));
        let list = git(&root, &["worktree", "list", "--porcelain"]);
        assert!(list.contains(&format!("worktree {}", p.display())), "{list}");
        assert!(!list.contains(&old_path.display().to_string()), "{list}");
        assert!(!git(&root, &["branch", "--list", &generated]).contains(&generated));
        let lock = std::fs::read_to_string(c.clone_admin("login").join("locked")).unwrap();
        assert!(lock.contains("clove rm login"), "{lock}");
        let env = std::fs::read_to_string(c.clone_mount("login").join(".clove-env")).unwrap();
        assert!(env.contains("CLOVE_NAME=login"), "{env}");
        assert!(c.resolve(&generated).is_err());
        assert!(c.gc(false).unwrap().is_empty(), "{:?}", c.gc(false).unwrap());

        // A slash in the new name stays in the branch.
        let d = c
            .rename("login", "feat/sign-in", &opts(BranchChoice::Auto), &Silent)
            .unwrap();
        assert_eq!(d.clone.name, "feat-sign-in");
        assert_eq!(d.clone.branch.as_deref(), Some("feat/sign-in"));
        let p = d.clone.path.clone();

        // A pushed branch stays unless asked by name.
        sh(&p, "git push -q -u origin feat/sign-in");
        let d = c
            .rename("feat-sign-in", "sign-in", &opts(BranchChoice::Auto), &Silent)
            .unwrap();
        assert_eq!(d.clone.branch.as_deref(), Some("feat/sign-in"));
        assert!(!d.branch_renamed);
        assert!(
            d.branch_note.as_deref().is_some_and(|n| n.contains("pushed")),
            "{:?}",
            d.branch_note
        );
        let d = c
            .rename(
                "sign-in",
                "sign-in",
                &opts(BranchChoice::To("feat/signin".into())),
                &Silent,
            )
            .unwrap();
        assert!(d.branch_renamed);
        assert_eq!(d.clone.branch.as_deref(), Some("feat/signin"));
        assert_eq!(git(&d.clone.path, &["branch", "--show-current"]), "feat/signin");
        // --keep-branch leaves it alone.
        let d = c
            .rename("sign-in", "keep-me", &opts(BranchChoice::Keep), &Silent)
            .unwrap();
        assert_eq!(d.clone.branch.as_deref(), Some("feat/signin"));
        assert!(!d.branch_renamed);
        // Taken or empty names are refused.
        for (to, why) in [("feat-b", "already exists"), ("//", "can't be a clone name")] {
            let e = c
                .rename("keep-me", to, &opts(BranchChoice::Auto), &Silent)
                .unwrap_err();
            assert!(format!("{e:#}").contains(why), "{to}: {e:#}");
        }

        // In use: refused, naming the process, unless forced.
        let p = c.clone_worktree("keep-me");
        let mut busy = Command::new("sleep").arg("60").current_dir(&p).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let e = c
            .rename("keep-me", "busy", &opts(BranchChoice::Auto), &Silent)
            .unwrap_err();
        assert!(
            matches!(clove_core::Refusal::of(&e), Some(clove_core::Refusal::InUse { users, .. }) if !users.is_empty()),
            "{e:#}"
        );
        let e = format!("{e:#}");
        // `sleep` may be coreutils' multicall binary.
        assert!(e.contains("in use by") && e.contains("--force"), "{e}");
        assert!(c.clone_meta("keep-me").unwrap().is_some() && p.exists());
        let forced = RenameOptions {
            force: true,
            ..Default::default()
        };
        let d = c.rename("keep-me", "busy", &forced, &Silent).unwrap();
        let _ = busy.kill();
        let _ = busy.wait();
        assert_eq!(git(&d.clone.path, &["status", "--porcelain"]), "");

        // Unmounted: it mounts first, and remounts from its new image later.
        c.unmount("busy", false).unwrap();
        let d = c
            .rename("busy", "parked", &opts(BranchChoice::Auto), &Silent)
            .unwrap();
        assert!(d.clone.mounted);
        c.unmount("parked", false).unwrap();
        assert!(!c.info("parked", false).unwrap().mounted);
        let p = c.mount("parked").unwrap();
        assert_eq!(git(&p, &["status", "--porcelain"]), "");
        assert_eq!(git(&p, &["log", "-1", "--format=%s"]), "login");

        // Killed midway (state folder and mount point moved, nothing else):
        // gc names it and puts it back.
        std::fs::write(c.state.join("renaming.json"), r#"{"from":"parked","to":"half"}"#).unwrap();
        std::fs::rename(c.clone_dir("parked"), c.clone_dir("half")).unwrap();
        std::fs::rename(c.clone_mount("parked"), c.clone_mount("half")).unwrap();
        let plan = c.gc(false).unwrap();
        assert!(
            plan.iter().any(|a| a.contains("put back clone parked")),
            "{plan:?}"
        );
        c.gc(true).unwrap();
        assert!(c.clone_names().unwrap().contains(&"parked".to_string()));
        assert!(!c.clone_dir("half").exists() && !c.clone_mount("half").exists());
        assert!(c.info("parked", false).unwrap().mounted);
        assert_eq!(git(&p, &["status", "--porcelain"]), "");
        assert!(git(&root, &["worktree", "list"]).contains(&p.display().to_string()));

        c.remove(
            "parked",
            &RemoveOptions {
                delete_branch: true,
                force: true,
                ..Default::default()
            },
            &Silent,
        )
        .unwrap();
    }

    // remove refuses dirty clones without --force
    std::fs::write(a.path.join("app.txt"), "dirty\n").unwrap();
    assert!(
        c.require_clean_clone(&a.name)
            .unwrap_err()
            .to_string()
            .contains("has uncommitted changes")
    );
    assert!(c.remove("feat-a", &RemoveOptions::default(), &Silent).is_err());
    // Unmounted, it is checked all the same: rm mounts it to look.
    c.unmount("feat-a", false).unwrap();
    for err in [
        c.remove("feat-a", &RemoveOptions::default(), &Silent)
            .unwrap_err(),
        c.remove_or_defer("feat-a", &RemoveOptions::default(), &Silent)
            .unwrap_err(),
    ] {
        assert!(format!("{err:#}").contains("has uncommitted changes"), "{err:#}");
    }
    assert_eq!(
        std::fs::read_to_string(a.path.join("app.txt")).unwrap(),
        "dirty\n"
    );
    // --force takes the changes to the trash, but never drops unmerged commits: the branch stays.
    let warns = Mutex::new(vec![]);
    let collect = |e: Event| {
        if let Event::Warn { message } = e {
            warns.lock().unwrap().push(message);
        }
    };
    c.remove(
        "feat-a",
        &RemoveOptions {
            force: true,
            delete_branch: true,
            branch_merged: false,
            unlock: false,
            ..Default::default()
        },
        &collect,
    )
    .unwrap();
    assert!(git(&root, &["branch", "--list", "feat/a"]).contains("feat/a"));
    let w = warns.lock().unwrap().join("\n");
    assert!(
        w.contains("kept branch feat/a: it has unpushed commits not in"),
        "{w}"
    );
    git(&root, &["branch", "-D", "feat/a"]);
    c.remove("feat-b", &RemoveOptions::default(), &Silent).unwrap();
    c.remove("peek", &RemoveOptions::default(), &Silent).unwrap();
    // The trash on real storage: peek comes back mounted, then goes for good.
    let back = c.restore("peek", None, &Silent).unwrap();
    assert!(
        back.clone.mounted && back.clone.path.join(".git").is_file(),
        "{back:?}"
    );
    let purge = RemoveOptions {
        purge: true,
        ..Default::default()
    };
    c.remove("peek", &purge, &Silent).unwrap();
    assert!(c.trash().iter().all(|t| t.entry.name != "peek"));
    assert!(!c.empty_trash(None).unwrap().is_empty());
    assert!(c.list(false).unwrap().is_empty());
    assert!(
        c.gc(false).unwrap().is_empty(),
        "nothing left behind: {:?}",
        c.gc(false).unwrap()
    );
    assert!(!git(&root, &["worktree", "list"]).contains("clones"));

    // deinit detaches a mounted spare too
    assert!(matches!(c.fill_spare(false).unwrap(), SpareState::Ready(_)));
    let clone_root = c.config.clone_root.clone();
    c.deinit(&Silent).unwrap();
    assert!(!t.join("state/repos").join(&c.id).exists());
    assert!(!clone_root.exists(), "empty clones folder removed");
}
