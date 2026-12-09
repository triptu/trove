//! The `clove` binary end to end on a temp repo with real disk images: each
//! command's stdout, stderr and exit code, snapshotted. `--json` output is
//! what agents and scripts parse, so a diff here is a breaking change.
//! macOS only, like clove-core's e2e: it drives diskutil.

#![cfg(target_os = "macos")]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const CONFIG: &str = r#"
golden = "image"
image_size = "2G"
[refresh]
auto = false
max_behind = 0
[[step]]
name = "deps"
warm = "mkdir -p deps && cp lock.txt deps/installed"
setup = "cp lock.txt deps/installed"
watch = ["lock.txt"]
"#;

fn sh(dir: &Path, script: &str) {
    let out = Command::new("sh")
        .arg("-c")
        .arg(script)
        .current_dir(dir)
        .envs(git_env())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{script}\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn git_env() -> Vec<(&'static str, &'static str)> {
    vec![
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_DISCOVERY_ACROSS_FILESYSTEM", "1"),
        ("GIT_AUTHOR_NAME", "t"),
        ("GIT_AUTHOR_EMAIL", "t@t"),
        ("GIT_COMMITTER_NAME", "t"),
        ("GIT_COMMITTER_EMAIL", "t@t"),
        ("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z"),
        ("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z"),
    ]
}

/// Ejects every volume mounted under the test dir, so a failing assertion
/// does not leave disk images attached.
struct UnmountOnDrop(PathBuf);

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
                let _ = Command::new("diskutil").args(["eject", dev]).output();
            }
        }
    }
}

struct Env {
    t: PathBuf,
    /// Run-specific values (pids) to hide, as (regex, replacement).
    extra: std::cell::RefCell<Vec<(String, String)>>,
}

impl Env {
    /// Runs clove in `dir` with nothing from the caller's environment but PATH.
    fn run(&self, dir: &Path, args: &[&str], stdin: Option<&str>) -> String {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_trove"));
        cmd.args(args)
            .current_dir(dir)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.t.join("home"))
            .env("TMPDIR", self.t.join("tmp"))
            .env("SHELL", "/bin/zsh")
            .env("COLUMNS", "100")
            .env("CLOVE_HOME", self.t.join("state"))
            .env("CLOVE_CLONE_ROOT", self.t.join("app/clones"))
            .env("CLOVE_CONFIG", self.t.join("no-user-config.toml"))
            .env("CLOVE_NO_SERVICE", "1")
            .env("CLOVE_SERVICE_DRY_RUN", "1")
            .env("CLOVE_NO_UPDATE_CHECK", "1")
            .env("CLOVE_NO_AUTO_REFRESH", "1")
            .env("CLOVE_NO_DISK_PRESSURE", "1")
            .envs(git_env())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        if let Some(s) = stdin {
            child.stdin.take().unwrap().write_all(s.as_bytes()).unwrap();
        }
        drop(child.stdin.take());
        let out = child.wait_with_output().unwrap();
        format!(
            "$ clove {}\nexit: {}\n--- stdout\n{}--- stderr\n{}",
            args.join(" "),
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    }
}

