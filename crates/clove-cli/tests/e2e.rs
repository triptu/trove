//! Black-box scenarios for the `clove` binary: each `tests/e2e/*.yaml` is one
//! test, run against real disk images (macOS) or a btrfs pool (Linux) in a
//! throwaway HOME. The format is in tests/e2e/README.md.
//!
//! Off unless `CLOVE_E2E=1`: they mount volumes, and Linux needs btrfs and sudo.

use libtest_mimic::{Arguments, Failed, Trial};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/e2e");
const OS: &str = if cfg!(target_os = "macos") {
    "macos"
} else {
    "linux"
};
const STEP_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    /// Committed on main and pushed to the bare origin.
    #[serde(default)]
    files: BTreeMap<String, String>,
    /// Written into the repo checkout only, never committed.
    #[serde(default)]
    local: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scenario {
    #[serde(default)]
    #[allow(dead_code)]
    about: String,
    #[serde(default)]
    os: Vec<String>,
    fixture: String,
    #[serde(default)]
    env: BTreeMap<String, String>,
    /// Scripts put first on PATH, e.g. a fake `gh`.
    #[serde(default)]
    bin: BTreeMap<String, String>,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    name: Option<String>,
    run: Option<String>,
    sh: Option<String>,
    write: Option<WriteFile>,
    spawn: Option<String>,
    #[serde(rename = "as")]
    as_: Option<String>,
    kill: Option<String>,
    #[serde(rename = "in")]
    in_: Option<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    stdin: Option<String>,
    #[serde(default)]
    os: Vec<String>,
    #[serde(default)]
    expect: Expect,
    #[serde(default)]
    capture: BTreeMap<String, String>,
    /// Seconds to keep re-running the step until `expect` holds.
    retry: Option<f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteFile {
    path: String,
    content: String,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Expect {
    exit: Option<i32>,
    json: Option<Value>,
    not_json: Option<Value>,
    #[serde(default)]
    stdout: Vec<String>,
    #[serde(default)]
    stderr: Vec<String>,
    #[serde(default)]
    not_stdout: Vec<String>,
    #[serde(default)]
    exist: Vec<String>,
    #[serde(default)]
    absent: Vec<String>,
    /// path -> text the file must contain.
    #[serde(default)]
    contains: BTreeMap<String, String>,
}

fn main() {
    let args = Arguments::from_args();
    let enabled = std::env::var("CLOVE_E2E").is_ok_and(|v| v == "1");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(DIR)
        .expect("tests/e2e")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "yaml") && !p.ends_with("fixtures.yaml"))
        .collect();
    paths.sort();
    let trials = paths
        .into_iter()
        .map(|path| {
            let name = path.file_stem().unwrap().to_string_lossy().to_string();
            let os = load::<Scenario>(&path).map(|s| s.os).unwrap_or_default();
            let here = os.is_empty() || os.iter().any(|o| o == OS);
            Trial::test(name, move || {
                if !here {
                    return Ok(());
                }
                run_scenario(&path).map_err(Failed::from)
            })
            .with_ignored_flag(!enabled || !here)
        })
        .collect();
    libtest_mimic::run(&args, trials).exit();
}

fn load<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_norway::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

struct World {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    vars: BTreeMap<String, String>,
    env: BTreeMap<String, String>,
    /// Name -> pid of what `spawn` started.
    spawned: BTreeMap<String, String>,
    log: String,
}

fn run_scenario(path: &Path) -> Result<(), String> {
    let s: Scenario = load(path)?;
    let mut fixtures: BTreeMap<String, Fixture> = load(&Path::new(DIR).join("fixtures.yaml"))?;
    let fixture = fixtures
        .remove(&s.fixture)
        .ok_or_else(|| format!("no fixture `{}` in fixtures.yaml", s.fixture))?;
    let mut w = World::new(&s, &fixture)?;
    let result = (|| {
        for (i, step) in s.steps.iter().enumerate() {
            if !step.os.is_empty() && !step.os.iter().any(|o| o == OS) {
                continue;
            }
            let label = format!(
                "step {} ({})",
                i + 1,
                step.name
                    .as_deref()
                    .unwrap_or_else(|| step_cmd(step).unwrap_or("?"))
            );
            w.step(step).map_err(|e| format!("{label} failed\n{e}"))?;
        }
        Ok::<(), String>(())
    })();
    let teardown = w.teardown();
    match (result, teardown) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(e), _) => Err(format!("{}: {e}\n\n--- steps run ---\n{}", path.display(), w.log)),
        (Ok(()), Err(e)) => Err(format!("{}: teardown: {e}", path.display())),
    }
}

