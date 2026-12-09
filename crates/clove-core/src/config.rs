//! Configuration: `.clove.toml` in the repo (shared with the team) layered over
//! `~/.config/clove/config.toml` (personal defaults). Steps come from the repo
//! file, or are detected from the files in the repo when it lists none.

use crate::detect;
use crate::util::{expand, home};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const REPO_FILE: &str = ".clove.toml";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FileConfig {
    /// Where trove keeps its state (records, logs). Read from the personal
    /// config file only. Default: `~/.trove`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_dir: Option<String>,
    /// Ref new clones branch from, e.g. `origin/main`. Default: the remote's HEAD.
    pub base: Option<String>,
    /// Where clone volumes mount. `{repo}`, `{repo_parent}` and `~` expand.
    pub clone_root: Option<String>,
    /// What clones copy: `checkout`, the main checkout as it is (macOS), or
    /// `image`, a separate golden disk image.
    pub golden: Option<Golden>,
    /// Maximum size of each image. Sparse, so only used blocks cost disk.
    pub image_size: Option<String>,
    /// Fetch the base ref before creating a clone.
    pub fetch: Option<bool>,
    /// Skip that fetch when the repo was fetched less than this many seconds ago.
    pub fetch_interval: Option<u64>,
    /// Keep one clone mounted ahead of time so `new` skips the mount (macOS).
    pub spare: Option<bool>,
    /// Detect steps from repo files when none are configured.
    pub detect: Option<bool>,
    /// Wrap step commands in an environment: auto, direnv, mise or none.
    pub exec: Option<Exec>,
    /// Extra environment for every step and `clove run`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Files that exist only in your checkout (`.env`, `*.local`), copied into the
    /// golden image before warming and into every new clone. Git pathspecs; globs
    /// allowed. Unset: env-like files git ignores are detected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copy: Option<Vec<String>>,
    /// When the golden image counts as stale, and whether clove refreshes it on its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh: Option<RefreshFile>,
    /// Whether the service removes merged clones on its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prune: Option<PruneFile>,
    /// How long removed clones stay in the trash.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trash: Option<TrashFile>,
    /// How `clove update` brings a clone up to the base.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update: Option<UpdateFile>,
    /// Whether a newer clove refreshes the agent setup `clove agents install` wrote.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agents: Option<AgentsFile>,
    /// How many nested projects' dependency installs detection warms, per Install group.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nested_installs: Option<u32>,
    /// Replaces the detected steps.
    #[serde(rename = "step", skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Step>,
    /// Appended after the detected or configured steps; one named like an
    /// earlier step replaces it, in its place.
    #[serde(rename = "add_step", skip_serializing_if = "Vec::is_empty")]
    pub add_steps: Vec<Step>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RefreshFile {
    /// Refresh in the background when a `clove new` finds the golden image stale.
    pub auto: Option<bool>,
    /// Stale after this long, e.g. "12h", "2d".
    pub max_age: Option<String>,
    /// Stale when the base has moved this many commits past the golden commit.
    pub max_behind: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PruneFile {
    /// The service removes clones whose PR merged, once they are clean and idle.
    pub auto: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TrashFile {
    /// Removed clones stay restorable this long, e.g. "1d"; "0" deletes at once.
    pub keep: Option<String>,
    /// Free space the trash gives way to keep, e.g. "50G" or "10%"; "0" never.
    pub min_free: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UpdateFile {
    /// rebase (default) or merge.
    pub strategy: Option<crate::update::Strategy>,
    /// Command offered to resolve conflicts, run in the clone with a prompt
    /// as its last argument; "off" turns the offer off.
    pub resolver: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentsFile {
    /// Read from `~/.config/clove/config.toml` only: it applies to the machine.
    pub auto_update: Option<bool>,
}

/// How a setting is edited, validated and stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Kind {
    Text,
    Bool,
    /// Whole seconds in the file; accepts "90", "5m", "2h".
    Seconds,
    /// A string like "24h" in the file, checked with [`parse_duration`].
    Duration,
    Int,
    /// "300G" style, binary units K/M/G/T.
    Size,
    /// A size ("50G"), a share of the disk ("10%"), or "0"; see [`parse_min_free`].
    MinFree,
    Choice {
        options: &'static [&'static str],
    },
    /// Comma separated in the UIs, a TOML array in the file.
    List,
    /// `NAME=value, ...` in the UIs, a TOML table in the file.
    Map,
}

/// The value shown when no layer sets a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultValue {
    Value(&'static str),
    /// Depends on the repo: read from the resolved [`Config`] at the same key.
    Resolved,
}

/// One setting of [`FileConfig`]. CLI, TUI and app render and edit settings
/// from [`FIELDS`] alone, so a new key needs only its field and a descriptor.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Field {
    /// TOML key, dotted inside tables: `refresh.max_age`.
    pub key: &'static str,
    pub label: &'static str,
    /// Groups settings on screen, in order of first appearance.
    pub section: &'static str,
    pub kind: Kind,
    pub help: &'static str,
    pub default: DefaultValue,
}

const fn field(
    key: &'static str,
    label: &'static str,
    section: &'static str,
    kind: Kind,
    default: DefaultValue,
    help: &'static str,
) -> Field {
    Field {
        key,
        label,
        section,
        kind,
        help,
        default,
    }
}

use DefaultValue::{Resolved, Value as Is};

/// Every [`FileConfig`] key except [`FILE_ONLY`]; a test keeps them in sync.
pub const FIELDS: &[Field] = &[
    field(
        "base",
        "base",
        "clones",
        Kind::Text,
        Resolved,
        "ref new clones branch from, e.g. origin/main",
    ),
    field(
        "clone_root",
        "live in",
        "clones",
        Kind::Text,
        Resolved,
        "where clones mount; {repo}, {repo_parent} and ~ expand",
    ),
    field(
        "golden",
        "golden",
        "clones",
        Kind::Choice {
            options: &["checkout", "image"],
        },
        Resolved,
        "what clones copy: the main checkout itself (macOS), or a separate golden disk image",
    ),
    field(
        "image_size",
        "image size",
        "clones",
        Kind::Size,
        Is("300G"),
        "maximum size of each image; sparse, only used blocks cost disk",
    ),
    field(
        "fetch",
        "fetch",
        "clones",
        Kind::Bool,
        Is("true"),
        "fetch the base ref before creating a clone",
    ),
    field(
        "fetch_interval",
        "fetch at most",
        "clones",
        Kind::Seconds,
        Is("5m"),
        "skip that fetch when the last one is this recent, e.g. 5m",
    ),
    field(
        "spare",
        "spare clone",
        "clones",
        Kind::Bool,
        Is("true"),
        "keep one clone mounted ahead of time so new skips the mount (macOS)",
    ),
    field(
        "exec",
        "environment",
        "clones",
        Kind::Choice {
            options: &["auto", "direnv", "mise", "none"],
        },
        Is("auto"),
        "wrap step commands in direnv or mise; auto picks from the repo",
    ),
    field(
        "env",
        "env",
        "clones",
        Kind::Map,
        Is(""),
        "extra environment for every step and clove run: NAME=value, ...",
    ),
    field(
        "copy",
        "local files",
        "clones",
        Kind::List,
        Is("detected"),
        "files only your checkout has, copied into clones; comma separated pathspecs",
    ),
    field(
        "detect",
        "detect steps",
        "steps",
        Kind::Bool,
        Is("true"),
        "detect steps from repo files when none are configured",
    ),
    field(
        "nested_installs",
        "nested installs",
        "steps",
        Kind::Int,
        Is("25"),
        "nested projects with their own lockfile whose installs are warmed, per kind (js, python, go, ...); a kind above it gets none, and init, config, status and doctor name them; 0 turns them off",
    ),
    field(
        "refresh.auto",
        "auto refresh",
        "freshness",
        Kind::Bool,
        Is("true"),
        "refresh in the background when a new clone finds the image stale",
    ),
    field(
        "refresh.max_age",
        "max age",
        "freshness",
        Kind::Duration,
        Is("24h"),
        "stale after this long, e.g. 12h, 2d",
    ),
    field(
        "refresh.max_behind",
        "max behind",
        "freshness",
        Kind::Int,
        Is("100"),
        "stale when the base is this many commits past the golden commit",
    ),
    field(
        "prune.auto",
        "auto prune",
        "cleanup",
        Kind::Bool,
        Is("false"),
        "the service removes clones whose PR merged, once clean and idle for an hour; clove log lists them",
    ),
    field(
        "trash.keep",
        "keep in trash",
        "cleanup",
        Kind::Duration,
        Is("1d"),
        "removed clones stay in the trash this long, restorable with clove restore; 0 deletes them at once",
    ),
    field(
        "trash.min_free",
        "keep free",
        "cleanup",
        Kind::MinFree,
        Is("10%, up to 50G"),
        "below this much free disk the oldest trash goes early: a size (50G) or a share (10%); 0 never",
    ),
    field(
        "update.strategy",
        "update by",
        "clones",
        Kind::Choice {
            options: &["rebase", "merge"],
        },
        Is("rebase"),
        "how clove update brings a clone's branch onto the latest base",
    ),
    field(
        "update.resolver",
        "resolve with",
        "clones",
        Kind::Text,
        Is("claude"),
        "offered when an update stops on conflicts: run in the clone with a prompt; e.g. claude --model opus, codex; off turns it off",
    ),
    field(
        "agents.auto_update",
        "update agents",
        "agents",
        Kind::Bool,
        Is("true"),
        "after a clove upgrade, refresh the agent setup clove agents install wrote; read from ~/.config/clove/config.toml only",
    ),
];

/// [`FileConfig`] keys edited in the file only (lists of tables).
pub const FILE_ONLY: &[&str] = &["step", "add_step", "state_dir"];

/// One key of a `[[step]]` or `[[add_step]]` table.
#[derive(Debug, Clone, Copy)]
pub struct StepField {
    pub key: &'static str,
    pub kind: Kind,
    pub default: &'static str,
    pub help: &'static str,
}

/// Every [`Step`] key; a test keeps them in sync.
pub const STEP_FIELDS: &[StepField] = &[
    StepField {
        key: "name",
        kind: Kind::Text,
        default: "required",
        help: "names the step in output, stats and `clove doctor`",
    },
    StepField {
        key: "warm",
        kind: Kind::Text,
        default: "none",
        help: "command run in the golden image on init and refresh; may be slow",
    },
    StepField {
        key: "setup",
        kind: Kind::Text,
        default: "none",
        help: "command run in each new clone when a watch path changed; should be incremental",
    },
    StepField {
        key: "teardown",
        kind: Kind::Text,
        default: "none",
        help: "command run in a clone before it is removed, last step first; a failure warns unless `clove rm --strict-teardown`",
    },
    StepField {
        key: "watch",
        kind: Kind::List,
        default: "empty",
        help: "pathspecs compared between the golden commit and the clone's HEAD; empty means setup always runs",
    },
    StepField {
        key: "wrap",
        kind: Kind::Bool,
        default: "true",
        help: "run inside the exec environment (direnv/mise); off for steps that set it up",
    },
    StepField {
        key: "env",
        kind: Kind::Map,
        default: "empty",
        help: "extra environment for this step only",
    },
    StepField {
        key: "tool",
        kind: Kind::Text,
        default: "inferred",
        help: "the toolchain it runs (pnpm, uv, ...): `clove doctor` checks its binary and its hooks apply",
    },
];

/// Resolved freshness policy.
#[derive(Debug, Clone, Serialize)]
pub struct RefreshPolicy {
    pub auto: bool,
    pub max_age_secs: u64,
    pub max_behind: u32,
}

/// Resolved cleanup policy.
#[derive(Debug, Clone, Default, Serialize)]
pub struct PrunePolicy {
    pub auto: bool,
}

/// Resolved trash policy.
#[derive(Debug, Clone, Default, Serialize)]
pub struct TrashPolicy {
    /// 0: removals delete at once.
    pub keep_secs: u64,
    /// None: 10% of the disk, up to 50 GiB.
    pub min_free: Option<MinFree>,
}

/// `trash.min_free`: free space the trash gives way to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MinFree {
    Bytes(u64),
    Percent(u8),
}

/// Parses `trash.min_free`: "50G", "512M", "50GiB", "10%" or "0".
pub fn parse_min_free(s: &str) -> Result<MinFree> {
    let s = s.trim();
    let bad = || anyhow::anyhow!("bad free space {s:?}: use a size like 50G, a share like 10%, or 0");
    if let Some(p) = s.strip_suffix('%') {
        let n: u8 = p.trim().parse().map_err(|_| bad())?;
        if n > 100 {
            anyhow::bail!("bad free space {s:?}: a share is at most 100%");
        }
        return Ok(MinFree::Percent(n));
    }
    let split = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let n: u64 = num.parse().map_err(|_| bad())?;
    let unit = unit.trim().trim_end_matches(['B', 'b']).trim_end_matches('i');
    let shift = match unit.to_ascii_uppercase().as_str() {
        "" if n == 0 => 0,
        "K" => 10,
        "M" => 20,
        "G" => 30,
        "T" => 40,
        _ => return Err(bad()),
    };
    n.checked_mul(1 << shift).map(MinFree::Bytes).ok_or_else(bad)
}

impl MinFree {
    /// As stored: "50G", "10%", "0".
    pub fn show(self) -> String {
        match self {
            MinFree::Percent(p) => format!("{p}%"),
            MinFree::Bytes(0) => "0".into(),
            MinFree::Bytes(b) => {
                let (n, u) = [(40, "T"), (30, "G"), (20, "M"), (10, "K")]
                    .into_iter()
                    .find(|(sh, _)| b % (1 << sh) == 0)
                    .map(|(sh, u)| (b >> sh, u))
                    .unwrap_or((b, ""));
                format!("{n}{u}")
            }
        }
    }
}

/// Resolved `clove update` policy.
#[derive(Debug, Clone, Default, Serialize)]
pub struct UpdatePolicy {
    pub strategy: crate::update::Strategy,
    /// None when off.
    pub resolver: Option<String>,
}

/// Parses "90", "30m", "12h", "2d" into seconds.
pub fn parse_duration(s: &str) -> Result<u64> {
    let s = s.trim();
    let (num, mult) = match s.char_indices().last() {
        Some((i, 's')) => (&s[..i], 1),
        Some((i, 'm')) => (&s[..i], 60),
        Some((i, 'h')) => (&s[..i], 3600),
        Some((i, 'd')) => (&s[..i], 86_400),
        _ => (s, 1),
    };
    let n: u64 = num
        .trim()
        .parse()
        .with_context(|| format!("bad duration {s:?} (use 30m, 12h, 2d)"))?;
    Ok(n * mult)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Golden {
    /// The main checkout is the golden worktree; clones are `clonefile` copies of it.
    Checkout,
    /// A golden disk image (btrfs pool on Linux), built and refreshed apart.
    Image,
}

impl Golden {
    /// The main checkout on macOS, where folders clone in one syscall; an image elsewhere.
    pub fn platform_default() -> Self {
        if cfg!(target_os = "macos") {
            Self::Checkout
        } else {
            Self::Image
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Exec {
    #[default]
    Auto,
    Direnv,
    Mise,
    None,
}

/// One unit of environment preparation.
///
/// `warm` runs in the golden image on `init` and `refresh`, where it is allowed
/// to be slow. `setup` runs in each new clone and should be incremental; it is
/// skipped when none of the `watch` paths differ between the golden commit and
/// the clone's HEAD. `teardown` runs in a clone before it is removed, last
/// step first.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Step {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warm: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub setup: Option<String>,
    /// Runs in a clone before it is removed (`rm`, prune, cleanup), e.g.
    /// `docker compose -p clove-$CLOVE_CLONE down -v`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub teardown: Option<String>,
    /// Pathspecs; empty means setup always runs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub watch: Vec<String>,
    /// Run inside the `exec` environment (direnv/mise). Off for steps that set it up.
    #[serde(skip_serializing_if = "is_true")]
    pub wrap: bool,
    /// Extra environment for this step only.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// The toolchain it runs (`pnpm`, `uv`, ...; see [`crate::toolchains`]):
    /// `clove doctor` checks its binary and its hooks apply. Detection sets it;
    /// unset in a config, it is inferred once on load.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
}

impl Default for Step {
    fn default() -> Self {
        Self {
            name: String::new(),
            warm: None,
            setup: None,
            teardown: None,
            watch: vec![],
            wrap: true,
            env: BTreeMap::new(),
            tool: None,
        }
    }
}

/// Where a resolved step comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StepOrigin {
    /// Detected from the repo's files.
    Detected,
    /// A `[[step]]`.
    Configured,
    /// An `[[add_step]]` with a new name.
    Added,
    /// An `[[add_step]]` named like an earlier step (detected, configured or
    /// added by a lower layer): it took that step's place.
    Overrides,
}

impl StepOrigin {
    pub fn label(self) -> &'static str {
        match self {
            Self::Detected => "detected",
            Self::Configured => "configured",
            Self::Added => "added",
            Self::Overrides => "overrides",
        }
    }
}

/// `base` (detected or `[[step]]`s) plus every layer's `[[add_step]]`s, in
/// layer order. One named like a step already there replaces it in place, so
/// a detected step keeps its turn with the repo's own command.
fn merge_steps(base: Vec<Step>, detected: bool, layers: &[FileConfig]) -> (Vec<Step>, Vec<StepOrigin>) {
    let first = if detected {
        StepOrigin::Detected
    } else {
        StepOrigin::Configured
    };
    let mut origins = vec![first; base.len()];
    let mut steps = base;
    for s in layers.iter().flat_map(|l| &l.add_steps) {
        match steps.iter().position(|x| x.name == s.name) {
            Some(i) => {
                steps[i] = s.clone();
                origins[i] = StepOrigin::Overrides;
            }
            None => {
                steps.push(s.clone());
                origins.push(StepOrigin::Added);
            }
        }
    }
    (steps, origins)
}

/// An added step that runs a detected step's tool in that step's directory,
/// under another name, so both run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StepOverlap {
    pub step: String,
    pub detected: String,
    pub dir: String,
}

impl StepOverlap {
    pub fn message(&self) -> String {
        format!(
            "{} runs in {} like the detected {}, so both run: name it {} to replace it, or remove it",
            self.step, self.dir, self.detected, self.detected
        )
    }
}

/// The dir a step's commands `cd` into first ("" for none).
fn step_dir(s: &Step) -> Option<String> {
    let cmd = s.warm.as_deref().or(s.setup.as_deref())?;
    let (dir, _) = cmd.strip_prefix("cd ")?.split_once(" && ")?;
    Some(
        dir.trim()
            .trim_matches(|c| c == '\'' || c == '"')
            .trim_end_matches('/')
            .to_string(),
    )
}

/// Added steps whose command `cd`s into a detected step's directory and runs
/// its tool there. A build step in that dir is flagged too: the message says
/// how to replace, not that it must.
fn overlaps(steps: &[Step], origins: &[StepOrigin]) -> Vec<StepOverlap> {
    let mut out = vec![];
    for (s, o) in steps.iter().zip(origins) {
        if *o != StepOrigin::Added {
            continue;
        }
        let Some(dir) = step_dir(s) else { continue };
        let runs = |bin: &str| {
            [&s.warm, &s.setup]
                .into_iter()
                .flatten()
                .any(|c| c.split_whitespace().any(|w| w == bin))
        };
        for (d, od) in steps.iter().zip(origins) {
            let bin = d.tool.as_deref().and_then(crate::toolchains::get).map(|t| t.bin);
            if *od == StepOrigin::Detected
                && step_dir(d).as_deref() == Some(dir.as_str())
                && bin.is_some_and(runs)
            {
                out.push(StepOverlap {
                    step: s.name.clone(),
                    detected: d.name.clone(),
                    dir: dir.clone(),
                });
            }
        }
    }
    out
}

fn best_effort(s: &Step, origin: StepOrigin) -> bool {
    origin == StepOrigin::Detected && step_dir(s).is_some_and(|d| !d.is_empty())
}

fn is_true(b: &bool) -> bool {
    *b
}

/// Fully resolved configuration for one repository.
#[derive(Debug, Clone, Serialize)]
pub struct Config {
    pub base: String,
    pub clone_root: PathBuf,
    pub golden: Golden,
    pub image_size: String,
    pub fetch: bool,
    pub fetch_interval: u64,
    pub spare: bool,
    pub exec: Exec,
    pub env: BTreeMap<String, String>,
    pub steps: Vec<Step>,
    /// Where each of `steps` comes from, in the same order.
    pub step_origins: Vec<StepOrigin>,
    /// Added steps that look like a detected one under another name: both run.
    pub step_overlaps: Vec<StepOverlap>,
    pub steps_detected: bool,
    /// Nested projects detection installs at most.
    pub nested_installs: usize,
    /// What detection warms and leaves out; empty when steps are configured.
    pub nested: detect::NestedPlan,
    /// Explicit copy pathspecs, or None to detect env-like ignored files.
    pub copy: Option<Vec<String>>,
    pub refresh: RefreshPolicy,
    pub prune: PrunePolicy,
    pub trash: TrashPolicy,
    pub update: UpdatePolicy,
    pub sources: Vec<PathBuf>,
}

pub fn user_config_path() -> PathBuf {
    std::env::var_os("CLOVE_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let base = std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home().join(".config"));
            base.join("trove/config.toml")
        })
}