/// Times, sizes, hashes, pids and the temp dir vary run to run.
fn filters(t: &Path) -> Vec<(String, String)> {
    let canon = t.to_string_lossy().to_string();
    let plain = canon.strip_prefix("/private").unwrap_or(&canon).to_string();
    vec![
        (regex_escape(&canon), "[TMP]".into()),
        (regex_escape(&plain), "[TMP]".into()),
        (r"\b[0-9a-f]{40}\b".into(), "[SHA]".into()),
        (
            r#""(\w*_ms|ms|\w*_at|at|\w*_bytes|bytes|age_secs|pid|\w*_secs|active|mtime)": -?[0-9.e+-]+"#
                .into(),
            r#""$1": [N]"#.into(),
        ),
        (r"\b\d+(\.\d+)?(ms|s)\b".into(), "[T]".into()),
        (r"\b\d+m\d\ds\b".into(), "[T]".into()),
        (r"\b\d+[mhd]\b".into(), "[T]".into()),
        (r"\b\d+(\.\d+)? ?(B|KB|MB|GB|K|M|G)\b".into(), "[SIZE]".into()),
        (r"\b[0-9a-f]{7,12}\b".into(), "[REV]".into()),
        (r"pid \d+".into(), "pid [PID]".into()),
        // ASIF images need macOS 26; older runners get sparse ones.
        (
            r#""backend": "(asif|sparse)""#.into(),
            r#""backend": "[BACKEND]""#.into(),
        ),
        // Long values in `config get` are cut to fit, at a length that
        // depends on the temp dir's.
        (r"(clone_root +)\S+".into(), "$1[PATH]".into()),
        // Table columns are as wide as their widest (filtered) value.
        (r"(\S)  +".into(), "$1  ".into()),
    ]
}

fn regex_escape(s: &str) -> String {
    s.chars()
        .flat_map(|c| {
            if r"\.+*?()|[]{}^$#&-~".contains(c) {
                vec!['\\', c]
            } else {
                vec![c]
            }
        })
        .collect()
}

macro_rules! shot {
    ($env:expr, $name:expr, $dir:expr, $args:expr) => {
        shot!($env, $name, $dir, $args, None)
    };
    ($env:expr, $name:expr, $dir:expr, $args:expr, $stdin:expr) => {{
        let text = $env.run($dir, $args, $stdin);
        let mut s = insta::Settings::clone_current();
        s.set_snapshot_path("snapshots");
        s.set_prepend_module_to_snapshot(false);
        s.set_omit_expression(true);
        for (re, to) in $env.extra.borrow().iter().cloned().chain(filters(&$env.t)) {
            s.add_filter(&re, to);
        }
        s.bind(|| insta::assert_snapshot!($name, text));
    }};
}