fn step_cmd(s: &Step) -> Option<&str> {
    s.run.as_deref().or(s.sh.as_deref()).or(s.spawn.as_deref())
}

struct Output {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl World {
    fn new(s: &Scenario, f: &Fixture) -> Result<World, String> {
        let tmp = tempfile::Builder::new()
            .prefix("clove-cli-e2e-")
            .tempdir()
            .map_err(|e| e.to_string())?;
        // macOS hands out /var/..., which clove reports as /private/var/...
        let root = tmp.path().canonicalize().map_err(|e| e.to_string())?;
        let home = root.join("home");
        let bin = root.join("bin");
        for d in [&home, &bin] {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(
            home.join(".gitconfig"),
            "[user]\n\tname = e2e\n\temail = e2e@example.com\n[init]\n\tdefaultBranch = main\n",
        )
        .map_err(|e| e.to_string())?;
        let exe = PathBuf::from(env!("CARGO_BIN_EXE_trove"));
        std::os::unix::fs::symlink(&exe, bin.join("clove")).map_err(|e| e.to_string())?;
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
        let mut env: BTreeMap<String, String> = ["USER", "LOGNAME", "LANG", "TMPDIR"]
            .into_iter()
            .filter_map(|k| Some((k.to_string(), std::env::var(k).ok()?)))
            .collect();
        for (k, v) in [
            ("PATH", path.as_str()),
            ("HOME", &home.to_string_lossy()),
            ("XDG_CONFIG_HOME", &home.join(".config").to_string_lossy()),
            ("XDG_DATA_HOME", &home.join(".local/share").to_string_lossy()),
            ("XDG_STATE_HOME", &home.join(".local/state").to_string_lossy()),
            ("XDG_CACHE_HOME", &home.join(".cache").to_string_lossy()),
            ("SHELL", "/bin/bash"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("CLOVE_NO_SERVICE", "1"),
            ("CLOVE_NO_UPDATE_CHECK", "1"),
            ("CLOVE_NO_AUTO_REFRESH", "1"),
            ("CLOVE_NO_DISK_PRESSURE", "1"),
        ] {
            env.insert(k.into(), v.into());
        }
        let p = |p: PathBuf| p.to_string_lossy().to_string();
        let vars: BTreeMap<String, String> = [
            ("tmp", p(root.clone())),
            ("home", p(home.clone())),
            ("origin", p(root.join("origin.git"))),
            ("seed", p(root.join("seed"))),
            ("repo", p(root.join("app"))),
            ("clones", p(root.join("app.clove"))),
            ("os", OS.into()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let mut w = World {
            _tmp: tmp,
            root,
            vars,
            env,
            spawned: BTreeMap::new(),
            log: String::new(),
        };
        for (k, v) in &s.env {
            let v = w.expand(v)?;
            w.env.insert(k.clone(), v);
        }
        for (name, script) in &s.bin {
            let f = bin.join(name);
            std::fs::write(&f, w.expand(script)?).map_err(|e| e.to_string())?;
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| e.to_string())?;
        }
        w.build_fixture(f)?;
        Ok(w)
    }

    fn build_fixture(&mut self, f: &Fixture) -> Result<(), String> {
        let (root, seed, repo) = (self.root.clone(), self.var("seed"), self.var("repo"));
        self.sh_ok(
            &root,
            "git init -q --bare -b main origin.git && git clone -q origin.git seed",
        )?;
        for (rel, content) in &f.files {
            write_file(&Path::new(&seed).join(rel), &self.expand(content)?)?;
        }
        self.sh_ok(
            Path::new(&seed),
            "git add -A && git commit -qm init && git push -q origin main",
        )?;
        self.sh_ok(&root, "git clone -q origin.git app")?;
        for (rel, content) in &f.local {
            write_file(&Path::new(&repo).join(rel), &self.expand(content)?)?;
        }
        Ok(())
    }

    fn var(&self, k: &str) -> String {
        self.vars[k].clone()
    }

    fn sh_ok(&self, dir: &Path, script: &str) -> Result<(), String> {
        let o = self.exec(dir, script, None, &BTreeMap::new())?;
        if o.code != Some(0) {
            return Err(format!("fixture: {script}\n{}{}", o.stdout, o.stderr));
        }
        Ok(())
    }

    /// `${name}` from the built-ins and captures; `$name` and `$(...)` are left to sh.
    fn expand(&self, s: &str) -> Result<String, String> {
        let mut out = String::new();
        let mut rest = s;
        while let Some(i) = rest.find("${") {
            out.push_str(&rest[..i]);
            let end = rest[i..]
                .find('}')
                .ok_or_else(|| format!("unclosed ${{ in {s:?}"))?;
            let name = &rest[i + 2..i + end];
            match self.vars.get(name) {
                Some(v) => out.push_str(v),
                // Lowercase names are ours; anything else is a shell variable.
                None if name.chars().all(|c| c.is_ascii_lowercase() || c == '_') => {
                    return Err(format!(
                        "unknown variable ${{{name}}} (have: {})",
                        self.vars.keys().cloned().collect::<Vec<_>>().join(", ")
                    ));
                }
                None => out.push_str(&rest[i..i + end + 1]),
            }
            rest = &rest[i + end + 1..];
        }
        out.push_str(rest);
        Ok(out)
    }

    fn dir(&self, step: &Step) -> Result<PathBuf, String> {
        Ok(PathBuf::from(match &step.in_ {
            Some(d) => self.expand(d)?,
            None => self.var("repo"),
        }))
    }

    fn exec(
        &self,
        dir: &Path,
        script: &str,
        stdin: Option<&str>,
        env: &BTreeMap<String, String>,
    ) -> Result<Output, String> {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c").arg(script).current_dir(dir).env_clear();
        for (k, v) in self.env.iter().chain(env) {
            // An empty value unsets it, e.g. CLOVE_NO_SERVICE for one step.
            if v.is_empty() {
                cmd.env_remove(k);
            } else {
                cmd.env(k, v);
            }
        }
        cmd.stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("spawn sh in {}: {e}", dir.display()))?;
        if let Some(input) = stdin {
            let mut i = child.stdin.take().unwrap();
            let input = input.to_string();
            std::thread::spawn(move || i.write_all(input.as_bytes()));
        }
        let pipe = |r: Option<Box<dyn Read + Send>>| {
            std::thread::spawn(move || {
                let mut s = Vec::new();
                if let Some(mut r) = r {
                    let _ = r.read_to_end(&mut s);
                }
                String::from_utf8_lossy(&s).to_string()
            })
        };
        let out = pipe(child.stdout.take().map(|r| Box::new(r) as _));
        let err = pipe(child.stderr.take().map(|r| Box::new(r) as _));
        let start = Instant::now();
        let status = loop {
            if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
                break Some(st);
            }
            if start.elapsed() > STEP_TIMEOUT {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let o = Output {
            code: status.and_then(|s| s.code()),
            stdout: out.join().unwrap_or_default(),
            stderr: err.join().unwrap_or_default(),
        };
        if status.is_none() {
            return Err(format!(
                "timed out after {STEP_TIMEOUT:?}: {script}\nstdout:\n{}\nstderr:\n{}",
                o.stdout, o.stderr
            ));
        }
        Ok(o)
    }

    fn step(&mut self, step: &Step) -> Result<(), String> {
        let started = Instant::now();
        if let Some(wf) = &step.write {
            let path = self.dir(step)?.join(self.expand(&wf.path)?);
            write_file(&path, &self.expand(&wf.content)?)?;
            let _ = writeln!(self.log, "  ok   write {}", path.display());
            return Ok(());
        }
        if let Some(cmd) = &step.spawn {
            let name = step.as_.clone().ok_or("spawn needs `as: <name>`")?;
            let dir = self.dir(step)?;
            // Left to init (sh exits right away), which reaps it once clove
            // stops it; a child of ours would linger as a zombie and still count.
            let script = format!("{} </dev/null >/dev/null 2>&1 & echo $!", self.expand(cmd)?);
            let o = self.exec(&dir, &script, None, &BTreeMap::new())?;
            let pid = o.stdout.trim().to_string();
            if o.code != Some(0) || pid.parse::<u32>().is_err() {
                return Err(format!("spawn {cmd}: {}{}", o.stdout, o.stderr));
            }
            self.vars.insert(format!("{name}_pid"), pid.clone());
            self.spawned.insert(name.clone(), pid);
            let _ = writeln!(self.log, "  ok   spawn {name}: {cmd} (in {})", dir.display());
            return Ok(());
        }
        if let Some(name) = &step.kill {
            let pid = self
                .spawned
                .remove(name)
                .ok_or_else(|| format!("nothing spawned as {name}"))?;
            kill(&pid);
            let _ = writeln!(self.log, "  ok   kill {name}");
            return Ok(());
        }
        let script = self.expand(step_cmd(step).ok_or("a step needs run, sh, write, spawn or kill")?)?;
        let dir = self.dir(step)?;
        let stdin = step.stdin.as_deref().map(|s| self.expand(s)).transpose()?;
        let env = step
            .env
            .iter()
            .map(|(k, v)| Ok((k.clone(), self.expand(v)?)))
            .collect::<Result<BTreeMap<_, _>, String>>()?;
        let deadline = Instant::now() + Duration::from_secs_f64(step.retry.unwrap_or(0.0));
        let (o, verdict) = loop {
            let o = self.exec(&dir, &script, stdin.as_deref(), &env)?;
            let verdict = self.check(step, &dir, &o);
            if verdict.is_ok() || Instant::now() >= deadline {
                break (o, verdict);
            }
            std::thread::sleep(Duration::from_millis(250));
        };
        let took = started.elapsed().as_secs_f64();
        if let Err(why) = verdict {
            let _ = writeln!(self.log, "  FAIL {script}");
            return Err(format!(
                "  command: {script}\n  in:      {}\n  exit:    {}\n\n{why}\n\n--- stdout ---\n{}\n--- stderr ---\n{}",
                dir.display(),
                o.code.map_or("signal".into(), |c| c.to_string()),
                clip(&o.stdout),
                clip(&o.stderr)
            ));
        }
        let _ = writeln!(self.log, "  ok   {script} ({took:.1}s)");
        let json = || serde_json::from_str::<Value>(&o.stdout);
        for (var, from) in &step.capture {
            let v = if from == "$stdout" {
                o.stdout.trim().to_string()
            } else {
                let j = json().map_err(|e| format!("capture {var}: stdout is not JSON: {e}"))?;
                match pick(&j, from) {
                    Some(Value::String(s)) => s.clone(),
                    Some(v) => v.to_string(),
                    None => return Err(format!("capture {var}: no `{from}` in\n{}", clip(&o.stdout))),
                }
            };
            self.vars.insert(var.clone(), v);
        }
        Ok(())
    }

    fn check(&self, step: &Step, dir: &Path, o: &Output) -> Result<(), String> {
        let e = &step.expect;
        let want = e.exit.unwrap_or(0);
        if o.code != Some(want) {
            return Err(format!("expected exit {want}, got {:?}", o.code));
        }
        for s in &e.stdout {
            let s = self.expand(s)?;
            if !o.stdout.contains(&s) {
                return Err(format!("stdout lacks {s:?}"));
            }
        }
        for s in &e.not_stdout {
            let s = self.expand(s)?;
            if o.stdout.contains(&s) {
                return Err(format!("stdout has {s:?}, expected it not to"));
            }
        }
        for s in &e.stderr {
            let s = self.expand(s)?;
            if !o.stderr.contains(&s) {
                return Err(format!("stderr lacks {s:?}"));
            }
        }
        if e.json.is_some() || e.not_json.is_some() {
            let actual: Value =
                serde_json::from_str(&o.stdout).map_err(|err| format!("stdout is not JSON: {err}"))?;
            if let Some(want) = &e.json {
                matches(&self.expand_json(want)?, &actual, "$").map_err(|m| {
                    format!(
                        "JSON mismatch {m}\n\nexpected (subset):\n{}",
                        serde_json::to_string_pretty(want).unwrap()
                    )
                })?;
            }
            if let Some(no) = &e.not_json
                && matches(&self.expand_json(no)?, &actual, "$").is_ok()
            {
                return Err(format!(
                    "JSON matches what it shouldn't:\n{}",
                    serde_json::to_string_pretty(no).unwrap()
                ));
            }
        }
        let at = |p: &String| -> Result<PathBuf, String> { Ok(dir.join(self.expand(p)?)) };
        for p in &e.exist {
            let p = at(p)?;
            if std::fs::symlink_metadata(&p).is_err() {
                return Err(format!("expected {} to exist", p.display()));
            }
        }
        for p in &e.absent {
            let p = at(p)?;
            if std::fs::symlink_metadata(&p).is_ok() {
                return Err(format!("expected {} to be absent", p.display()));
            }
        }
        for (p, text) in &e.contains {
            let p = at(p)?;
            let text = self.expand(text)?;
            let got = std::fs::read_to_string(&p).map_err(|err| format!("read {}: {err}", p.display()))?;
            if !got.contains(&text) {
                return Err(format!(
                    "{} lacks {text:?}; it holds:\n{}",
                    p.display(),
                    clip(&got)
                ));
            }
        }
        Ok(())
    }

    fn expand_json(&self, v: &Value) -> Result<Value, String> {
        Ok(match v {
            Value::String(s) => Value::String(self.expand(s)?),
            Value::Array(a) => Value::Array(a.iter().map(|x| self.expand_json(x)).collect::<Result<_, _>>()?),
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, x)| Ok((k.clone(), self.expand_json(x)?)))
                    .collect::<Result<_, String>>()?,
            ),
            v => v.clone(),
        })
    }