/// The config files for a repo, lowest precedence first, labelled for display:
/// personal defaults, the repo's shared file, personal overrides for this repo.
pub fn layer_paths(repo_root: &Path, repo_name: &str) -> [(&'static str, PathBuf); 3] {
    let user_path = user_config_path();
    let personal = user_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("repos")
        .join(format!("{repo_name}.toml"));
    [
        ("all repos", user_path),
        ("team", repo_root.join(REPO_FILE)),
        ("you, this repo", personal),
    ]
}

/// Starting point for a new config file: every key optional and commented out.
pub const TEMPLATE: &str = "\
# clove settings. Every key is optional; later layers win:
# ~/.config/clove/config.toml < .clove.toml (team) < ~/.config/clove/repos/<repo>.toml (you)
# https://github.com/pierre-borckmans/clove#configure

# base = \"origin/main\"
# copy = [\".env\", \"apps/*/.env.local\"]

# [refresh]
# max_age = \"24h\"
# max_behind = 100

# [prune]
# auto = true   # the service removes merged, clean, idle clones; `clove log` lists them

# [trash]
# keep = \"1d\"   # removed clones stay restorable (`clove restore`) this long; \"0\" deletes at once
# min_free = \"10%\"   # below this free space the oldest trash goes early (default 10%, up to 50G); \"0\" never

# [[add_step]]
# name = \"build-deps\"
# warm = \"pnpm run build-deps\"
# setup = \"pnpm run build-deps\"
# watch = [\"packages/shared\", \"pnpm-lock.yaml\"]

# [[add_step]]
# name = \"services\"
# setup = \"docker compose -p clove-$CLOVE_CLONE up -d\"
# teardown = \"docker compose -p clove-$CLOVE_CLONE down -v\"   # before the clone is removed
";

/// Creates a missing config file from [`TEMPLATE`] so an editor opens on
/// something useful. Leaves an existing file alone.
pub fn ensure_file(path: &Path) -> Result<()> {
    if path.exists() {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, TEMPLATE).with_context(|| format!("write {}", path.display()))
}

pub(crate) fn read(path: &Path) -> Result<Option<FileConfig>> {
    match std::fs::read_to_string(path) {
        Ok(s) => Ok(Some(
            toml::from_str(&s).with_context(|| format!("parse {}", path.display()))?,
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
    }
}

impl Config {
    pub fn load(repo_root: &Path, repo_name: &str, default_base: impl FnOnce() -> String) -> Result<Self> {
        let mut sources = vec![];
        // Lowest to highest precedence: personal defaults, the repo's shared
        // file, then personal overrides for this repo.
        let mut layers = vec![];
        for (_, path) in layer_paths(repo_root, repo_name) {
            if let Some(f) = read(&path)? {
                sources.push(path);
                layers.push(f);
            }
        }
        fn pick<T: Clone>(layers: &[FileConfig], f: impl Fn(&FileConfig) -> Option<T>) -> Option<T> {
            layers.iter().rev().find_map(f)
        }

        let parent = repo_root
            .parent()
            .unwrap_or(repo_root)
            .to_string_lossy()
            .to_string();
        let root_tpl = std::env::var("CLOVE_CLONE_ROOT")
            .ok()
            .or_else(|| pick(&layers, |l| l.clone_root.clone()))
            .unwrap_or_else(|| "{repo_parent}/{repo}.clove".into());
        let clone_root = expand(&root_tpl, &[("repo", repo_name), ("repo_parent", &parent)]);

        let mut env = BTreeMap::new();
        for l in &layers {
            env.extend(l.env.clone());
        }

        let detect_on = pick(&layers, |l| l.detect).unwrap_or(true);
        let nested_installs =
            pick(&layers, |l| l.nested_installs).map_or(detect::DEFAULT_NESTED_INSTALLS, |n| n as usize);
        let configured = layers.iter().rev().find(|l| !l.steps.is_empty());
        let (steps, steps_detected, nested) = match configured {
            Some(l) => (l.steps.clone(), false, Default::default()),
            None if detect_on => {
                let d = detect::detect(repo_root, nested_installs);
                (d.steps, true, d.plan)
            }
            None => (vec![], false, Default::default()),
        };
        let (mut steps, step_origins) = merge_steps(steps, steps_detected, &layers);
        let step_overlaps = overlaps(&steps, &step_origins);
        for s in &mut steps {
            if s.tool.is_none() {
                s.tool = crate::toolchains::infer(s).map(str::to_string);
            }
        }

        let exec = pick(&layers, |l| l.exec).unwrap_or_default();
        Ok(Self {
            base: pick(&layers, |l| l.base.clone()).unwrap_or_else(default_base),
            clone_root,
            golden: pick(&layers, |l| l.golden).unwrap_or_else(Golden::platform_default),
            image_size: pick(&layers, |l| l.image_size.clone()).unwrap_or_else(|| "300G".into()),
            fetch: pick(&layers, |l| l.fetch).unwrap_or(true),
            fetch_interval: pick(&layers, |l| l.fetch_interval).unwrap_or(300),
            spare: pick(&layers, |l| l.spare).unwrap_or(true),
            exec: detect::resolve_exec(exec, repo_root),
            env,
            steps,
            step_origins,
            step_overlaps,
            steps_detected,
            nested_installs,
            nested,
            copy: pick(&layers, |l| l.copy.clone()),
            refresh: RefreshPolicy {
                auto: pick(&layers, |l| l.refresh.as_ref().and_then(|r| r.auto)).unwrap_or(true),
                max_age_secs: match pick(&layers, |l| l.refresh.as_ref().and_then(|r| r.max_age.clone())) {
                    Some(d) => parse_duration(&d)?,
                    None => 24 * 3600,
                },
                max_behind: pick(&layers, |l| l.refresh.as_ref().and_then(|r| r.max_behind)).unwrap_or(100),
            },
            prune: PrunePolicy {
                auto: pick(&layers, |l| l.prune.as_ref().and_then(|p| p.auto)).unwrap_or(false),
            },
            trash: TrashPolicy {
                keep_secs: match pick(&layers, |l| l.trash.as_ref().and_then(|t| t.keep.clone())) {
                    Some(d) => parse_duration(&d)?,
                    None => 86_400,
                },
                min_free: pick(&layers, |l| l.trash.as_ref().and_then(|t| t.min_free.clone()))
                    .map(|s| parse_min_free(&s))
                    .transpose()?,
            },
            update: UpdatePolicy {
                strategy: pick(&layers, |l| l.update.as_ref().and_then(|u| u.strategy)).unwrap_or_default(),
                resolver: match pick(&layers, |l| l.update.as_ref().and_then(|u| u.resolver.clone())) {
                    Some(r) if r.trim().is_empty() || r.trim() == "off" => None,
                    Some(r) => Some(r.trim().to_string()),
                    None => Some("claude".into()),
                },
            },
            sources,
        })
    }

    /// A step detection made for a nested project, with the repo's own command:
    /// its warm failing leaves that project out of the golden image instead of
    /// failing the build. One dead project in a monorepo shouldn't hold every
    /// clone back.
    pub fn best_effort(&self, i: usize) -> bool {
        match (self.steps.get(i), self.step_origins.get(i)) {
            (Some(s), Some(o)) => best_effort(s, *o),
            _ => false,
        }
    }

    /// TOML for a `.clove.toml` that pins the current (possibly detected) steps.
    pub fn to_repo_toml(&self) -> String {
        let file = FileConfig {
            base: Some(self.base.clone()),
            copy: self.copy.clone(),
            steps: self.steps.clone(),
            ..Default::default()
        };
        let body = toml::to_string_pretty(&file).unwrap_or_default();
        format!(
            "# clove: copy-on-write worktrees. https://github.com/pierre-borckmans/clove\n\
             # `warm` runs in the golden image (init/refresh); `setup` runs in each new\n\
             # clone, and only when a `watch` path changed since the golden commit.\n\n{body}"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_steps() {
        let c: FileConfig = toml::from_str(
            r#"
            base = "origin/main"
            [[step]]
            name = "pnpm"
            warm = "pnpm install"
            setup = "pnpm install --offline"
            watch = ["pnpm-lock.yaml"]
            "#,
        )
        .unwrap();
        assert_eq!(c.steps.len(), 1);
        assert!(c.steps[0].wrap);
        assert_eq!(c.steps[0].watch, vec!["pnpm-lock.yaml"]);
    }

    #[test]
    fn template_parses() {
        assert!(toml::from_str::<FileConfig>(TEMPLATE).is_ok());
    }

    #[test]
    fn rejects_unknown_keys() {
        assert!(toml::from_str::<FileConfig>("nope = 1").is_err());
    }
}

#[cfg(test)]
mod default_tests {
    use super::*;

    #[test]
    fn detected_steps_wrap_by_default() {
        assert!(Step::default().wrap);
        let out = toml::to_string(&FileConfig {
            steps: vec![Step {
                name: "x".into(),
                ..Default::default()
            }],
            ..Default::default()
        })
        .unwrap();
        assert!(!out.contains("wrap"), "{out}");
    }
}

#[cfg(test)]
mod layer_tests {
    use super::*;

    #[test]
    fn personal_overrides_repo_and_add_steps_append() {
        let d = tempfile::tempdir().unwrap();
        let repo = d.path().join("app");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join("pnpm-lock.yaml"), "").unwrap();
        std::fs::write(
            repo.join(REPO_FILE),
            "base = \"origin/dev\"\nfetch_interval = 10\n",
        )
        .unwrap();
        let cfg = d.path().join("cfg");
        std::fs::create_dir_all(cfg.join("repos")).unwrap();
        std::fs::write(
            cfg.join("config.toml"),
            "fetch_interval = 99\nimage_size = \"5G\"\n",
        )
        .unwrap();
        std::fs::write(
            cfg.join("repos/app.toml"),
            "base = \"origin/main\"\n[[add_step]]\nname = \"build\"\nwarm = \"make\"\n",
        )
        .unwrap();
        // SAFETY: the only test that touches CLOVE_CONFIG.
        unsafe { std::env::set_var("CLOVE_CONFIG", cfg.join("config.toml")) };
        let c = Config::load(&repo, "app", || "HEAD".into()).unwrap();
        assert_eq!(c.base, "origin/main", "personal file wins");
        assert_eq!(c.fetch_interval, 10, "repo file beats user defaults");
        assert_eq!(c.image_size, "5G");
        let names: Vec<_> = c.steps.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["pnpm", "build"], "detected steps plus add_step");
        let tools: Vec<_> = c.steps.iter().map(|s| s.tool.as_deref()).collect();
        assert_eq!(tools, [Some("pnpm"), None]);
        assert!(c.steps_detected);
        assert_eq!(c.sources.len(), 3);
        assert_eq!(c.step_origins, [StepOrigin::Detected, StepOrigin::Added]);
    }

    #[test]
    fn an_add_step_named_like_a_step_replaces_it_in_place() {
        let step = |name: &str, warm: &str| Step {
            name: name.into(),
            warm: Some(warm.into()),
            ..Default::default()
        };
        let detected = vec![
            step("mix", "mix deps.get"),
            step("bun-assets", "cd assets && bun install"),
        ];
        let team = FileConfig {
            add_steps: vec![
                step("bun-assets", "cd assets && bun install --frozen-lockfile"),
                step("services", "docker compose up -d"),
            ],
            ..Default::default()
        };
        let you = FileConfig {
            add_steps: vec![step("services", "true")],
            ..Default::default()
        };
        let (steps, origins) = merge_steps(detected.clone(), true, &[team, you]);
        let got: Vec<(&str, &str)> = steps
            .iter()
            .map(|s| (s.name.as_str(), s.warm.as_deref().unwrap()))
            .collect();
        assert_eq!(
            got,
            [
                ("mix", "mix deps.get"),
                ("bun-assets", "cd assets && bun install --frozen-lockfile"),
                ("services", "true"),
            ]
        );
        use StepOrigin::*;
        assert_eq!(origins, [Detected, Overrides, Overrides]);
        let (_, origins) = merge_steps(detected, false, &[]);
        assert_eq!(origins, [Configured, Configured]);
    }

    #[test]
    fn only_detected_nested_steps_are_best_effort() {
        let step = |warm: &str| Step {
            name: "x".into(),
            warm: Some(warm.into()),
            ..Default::default()
        };
        let nested = step("cd apps/web && pnpm install --frozen-lockfile");
        use StepOrigin::*;
        assert!(best_effort(&nested, Detected));
        assert!(
            !best_effort(&step("pnpm install --frozen-lockfile"), Detected),
            "root"
        );
        for o in [Configured, Added, Overrides] {
            assert!(!best_effort(&nested, o), "{o:?}");
        }
    }

    #[test]
    fn an_added_step_under_another_name_for_a_detected_project_is_flagged() {
        let step = |name: &str, warm: &str, tool: Option<&str>| Step {
            name: name.into(),
            warm: Some(warm.into()),
            tool: tool.map(Into::into),
            ..Default::default()
        };
        let detected = vec![
            step("pnpm", "pnpm install --frozen-lockfile", Some("pnpm")),
            step(
                "pnpm-packages-scylladb-manager-ui-web",
                "cd packages/scylladb/manager-ui/web && pnpm install --frozen-lockfile",
                Some("pnpm"),
            ),
        ];
        let you = FileConfig {
            add_steps: vec![
                step(
                    "pnpm-scylladb-manager-ui-web",
                    "cd packages/scylladb/manager-ui/web && pnpm install --ignore-workspace --frozen-lockfile",
                    None,
                ),
                step(
                    "backboard-prisma",
                    "cd packages/backboard && pnpm run generate:prisma",
                    None,
                ),
                step("pnpm", "pnpm install", None),
            ],
            ..Default::default()
        };
        let (steps, origins) = merge_steps(detected, true, &[you]);
        assert_eq!(
            overlaps(&steps, &origins),
            [StepOverlap {
                step: "pnpm-scylladb-manager-ui-web".into(),
                detected: "pnpm-packages-scylladb-manager-ui-web".into(),
                dir: "packages/scylladb/manager-ui/web".into(),
            }],
            "the same name overrides; another dir is no overlap"
        );
    }
}

#[cfg(test)]
mod min_free_tests {
    use super::*;

    #[test]
    fn parses_sizes_shares_and_zero() {
        assert_eq!(parse_min_free("50G").unwrap(), MinFree::Bytes(50 << 30));
        assert_eq!(parse_min_free(" 50GiB ").unwrap(), MinFree::Bytes(50 << 30));
        assert_eq!(parse_min_free("512m").unwrap(), MinFree::Bytes(512 << 20));
        assert_eq!(parse_min_free("10%").unwrap(), MinFree::Percent(10));
        assert_eq!(parse_min_free("0").unwrap(), MinFree::Bytes(0));
        assert_eq!(parse_min_free("0%").unwrap(), MinFree::Percent(0));
        for bad in ["", "big", "50", "50X", "-1G", "101%", "x%", "99999999999T"] {
            let e = parse_min_free(bad).unwrap_err().to_string();
            assert!(e.contains("free space"), "{bad}: {e}");
        }
    }

    #[test]
    fn shows_what_it_parsed() {
        for s in ["50G", "512M", "1T", "10%", "0", "1536M"] {
            assert_eq!(parse_min_free(s).unwrap().show(), s);
        }
    }
}

#[cfg(test)]
mod schema_tests {
    use super::*;

    /// Leaf keys of a serialized config; tables recurse unless a field covers
    /// them whole (maps).
    fn leaves(t: &toml::Table, prefix: &str, out: &mut Vec<String>) {
        for (k, v) in t {
            let key = format!("{prefix}{k}");
            match v {
                toml::Value::Table(sub) if !FIELDS.iter().any(|f| f.key == key) => {
                    leaves(sub, &format!("{key}."), out)
                }
                _ => out.push(key),
            }
        }
    }

    #[test]
    fn every_file_key_has_a_descriptor() {
        let full = FileConfig {
            state_dir: Some("s".into()),
            golden: Some(Golden::Checkout),
            base: Some("b".into()),
            clone_root: Some("r".into()),
            image_size: Some("1G".into()),
            fetch: Some(true),
            fetch_interval: Some(1),
            spare: Some(true),
            detect: Some(true),
            exec: Some(Exec::Auto),
            env: [("A".to_string(), "1".to_string())].into(),
            copy: Some(vec![".env".into()]),
            refresh: Some(RefreshFile {
                auto: Some(true),
                max_age: Some("1h".into()),
                max_behind: Some(1),
            }),
            nested_installs: Some(4),
            prune: Some(PruneFile { auto: Some(true) }),
            trash: Some(TrashFile {
                keep: Some("7d".into()),
                min_free: Some("20G".into()),
            }),
            update: Some(UpdateFile {
                strategy: Some(crate::update::Strategy::Merge),
                resolver: Some("claude".into()),
            }),
            agents: Some(AgentsFile {
                auto_update: Some(false),
            }),
            steps: vec![Step::default()],
            add_steps: vec![Step::default()],
        };
        let t = toml::Table::try_from(&full).unwrap();
        let mut keys = vec![];
        leaves(&t, "", &mut keys);
        for k in &keys {
            assert!(
                FIELDS.iter().any(|f| f.key == k) || FILE_ONLY.contains(&k.as_str()),
                "FileConfig key {k:?} has no descriptor in FIELDS (or FILE_ONLY)"
            );
        }
        for f in FIELDS {
            assert!(
                keys.iter().any(|k| k == f.key),
                "descriptor {:?} is not a FileConfig key",
                f.key
            );
        }
    }

    #[test]
    fn every_step_key_has_a_descriptor() {
        let full = Step {
            name: "n".into(),
            warm: Some("w".into()),
            setup: Some("s".into()),
            teardown: Some("t".into()),
            watch: vec!["x".into()],
            wrap: false,
            env: [("A".to_string(), "1".to_string())].into(),
            tool: Some("pnpm".into()),
        };
        let keys: Vec<String> = toml::Table::try_from(&full).unwrap().keys().cloned().collect();
        let described: Vec<String> = STEP_FIELDS.iter().map(|f| f.key.to_string()).collect();
        assert_eq!(
            keys.len(),
            described.len(),
            "{keys:?} vs STEP_FIELDS {described:?}"
        );
        for k in &keys {
            assert!(
                described.contains(k),
                "Step key {k:?} has no descriptor in STEP_FIELDS"
            );
        }
    }
}

#[cfg(test)]
mod duration_tests {
    #[test]
    fn durations() {
        assert_eq!(super::parse_duration("90").unwrap(), 90);
        assert_eq!(super::parse_duration("30m").unwrap(), 1800);
        assert_eq!(super::parse_duration("12h").unwrap(), 43_200);
        assert_eq!(super::parse_duration("2d").unwrap(), 172_800);
        assert!(super::parse_duration("soon").is_err());
    }
}