#[test]
fn every_command_output() {
    let tmp = tempfile::Builder::new()
        .prefix("clove-cli")
        .tempdir_in(std::env::temp_dir())
        .unwrap();
    let t = tmp.path().canonicalize().unwrap();
    let _unmount = UnmountOnDrop(t.clone());
    std::fs::create_dir_all(t.join("home")).unwrap();
    std::fs::create_dir_all(t.join("tmp")).unwrap();
    let e = Env {
        t: t.clone(),
        extra: Default::default(),
    };

    let remote = t.join("remote.git");
    sh(&t, &format!("git init -q --bare -b main {}", remote.display()));
    let seed = t.join("seed");
    sh(&t, &format!("git clone -q {} seed", remote.display()));
    std::fs::write(seed.join(".clove.toml"), CONFIG).unwrap();
    std::fs::write(seed.join(".gitignore"), "deps/\n.env\nclones/\n").unwrap();
    std::fs::write(seed.join("lock.txt"), "v1\n").unwrap();
    std::fs::write(seed.join("app.txt"), "hello\n").unwrap();
    std::fs::create_dir_all(seed.join("pkg")).unwrap();
    std::fs::write(seed.join("pkg/package.json"), "{\"name\":\"pkg\"}\n").unwrap();
    sh(
        &seed,
        "git add -A && git commit -qm init && git push -q origin main",
    );
    let root = t.join("app");
    sh(&t, &format!("git clone -q {} app", remote.display()));
    std::fs::write(root.join(".env"), "SECRET=1\n").unwrap();
    let r = root.as_path();

    // Before init.
    shot!(e, "ls_uninit_json", r, &["ls", "--json"]);
    shot!(e, "path_missing_json", r, &["path", "nope", "--json"]);
    shot!(e, "path_missing", r, &["path", "nope"]);
    shot!(e, "repos_empty_json", r, &["repos", "--json"]);
    shot!(e, "repos_empty", r, &["repos"]);

    shot!(e, "init_json", r, &["init", "--json"]);
    shot!(
        e,
        "refresh_if_stale_json",
        r,
        &["refresh", "--if-stale", "--json"]
    );
    shot!(
        e,
        "refresh_all_if_stale_json",
        r,
        &["refresh", "--all-repos", "--if-stale", "--json"]
    );
    shot!(e, "refresh_if_stale", r, &["refresh", "--if-stale"]);
    shot!(e, "check_prs", r, &["check-prs"]);

    shot!(e, "new_a_json", r, &["new", "feat/a", "--json"]);
    shot!(e, "new_b", r, &["new", "feat/b", "--no-cd"]);
    shot!(e, "new_dup_json", r, &["new", "feat/a", "--json"]);
    shot!(e, "ls_json", r, &["ls", "--json"]);
    shot!(e, "ls", r, &["ls"]);
    shot!(e, "ls_fast", r, &["ls", "--fast"]);
    shot!(e, "ls_worktrees_json", r, &["ls", "--worktrees", "--json"]);
    shot!(e, "status_json", r, &["status", "--json"]);
    shot!(e, "status", r, &["status"]);
    shot!(e, "repos_json", r, &["repos", "--json"]);
    shot!(e, "repos", r, &["repos"]);
    // No GitHub remote: no PRs, so nothing to flag.
    shot!(e, "prs_json", r, &["prs", "--json"]);
    shot!(e, "prs", r, &["prs"]);
    shot!(e, "path_json", r, &["path", "feat-a", "--json"]);
    shot!(e, "path", r, &["path", "feat-a"]);
    shot!(e, "cd_json", r, &["cd", "feat-a", "--json"]);
    shot!(e, "cd", r, &["cd", "feat-a"]);
    shot!(e, "cd_root_json", r, &["cd", "--json"]);

    let a = t.join("app/clones/feat-a/app");
    std::fs::write(a.join("app.txt"), "changed\n").unwrap();
    std::fs::write(a.join("pkg/new.txt"), "new\n").unwrap();
    shot!(e, "diff_json", r, &["diff", "feat-a", "--json"]);
    shot!(e, "diff_stat", r, &["diff", "feat-a", "--stat"]);
    shot!(e, "diff_packages", r, &["diff", "feat-a", "--packages"]);
    shot!(e, "diff_patch", r, &["diff", "feat-a"]);
    shot!(e, "diff_clean", r, &["diff", "feat-b"]);

    shot!(
        e,
        "checkpoint_json",
        r,
        &["checkpoint", "feat-a", "one", "--json"]
    );
    shot!(e, "checkpoint", r, &["checkpoint", "feat-a", "two"]);
    shot!(e, "checkpoints_json", r, &["checkpoints", "feat-a", "--json"]);
    shot!(e, "checkpoints", r, &["checkpoints", "feat-a"]);
    shot!(e, "checkpoints_none", r, &["checkpoints", "feat-b"]);
    shot!(e, "rewind_json", r, &["rewind", "feat-a", "one", "--json"]);
    shot!(e, "rewind", r, &["rewind", "feat-a", "two"]);
    shot!(
        e,
        "checkpoint_drop_json",
        r,
        &["checkpoint", "feat-a", "two", "--drop", "--json"]
    );
    shot!(
        e,
        "checkpoint_drop",
        r,
        &["checkpoint", "feat-a", "one", "--drop"]
    );

    shot!(e, "fork_json", r, &["fork", "feat-a", "feat-a-x", "--json"]);
    shot!(e, "fork", r, &["fork", "feat-a", "feat-a-y"]);
    shot!(e, "ls_tree", r, &["ls"]);
    shot!(e, "ls_flat", r, &["ls", "--flat"]);

    shot!(e, "rename_json", r, &["rename", "feat-b", "feat-c", "--json"]);
    shot!(e, "rename", r, &["rename", "feat-c", "feat-d"]);
    shot!(e, "setup_json", r, &["setup", "feat-d", "--json"]);
    shot!(e, "setup", r, &["setup", "feat-d", "--all"]);

    shot!(e, "update_json", r, &["update", "feat-d", "--json"]);
    std::fs::write(seed.join("app.txt"), "hello again\n").unwrap();
    sh(&seed, "git commit -qam two && git push -q origin main");
    shot!(e, "update_moved_json", r, &["update", "feat-d", "--json"]);
    shot!(e, "update_moved", r, &["update", "feat-a-y"]);
    shot!(
        e,
        "update_abort_json",
        r,
        &["update", "feat-d", "--abort", "--json"]
    );
    shot!(e, "update_abort", r, &["update", "feat-d", "--abort"]);
    shot!(e, "refresh_json", r, &["refresh", "--json"]);
    shot!(e, "refresh", r, &["refresh"]);
    shot!(e, "refresh_all_json", r, &["refresh", "--all-repos", "--json"]);
    shot!(e, "prune_json", r, &["prune", "--json"]);

    let mut held = Command::new("/bin/sleep")
        .arg("60")
        .current_dir(&a)
        .spawn()
        .unwrap();
    let pid = held.id().to_string();
    e.extra.borrow_mut().push((format!(r"\b{pid}\b"), "[PID]".into()));
    // Reaped as soon as it ends, or it lingers as a zombie that still "runs".
    let reaper = std::thread::spawn(move || held.wait());
    shot!(
        e,
        "ps_stop_json",
        r,
        &["ps", "feat-a", "--stop", "--pid", &pid, "--yes", "--json"]
    );
    let _ = reaper.join();
    shot!(
        e,
        "ps_stop_missing_json",
        r,
        &["ps", "feat-a", "--stop", "--pid", "1", "--yes", "--json"]
    );
    shot!(e, "sessions_json", r, &["sessions", "--all", "--json"]);
    shot!(e, "sessions", r, &["sessions", "--all"]);
    shot!(e, "sessions_one_json", r, &["sessions", "feat-a", "--json"]);
    shot!(
        e,
        "sessions_show_missing_json",
        r,
        &["sessions", "show", "zzz", "--json"]
    );

    shot!(e, "config_json", r, &["config", "--json"]);
    shot!(e, "config_get_json", r, &["config", "get", "--json"]);
    shot!(e, "config_get", r, &["config", "get"]);
    shot!(e, "config_get_one_json", r, &["config", "get", "base", "--json"]);
    shot!(e, "config_get_one", r, &["config", "get", "base"]);
    shot!(
        e,
        "config_set_json",
        r,
        &["config", "set", "update.strategy", "merge", "--json"]
    );
    shot!(
        e,
        "config_set",
        r,
        &["config", "set", "update.strategy", "rebase"]
    );
    shot!(
        e,
        "config_unset_json",
        r,
        &["config", "unset", "update.strategy", "--json"]
    );
    shot!(e, "config_unset", r, &["config", "unset", "update.strategy"]);

    shot!(e, "unmount_json", r, &["unmount", "feat-d", "--json"]);
    shot!(e, "unmount", r, &["unmount", "feat-a-y"]);
    shot!(e, "ls_unmounted", r, &["ls"]);
    shot!(e, "mount_json", r, &["mount", "feat-d", "--json"]);
    shot!(e, "mount", r, &["mount", "feat-a-y"]);

    shot!(e, "rm_forks_json", r, &["rm", "feat-a", "--json"]);
    shot!(e, "rm_forks", r, &["rm", "feat-a"]);
    shot!(e, "rm_json", r, &["rm", "feat-a-y", "--json"]);
    shot!(e, "rm_dirty_with_forks", r, &["rm", "feat-a", "--with-forks"]);
    shot!(e, "rm_missing_json", r, &["rm", "nope", "--json"]);
    shot!(e, "rm_force_json", r, &["rm", "feat-a-y", "--force", "--json"]);
    shot!(
        e,
        "rm_with_forks",
        r,
        &["rm", "feat-a", "--with-forks", "--force"]
    );

    sh(r, "git worktree add -q ../plain -b plain");
    shot!(e, "ls_plain", r, &["ls"]);
    shot!(e, "ls_worktrees", r, &["ls", "--worktrees"]);
    shot!(e, "rm_plain_json", r, &["rm", "plain", "--json"]);

    shot!(e, "gc_json", r, &["gc", "--json"]);
    shot!(e, "gc", r, &["gc"]);
    shot!(e, "log_json", r, &["log", "--json"]);
    shot!(e, "log", r, &["log"]);
    shot!(e, "log_all", r, &["log", "--all-repos", "-n", "2"]);
    shot!(e, "service_status_json", r, &["service", "status", "--json"]);

    let hook_dir = format!("--dir={}", root.display());
    shot!(e, "hook_check", r, &["hook", "check", &hook_dir]);
    shot!(e, "hook_check_unmanaged", r, &["hook", "check", "--dir=/"]);
    shot!(e, "hook_claude", r, &["hook", "claude"]);
    let list_input = format!("{{\"sourceDirectory\": \"{}\"}}", root.display());
    shot!(
        e,
        "hook_opencode_list",
        r,
        &["hook", "opencode-worktree-list"],
        Some(list_input.as_str())
    );
    shot!(e, "hook_bad_input", r, &["hook", "worktree-create"], Some("nope"));

    shot!(e, "unmount_all_json", r, &["unmount", "--json"]);
    shot!(e, "deinit_with_clones_json", r, &["deinit", "--json"]);
    shot!(e, "rm_all_json", r, &["rm", "--all", "--force", "--json"]);
    shot!(e, "deinit_with_trash_json", r, &["deinit", "--json"]);
    shot!(
        e,
        "trash_empty_json",
        r,
        &[
            "trash", "empty", "feat-a", "feat-a-x", "feat-a-y", "feat-d", "--json"
        ]
    );
    shot!(e, "deinit_json", r, &["deinit", "--json"]);
    shot!(e, "ls_after_deinit", r, &["ls"]);
}