    /// Stops what the scenario started, then unmounts everything under its
    /// temp dir so a failed run leaves no volume attached.
    fn teardown(&mut self) -> Result<(), String> {
        for pid in std::mem::take(&mut self.spawned).values() {
            kill(pid);
        }
        let repo = PathBuf::from(self.var("repo"));
        if repo.join(".git").exists() {
            let _ = self.exec(&repo, "clove unmount --force --json", None, &BTreeMap::new());
        }
        unmount_under(&self.root);
        let left = mounts_under(&self.root);
        if !left.is_empty() {
            return Err(format!("still mounted: {left:?}"));
        }
        Ok(())
    }
}

fn kill(pid: &str) {
    let _ = Command::new("kill")
        .args(["-9", pid])
        .stderr(Stdio::null())
        .status();
}

fn write_file(path: &Path, content: &str) -> Result<(), String> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, content).map_err(|e| format!("write {}: {e}", path.display()))
}

fn clip(s: &str) -> String {
    const MAX: usize = 6000;
    if s.len() <= MAX {
        return s.to_string();
    }
    let mut cut = MAX;
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}\n... ({} more bytes)", &s[..cut], s.len() - cut)
}

/// `a.0.b` into objects and arrays.
fn pick<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(v, |v, k| match v {
        Value::Array(a) => a.get(k.parse::<usize>().ok()?),
        Value::Object(o) => o.get(k),
        _ => None,
    })
}

