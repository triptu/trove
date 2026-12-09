//! The checkout backend end to end: the main checkout is the golden
//! worktree, and clones are `clonefile` copies of it in plain folders. Its own
//! test binary, because clove reads its state dir from process-wide env vars.
//! macOS only.

#![cfg(target_os = "macos")]

use clove_core::{Clove, NewOptions, RemoveOptions, Silent};
use std::path::Path;
use std::process::Command;

fn sh(dir: &Path, script: &str) -> String {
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
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

const CONFIG: &str = r#"
golden = "checkout"
spare = false
[refresh]
auto = false
[[step]]
name = "deps"
warm = "mkdir -p deps && cp lock.txt deps/installed && echo warmed > deps/warm-ran"
setup = "cp lock.txt deps/installed && echo ran >> deps/setup-ran"
watch = ["lock.txt"]
"#;

#[test]
fn clones_of_the_main_checkout() {
    let tmp = tempfile::Builder::new()
        .prefix("trove-checkout")
        .tempdir()
        .unwrap();
    let t = tmp.path().canonicalize().unwrap();
    // SAFETY: single-threaded at this point; the only test in this binary.
    unsafe {
        std::env::set_var("CLOVE_HOME", t.join("state"));
        std::env::set_var("CLOVE_CLONE_ROOT", t.join("clones"));
        std::env::set_var("CLOVE_CONFIG", t.join("no-user-config.toml"));
        std::env::set_var("CLOVE_NO_DISK_PRESSURE", "1");
        std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
        std::env::set_var("GIT_AUTHOR_NAME", "t");
        std::env::set_var("GIT_AUTHOR_EMAIL", "t@t");
        std::env::set_var("GIT_COMMITTER_NAME", "t");
        std::env::set_var("GIT_COMMITTER_EMAIL", "t@t");
    }
    let remote = t.join("remote.git");
    sh(&t, &format!("git init -q --bare -b main {}", remote.display()));
    let seed = t.join("seed");
    sh(&t, &format!("git clone -q {} seed", remote.display()));
    std::fs::write(seed.join(".clove.toml"), CONFIG).unwrap();
    std::fs::write(seed.join(".gitignore"), "deps/\n.env\n").unwrap();
    std::fs::write(seed.join("lock.txt"), "v1\n").unwrap();
    std::fs::write(seed.join("app.txt"), "hello\n").unwrap();
    sh(
        &seed,
        "git add -A && git commit -qm init && git push -q origin main",
    );
    let root = t.join("app");
    sh(&t, &format!("git clone -q {} app", remote.display()));
    std::fs::write(root.join(".env"), "SECRET=1\n").unwrap();

    // A plain worktree of the repo, made by git: trove must never touch it.
    sh(&root, &format!("git worktree add -q -b plain {}", t.join("plain").display()));

    let c = Clove::discover(&root).unwrap();
    c.init(&Silent).unwrap();
    assert!(c.golden_is_checkout());
    assert_eq!(
        std::fs::read_to_string(root.join("deps/warm-ran")).unwrap(),
        "warmed\n"
    );
    assert_eq!(c.golden_worktree(), root);

    // Work in progress in the main checkout stays there.
    std::fs::write(root.join("app.txt"), "edited in main\n").unwrap();
    std::fs::write(root.join("scratch.txt"), "untracked in main\n").unwrap();
    // The base moves on, with a new lock file.
    sh(
        &seed,
        "echo v2 > lock.txt && echo more >> app.txt && git commit -qam v2 && git push -q origin main",
    );
    sh(&root, "git fetch -q origin");

    let info = c
        .new_clone(
            &NewOptions {
                branch: Some("feat/x".into()),
                fetch: Some(false),
                ..Default::default()
            },
            &Silent,
        )
        .unwrap();
    let wt = &info.path;
    assert_eq!(wt, &t.join("clones/feat-x"), "a plain folder, no volume level");
    assert_eq!(sh(wt, "git branch --show-current"), "feat/x");
    assert_eq!(
        sh(wt, "git rev-parse HEAD"),
        sh(&root, "git rev-parse origin/main")
    );
    assert_eq!(
        sh(wt, "git status --porcelain"),
        "",
        "main's edits and untracked files stay behind"
    );
    assert_eq!(
        std::fs::read_to_string(wt.join("app.txt")).unwrap(),
        "hello\nmore\n"
    );
    assert_eq!(
        std::fs::read_to_string(wt.join(".env")).unwrap(),
        "SECRET=1\n",
        "ignored files come along"
    );
    assert_eq!(
        std::fs::read_to_string(wt.join("deps/installed")).unwrap(),
        "v2\n",
        "setup reran: the lock file changed since the main checkout's commit"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("app.txt")).unwrap(),
        "edited in main\n"
    );
    assert!(root.join("scratch.txt").exists());
    // Not locked: `git worktree remove` works on it like on any worktree.
    let list = sh(&root, "git worktree list --porcelain");
    assert!(list.contains(&format!("worktree {}", wt.display())), "{list}");
    assert!(!list.contains("locked"), "{list}");

    // Uncommitted work refuses a plain remove.
    std::fs::write(wt.join("wip.txt"), "wip\n").unwrap();
    assert!(c.remove(&info.name, &RemoveOptions::default(), &Silent).is_err());
    assert!(wt.exists());
    c.remove(
        &info.name,
        &RemoveOptions {
            force: true,
            ..Default::default()
        },
        &Silent,
    )
    .unwrap();
    assert!(!wt.exists());
    assert!(!sh(&root, "git worktree list").contains("feat-x"));
    // Back from the trash, files as they were.
    c.restore(&info.name, None, &Silent).unwrap();
    assert_eq!(std::fs::read_to_string(wt.join("wip.txt")).unwrap(), "wip\n");
    assert_eq!(sh(wt, "git branch --show-current"), "feat/x");

    // Refresh leaves a main checkout with changes alone...
    let before = sh(&root, "git rev-parse HEAD");
    c.refresh(&Silent).unwrap();
    assert_eq!(sh(&root, "git rev-parse HEAD"), before);
    // ...and fast-forwards a clean one.
    sh(&root, "git checkout -q -- app.txt && rm scratch.txt");
    c.refresh(&Silent).unwrap();
    assert_eq!(
        sh(&root, "git rev-parse HEAD"),
        sh(&root, "git rev-parse origin/main")
    );

    // Removing trove from the repo, every clone with it, leaves every other
    // worktree registered.
    c.deinit_all(true, &Silent).unwrap();
    assert!(!wt.exists());
    assert!(sh(&root, "git worktree list").contains(&t.join("plain").display().to_string()));
    assert_eq!(sh(&t.join("plain"), "git branch --show-current"), "plain");
}