/// `--help` for every command: the flags, their help and defaults.
#[test]
fn help_for_every_command() {
    let tmp = tempfile::tempdir().unwrap();
    let t = tmp.path().canonicalize().unwrap();
    let e = Env {
        t: t.clone(),
        extra: Default::default(),
    };
    let top = e.run(&t, &["--help"], None);
    let mut text = top.clone();
    let hidden = ["watch-prs", "check-prs", "remove-pending", "spare"];
    for n in subcommands(&top).into_iter().chain(hidden.map(String::from)) {
        let out = e.run(&t, &[&n, "--help"], None);
        text.push_str(&out);
        for s in subcommands(&out) {
            text.push_str(&e.run(&t, &[&n, &s, "--help"], None));
        }
    }
    for (n, s) in [
        ("hook", "check"),
        ("hook", "opencode-worktree-abort"),
        ("service", "sync"),
    ] {
        text.push_str(&e.run(&t, &[n, s, "--help"], None));
    }
    let mut s = insta::Settings::clone_current();
    s.set_snapshot_path("snapshots");
    s.set_prepend_module_to_snapshot(false);
    s.set_omit_expression(true);
    s.add_filter(r"clove \d+\.\d+\.\d+", "clove [VERSION]");
    s.bind(|| insta::assert_snapshot!("help", text));
}

/// The names in a help text's `Commands:` list; wrapped descriptions are
/// indented deeper than the names.
fn subcommands(help: &str) -> Vec<String> {
    let Some(list) = help.split("Commands:\n").nth(1) else {
        return vec![];
    };
    list.lines()
        .take_while(|l| !l.is_empty())
        .filter(|l| l.starts_with("  ") && !l[2..].starts_with(' '))
        .filter_map(|l| l.split_whitespace().next())
        .filter(|n| *n != "help")
        .map(String::from)
        .collect()
}