/// Subset match: objects need only the keys given, a list needs each
/// expected item somewhere in it (`[]` means empty), "~text" is a substring,
/// "*" anything but null. Errs with where and what differs.
fn matches(want: &Value, got: &Value, at: &str) -> Result<(), String> {
    let short = |v: &Value| clip(&serde_json::to_string(v).unwrap());
    match (want, got) {
        (Value::String(w), _) if w == "*" => match got {
            Value::Null => Err(format!("at {at}: expected a value, got null")),
            _ => Ok(()),
        },
        (Value::String(w), Value::String(g)) if w.starts_with('~') => {
            if g.contains(&w[1..]) {
                Ok(())
            } else {
                Err(format!(
                    "at {at}: expected text containing {:?}, got {g:?}",
                    &w[1..]
                ))
            }
        }
        (Value::Object(w), Value::Object(g)) => {
            for (k, wv) in w {
                let gv = g.get(k).unwrap_or(&Value::Null);
                if !g.contains_key(k) && !wv.is_null() {
                    return Err(format!("at {at}: no key {k:?} in {}", short(got)));
                }
                matches(wv, gv, &format!("{at}.{k}"))?;
            }
            Ok(())
        }
        (Value::Array(w), Value::Array(g)) => {
            if w.is_empty() && !g.is_empty() {
                return Err(format!("at {at}: expected [], got {}", short(got)));
            }
            for (i, wv) in w.iter().enumerate() {
                if !g
                    .iter()
                    .enumerate()
                    .any(|(j, gv)| matches(wv, gv, &format!("{at}[{j}]")).is_ok())
                {
                    // Name the closest miss when there is only one candidate.
                    let detail = match g.as_slice() {
                        [only] => matches(wv, only, &format!("{at}[0]")).err().unwrap_or_default(),
                        _ => format!("none of the {} items matches", g.len()),
                    };
                    return Err(format!("at {at}: expected item {i} {} ({detail})", short(wv)));
                }
            }
            Ok(())
        }
        (Value::Number(w), Value::Number(g)) if w.as_f64() == g.as_f64() => Ok(()),
        // A captured number comes back as text: "${pid}".
        (Value::String(w), Value::Number(g)) if *w == g.to_string() => Ok(()),
        _ if want == got => Ok(()),
        _ => Err(format!("at {at}: expected {}, got {}", short(want), short(got))),
    }
}

fn mounts_under(root: &Path) -> Vec<String> {
    let root = root.to_string_lossy().to_string();
    let text = if cfg!(target_os = "linux") {
        std::fs::read_to_string("/proc/self/mounts").unwrap_or_default()
    } else {
        Command::new("mount")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default()
    };
    text.lines()
        .filter_map(|l| {
            let point = if cfg!(target_os = "linux") {
                l.split_whitespace().nth(1)?.replace("\\040", " ")
            } else {
                l.split_once(" on ")?.1.split_once(" (")?.0.to_string()
            };
            point.starts_with(&root).then_some(point)
        })
        .collect()
}

fn unmount_under(root: &Path) {
    let quiet = |cmd: &mut Command| {
        let _ = cmd.stdout(Stdio::null()).stderr(Stdio::null()).status();
    };
    for point in mounts_under(root).iter().rev() {
        if cfg!(target_os = "linux") {
            quiet(Command::new("umount").arg(point));
            quiet(Command::new("sudo").args(["-n", "umount", "-l", point]));
        } else {
            quiet(Command::new("diskutil").args(["unmount", "force", point]));
        }
    }
    if cfg!(target_os = "linux") {
        // Loop devices outlive a lazy unmount; free the ones on our images.
        let out = Command::new("losetup")
            .args(["-n", "-O", "NAME,BACK-FILE"])
            .output();
        let root = root.to_string_lossy().to_string();
        for line in out
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default()
            .lines()
        {
            if let Some((dev, file)) = line.trim().split_once(' ')
                && file.trim().starts_with(&root)
            {
                quiet(Command::new("sudo").args(["-n", "losetup", "-d", dev]));
            }
        }
    } else {
        // Detach images whose volume is already unmounted.
        let out = Command::new("hdiutil").arg("info").output();
        let text = out
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default();
        let root = root.to_string_lossy().to_string();
        let mut ours = false;
        for line in text.lines() {
            if let Some(p) = line.strip_prefix("image-path") {
                ours = p.trim_start_matches([' ', ':']).starts_with(&root);
            } else if ours
                && let Some(dev) = line
                    .split_whitespace()
                    .next()
                    .filter(|d| d.starts_with("/dev/disk"))
            {
                quiet(Command::new("hdiutil").args(["detach", "-force", dev]));
                ours = false;
            }
        }
    }
}
