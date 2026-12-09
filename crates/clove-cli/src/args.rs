use crate::{complete, shell};
use clap::{Args, Parser, Subcommand};
use clap_complete::engine::ArgValueCompleter;
use std::path::PathBuf;

const AFTER_HELP: &str = "\
Getting started:
  clove init                 build the golden image for this repo (once, slow)
  clove new feat/login       a ready worktree in ~1s, deps and env included
  clove ls                   list clones
  clove rm feat/login        unmount it into the trash, and its branch unless unpushed
  clove restore feat/login   bring it back from the trash, files as they were
  clove prune                remove clones (and plain git worktrees) whose PR is merged
  clove adopt ../old-wt      turn a plain git worktree into a clone on its branch
  clove repos                every repo clove manages
  clove repos --candidates   repos you could add (then clove init -C <path>)
  clove                      all of the above, interactively (also: clove tui)

Shell integration (cd into new clones, completions):
  eval \"$(clove shell-init zsh)\"     # or bash; fish: clove shell-init fish | source

Agents: every command takes --json; `clove new --json` prints the path.";

/// Copy-on-write git worktrees with dependencies already installed.
#[derive(Parser)]
#[command(name = "trove", version, about, after_help = AFTER_HELP, max_term_width = 100)]
pub struct Cli {
    /// Run as if started in <DIR>.
    #[arg(short = 'C', id = "chdir", global = true, value_name = "DIR")]
    pub dir: Option<PathBuf>,
    /// Machine-readable output on stdout.
    #[arg(long, global = true)]
    pub json: bool,
    /// Show every line of step output.
    #[arg(short, long, global = true)]
    pub verbose: bool,
    #[command(subcommand)]
    pub cmd: Option<Cmd>,
}

#[derive(Subcommand)]
pub enum Cmd {
    /// Build the golden image: checkout of the base branch, warmed. Shows what
    /// it will do and asks first in a terminal.
    Init(InitArgs),
    /// Create a clone on a branch (new, local, or from origin).
    #[command(visible_alias = "add")]
    New(NewArgs),
    /// List clones, then the repo's other git worktrees (ones clove didn't make).
    #[command(visible_alias = "ls")]
    List(ListArgs),
    /// Turn a plain git worktree into a clone on the same branch. Uncommitted
    /// changes move with it; the worktree is removed (`git worktree remove`)
    /// once the clone exists. A locked one is refused.
    Adopt(AdoptArgs),
    /// Remove clones: unmount, move them to the trash (`clove restore`
    /// brings one back until `trash.keep` passes) and drop the git
    /// registration; --purge deletes at once. A plain git worktree (path or folder name) goes with `git worktree
    /// remove`; with uncommitted changes only when --force (they're listed).
    /// Locked ones and commits on no branch always stay. The branch goes
    /// too unless --keep-branch; one holding unpushed commits the base
    /// lacks stays, with a warning.
    #[command(visible_alias = "rm")]
    Remove(RemoveArgs),
    /// Give up on a clone's pull request: close the PR on GitHub (via `gh`),
    /// move the clone to the trash, delete its branch, and delete the remote
    /// branch if it still points at the clone's commit. A merged or closed PR
    /// is left as is; with no PR it does the rest. Refuses uncommitted
    /// changes unless --force. Asks first, unless -y.
    Close(CloseArgs),
    /// Bring a removed clone back from the trash at its path, files as they
    /// were (uncommitted and ignored ones too) with its checkpoints,
    /// registered with git again, its branch recreated if it was deleted.
    /// Refuses when the name is taken.
    Restore(RestoreArgs),
    /// Removed clones that `clove restore` can bring back: name, age, the
    /// disk each holds, and how it went. `clove trash empty` deletes them.
    #[command(args_conflicts_with_subcommands = true)]
    Trash(TrashArgs),
    /// Rename a clone: its folder, mount point and git registration move to
    /// the new name. The branch follows when it was named after the clone
    /// and never pushed. Refuses while processes use the clone (they would
    /// lose their working directory), unless --force.
    #[command(visible_alias = "mv")]
    Rename(RenameArgs),
    /// File clones under a group (`clove group feat-a feat-b billing`), take
    /// them out with --clear, or rename, recolour or dissolve a group. Groups
    /// are yours: kept under ~/.clove, not in the repo. A clone is in one
    /// group at most; its forks join it. With one clone, shows its group.
    #[command(override_usage = "clove group <CLONE>... <GROUP> [--with-forks]
       clove group <CLONE>... --clear [--with-forks]
       clove group <CLONE>
       clove group --rename <OLD> <NEW>
       clove group --color <GROUP> <COLOR>
       clove group --ungroup <GROUP>")]
    Group(GroupArgs),
    /// The repo's groups with their clones, then groups worth making:
    /// ungrouped clones whose branches share a word (`feat/billing-retry`,
    /// `fix/billing-rounding`), with the command that files them.
    Groups,
    /// Change directory to a clone (needs shell integration). No argument: the main checkout.
    Cd(CdArgs),
    /// Print a clone's worktree path, mounting it if needed.
    Path(PathArgs),
    /// Print the environment clove's commands get in a clone (CLOVE_CLONE,
    /// CLOVE_PORT_OFFSET, ...) as `export` lines: `eval "$(clove env)"`.
    Env(EnvArgs),
    /// A clone's changes against its base: committed, staged, unstaged and
    /// untracked. Pages the patch in a terminal; `--stat` counts per file.
    Diff(DiffArgs),
    /// Run a command inside a clone, in its dev environment (direnv/mise).
    #[command(visible_alias = "exec")]
    Run(RunArgs),
    /// Update the golden image to the latest base. Existing clones are untouched.
    Refresh(RefreshArgs),
    /// The service's PR watcher: asks GitHub about the clones' PRs, and
    /// auto-prunes the merged ones when `prune.auto` is on.
    #[command(hide = true)]
    WatchPrs(WatchPrsArgs),
    /// Re-sync a clone after its branch moved: copy local files, rerun changed setup steps.
    Setup(SetupArgs),
    /// Bring clones up to the latest base: fetch it, rebase onto it (or
    /// merge), then rerun the setup steps whose inputs changed. Stops on
    /// conflicts with the files listed; --continue or --abort after.
    Update(UpdateArgs),
    /// Freeze a clone as it is now (files, ignored ones too, index, HEAD) in
    /// about a second. `clove rewind` puts it back.
    Checkpoint(CheckpointArgs),
    /// List a clone's checkpoints: name, age, and the disk only each one holds.
    Checkpoints(CheckpointsArgs),
    /// Put a clone back to a checkpoint: files, index, HEAD, and its branch.
    /// The state it replaces is kept as `before-rewind`.
    Rewind(RewindArgs),
    /// New clones copied from another clone as it is now, uncommitted work
    /// included, each on its own branch (default <branch>-<suffix>: the name minus the source clone's name prefix).
    Fork(ForkArgs),
    /// Processes using clones: pid, program, the app they run under (a
    /// terminal, an editor, an agent in between), ports, age. --stop ends
    /// them; never clove itself or the shell running it.
    Ps(PsArgs),
    /// PRs of clones (open, merged or closed) and what needs attention on the
    /// open ones: failing checks, review asking for changes or open threads,
    /// merge conflicts. Read from the PR watcher's cache; with the agent
    /// session linked to each clone.
    Prs(PrsArgs),
    /// Coding-agent sessions (Claude Code and its subagents, Codex, pi,
    /// Antigravity) linked to clones: the ones that made a clone, ran in it,
    /// ran on its branch, or named it in tool calls. Read from the agents'
    /// own logs (the last 30 days, CLOVE_SESSIONS_DAYS); nothing leaves the machine.
    #[command(args_conflicts_with_subcommands = true)]
    Sessions(SessionsArgs),
    /// Golden image and clone summary for this repo.
    #[command(visible_alias = "info")]
    Status,
    /// Mount clones (after a reboot). No argument: all of them.
    Mount(MountArgs),
    /// Unmount clones without deleting them. No argument: all of them.
    Unmount(UnmountArgs),
    /// Check the machine and repo setup.
    Doctor,
    /// Remove clones whose pull request is merged (asks GitHub through `gh`),
    /// and plain git worktrees whose PR is merged and that are clean and unlocked.
    /// Lists them unless --apply, or you confirm the prompt.
    Prune(PruneArgs),
    /// Clones and worktrees clove removed: when, by what (rm, prune,
    /// auto-prune, Claude Code, OpenCode), why, and how to get the branch back.
    /// Codex and Pi use the regular clove commands.
    Log(LogArgs),
    /// How fast clones come: median and p90, where the time goes, which
    /// clones reran setup, golden image builds, and the recent creations.
    Stats(StatsArgs),
    /// Disk this repo's clove state takes, blocks clones share counted once.
    ///
    /// One row each for the golden image, each clone (its own bytes, what it
    /// shares with the golden image, its checkpoints), the spare, the trash,
    /// state and logs, with what removing each would free. --inside shows
    /// what a clone holds, by folder.
    Du(DuArgs),
    /// Setup steps to add, learned from the agent sessions that ran in this
    /// repo's clones: installs, builds and codegen agents ran by hand in 2
    /// clones or more, each with its evidence and an `[[add_step]]` to paste.
    /// Reads the agents' logs on this machine; writes nothing unless --apply.
    Suggest(SuggestArgs),
    /// Find leftovers from interrupted operations.
    Gc(GcArgs),
    /// Show the resolved config and where it comes from, or edit one layer.
    #[command(args_conflicts_with_subcommands = true)]
    Config(ConfigArgs),
    /// Every repo clove manages: clones, golden image state, merged clones.
    #[command(args_conflicts_with_subcommands = true)]
    Repos(ReposArgs),
    /// Refresh the PR cache `clove ls` shows (run in the background by ls).
    #[command(hide = true)]
    CheckPrs,
    /// Wait for clones marked "remove when free" and remove them (run in the
    /// background by `clove rm`).
    #[command(hide = true)]
    RemovePending,
    /// Make the spare clone `new` claims, mounted ahead of time (run in the
    /// background after new, init, refresh and at login). macOS.
    #[command(hide = true)]
    Spare(SpareArgs),
    /// Delete the golden image and clove's state for this repo.
    Deinit(DeinitArgs),
    /// Background agents: remount clones at login, keep golden images fresh.
    Service(ServiceArgs),
    /// Teach Claude Code, Codex, OpenCode and Pi to use clove: skills, global
    /// instructions, and hooks or extensions where supported.
    Agents(AgentsArgs),
    /// How to use clove, written for coding agents (what `clove agents install` points them to).
    Guide,
    /// Hooks for Claude Code, OpenCode and Pi. Codex uses instructions only.
    Hook(HookArgs),
    /// Shell integration (cd into clones, completions). `--install` adds it to
    /// your rc file; without it, prints the code for `eval "$(clove shell-init zsh)"`.
    ShellInit(ShellInitArgs),
    /// Terminal UI: repos, clones, live progress. Bare `clove` opens it too.
    #[command(alias = "ui")]
    Tui,
    /// Other computers you run clove on over SSH, for `clove on` and the app.
    #[command(args_conflicts_with_subcommands = true)]
    Machines(MachinesArgs),
    /// Run clove on another machine over SSH: `clove on lab ls`. No command
    /// opens its TUI.
    On(OnArgs),
    /// Answer clove's desktop app on another computer: one JSON request per
    /// line on stdin, replies and events on stdout. The app starts it over ssh.
    Serve(ServeArgs),
    /// Upgrade clove (and the app) with Homebrew, then restart the service.
    /// Other installs get the download link.
    Upgrade(UpgradeArgs),
}

#[derive(Subcommand)]
pub enum HookAction {
    /// Print the settings.json block that makes Claude Code use clove for worktrees.
    Claude,
    /// Print the OpenCode plugin (worktree strategy and context hint).
    Opencode,
    /// Print the Pi extension (managed-repo prompt hint).
    Pi,
    /// Claude Code WorktreeCreate hook: JSON on stdin, prints the clone path.
    WorktreeCreate,
    /// Claude Code WorktreeRemove hook: JSON on stdin with worktree_path.
    WorktreeRemove,
    #[command(hide = true)]
    Check {
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// OpenCode worktree create: JSON on stdin; prints the resulting directory as JSON.
    OpencodeWorktreeCreate,
    /// OpenCode worktree remove: JSON on stdin with directory and force.
    OpencodeWorktreeRemove,
    /// Roll back only the clone reserved by an interrupted OpenCode create.
    #[command(hide = true)]
    OpencodeWorktreeAbort,
    /// OpenCode worktree list: JSON on stdin; prints clove's worktree inventory as JSON.
    OpencodeWorktreeList,
    /// Claude Code UserPromptSubmit/PostToolUse hook: when the PR of the
    /// clone the agent is in, or of a clone its session made, needs
    /// attention or was merged or closed, and the agent wasn't told yet,
    /// prints context for it. Reads clove's PR cache and removal log only.
    Attention {
        /// Who is told: claude (hook JSON on stdin and out) or pi (plain text).
        #[arg(long, default_value = "claude")]
        agent: String,
        /// Folder the agent works in (default: the hook input's cwd, else this one).
        #[arg(long)]
        dir: Option<PathBuf>,
        /// The agent's session id (default: the hook input's session_id), so
        /// it also hears about the clones it made.
        #[arg(long)]
        session: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum ConfigAction {
    /// Show each setting, its value and the file it comes from (or one value).
    Get {
        #[arg(value_parser = setting_keys())]
        key: Option<String>,
    },
    /// Set one setting in one config file, keeping the rest of the file as is.
    Set {
        #[arg(value_parser = setting_keys())]
        key: String,
        value: String,
        /// Which file: you (this repo, only you), team (.clove.toml) or all
        /// (every repo, only you).
        #[arg(long, value_enum, default_value = "you")]
        layer: Layer,
    },
    /// Remove a setting from one config file so a lower layer or the default applies.
    Unset {
        #[arg(value_parser = setting_keys())]
        key: String,
        #[arg(long, value_enum, default_value = "you")]
        layer: Layer,
    },
}

pub fn setting_keys() -> clap::builder::PossibleValuesParser {
    clap::builder::PossibleValuesParser::new(
        clove_core::settings::FIELDS
            .iter()
            .map(|f| clap::builder::PossibleValue::new(f.key).help(f.help)),
    )
}

#[derive(Subcommand)]
pub enum AgentsAction {
    /// Write the skill, instructions and hooks. Running it again updates them.
    Install,
    /// Take out everything `install` wrote, leaving the rest of each file as it was.
    Remove,
    /// What is installed where.
    Status,
}

#[derive(Subcommand)]
pub enum ServiceAction {
    /// Install the agents: launchd on macOS, systemd user units on Linux.
    Install {
        /// Fallback check for repos nobody fetches in, e.g. 1h, 4h. Fetches and
        /// pulls trigger a check right away.
        #[arg(long, default_value = "4h")]
        every: String,
    },
    /// Remove the agents: launchd on macOS, systemd user units on Linux.
    Uninstall,
    /// Show whether the agents are installed.
    Status,
    /// Rewrite installed agents for this CLI (agents start it when they run
    /// an older copy). Waits for process `after` to exit first.
    #[command(hide = true)]
    Sync {
        #[arg(long)]
        after: Option<u32>,
    },
}

#[derive(Subcommand)]
pub enum TrashCmd {
    /// Delete removed clones for good: these entries (names or ids), else
    /// every one, or those older than --older-than.
    Empty {
        #[arg(add = ArgValueCompleter::new(complete::trashed))]
        entries: Vec<String>,
        /// Only entries removed longer ago than this, e.g. 2d, 12h.
        #[arg(long, value_name = "AGE", conflicts_with = "entries")]
        older_than: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum SessionsCmd {
    /// Print a session's conversation: prompts, answers, tool calls and
    /// their results (clipped). Takes an id or a unique prefix of one.
    Show {
        id: String,
        /// Only the last N items: prompts, answers, tool calls, notes.
        #[arg(long, value_name = "N")]
        last: Option<usize>,
        /// Tool results and thinking in full (as far as clove keeps them).
        #[arg(long)]
        full: bool,
    },
    /// Rejoin a session: its agent's resume command, in the folder it ran
    /// in (mounting the clone if needed). Refuses while it still runs.
    Resume {
        id: String,
        /// Print the command instead of running it.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Args)]
pub struct NewArgs {
    /// Branch to check out. Created from --base if it does not exist.
    /// `pr:123` checks out a pull request. Omit for a generated name.
    #[arg(add = ArgValueCompleter::new(complete::branches))]
    pub branch: Option<String>,
    /// Start point for a new branch.
    #[arg(short, long, add = ArgValueCompleter::new(complete::refs))]
    pub base: Option<String>,
    /// Clone name (default: branch with / turned into -).
    #[arg(short, long)]
    pub name: Option<String>,
    /// Detached HEAD at --base, no branch.
    #[arg(long, conflicts_with = "branch")]
    pub detach: bool,
    /// Skip setup steps.
    #[arg(long)]
    pub no_setup: bool,
    /// Do not fetch the base first.
    #[arg(long, conflicts_with = "fetch")]
    pub no_fetch: bool,
    /// Fetch the base even if the repo was fetched recently.
    #[arg(long)]
    pub fetch: bool,
    /// Stay in the current directory (with shell integration, `new` cds by default).
    #[arg(long)]
    pub no_cd: bool,
    /// Run this command in the clone afterwards, e.g. `-x claude`.
    #[arg(short = 'x', long = "exec", value_name = "CMD", num_args = 1.., allow_hyphen_values = true)]
    pub exec: Option<Vec<String>>,
    /// The agent session making it, `<agent>:<id>` (default: from the agent's environment).
    #[arg(long, hide = true, value_name = "AGENT:ID")]
    pub made_by: Option<String>,
    /// File it under this group (see `clove group`).
    #[arg(short, long, add = ArgValueCompleter::new(complete::groups))]
    pub group: Option<String>,
}

#[derive(Args)]
pub struct DeinitArgs {
    /// Stop using clove on this repo in one go: remove every clone (running
    /// its teardown), empty the repo's trash, then deinit. The checkout, its
    /// branches and .clove.toml stay. Refuses while a clone has uncommitted
    /// changes, unpushed commits or processes using it, unless --force.
    #[arg(long)]
    pub all: bool,
    /// With --all: go ahead anyway. Uncommitted changes are deleted for good
    /// (not trashed), commits stay on their branches, busy volumes are
    /// unmounted from under their processes.
    #[arg(short, long, requires = "all")]
    pub force: bool,
}

#[derive(Args)]
pub struct RemoveArgs {
    #[arg(add = ArgValueCompleter::new(complete::removable), required_unless_present = "all")]
    pub clones: Vec<String>,
    /// Every clone of this repo.
    #[arg(long, conflicts_with = "clones")]
    pub all: bool,
    /// Remove even with uncommitted changes, and force-unmount busy volumes.
    /// A clone's changes go to the trash with it (`clove restore` brings
    /// them back); --purge or `trash.keep = "0"` deletes them. A plain git
    /// worktree's changes are discarded.
    #[arg(short, long)]
    pub force: bool,
    /// Keep the branch. By default it goes, unless it holds commits that
    /// are neither in the base nor pushed: then it stays, with a warning.
    #[arg(long)]
    pub keep_branch: bool,
    /// Delete the branch: the default now, accepted for old scripts.
    #[arg(short = 'D', long, hide = true, conflicts_with = "keep_branch")]
    pub delete_branch: bool,
    /// Plain git worktrees: lift a `git worktree lock` to remove it (the
    /// lock goes back if removal fails).
    #[arg(long)]
    pub unlock: bool,
    /// A clone with forks: remove its forks too (deepest first). Without
    /// this or --keep-forks, a terminal asks; a script or --json is refused.
    #[arg(long, conflicts_with = "keep_forks")]
    pub with_forks: bool,
    /// A clone with forks: remove only it; its forks stay, as clones of the image.
    #[arg(long)]
    pub keep_forks: bool,
    /// Skip the steps' teardown commands.
    #[arg(long)]
    pub no_teardown: bool,
    /// Keep the clone when a teardown command fails (by default it warns
    /// and the removal goes on).
    #[arg(long, conflicts_with = "no_teardown")]
    pub strict_teardown: bool,
    /// Delete for good instead of moving to the trash.
    #[arg(long)]
    pub purge: bool,
}

#[derive(Args)]
pub struct RestoreArgs {
    /// Clone name (its newest entry), branch or trash entry id.
    #[arg(add = ArgValueCompleter::new(complete::trashed))]
    pub clone: String,
    /// Come back under this name, when the old one is taken now.
    #[arg(long = "as", value_name = "NAME")]
    pub as_name: Option<String>,
}

#[derive(Args)]
pub struct TrashArgs {
    #[command(subcommand)]
    pub action: Option<TrashCmd>,
}

#[derive(Args)]
pub struct InitArgs {
    /// Don't ask; start right away.
    #[arg(short, long)]
    pub yes: bool,
}

#[derive(Args)]
pub struct ListArgs {
    /// Skip git status (faster with many clones).
    #[arg(long)]
    pub fast: bool,
    /// Only the plain git worktrees. With --json, their list (plain `ls
    /// --json` stays the clones' list).
    #[arg(long)]
    pub worktrees: bool,
    /// One flat list: forks not drawn as a tree under their parent.
    #[arg(long)]
    pub flat: bool,
    /// Only the clones in this group.
    #[arg(short, long, add = ArgValueCompleter::new(complete::groups), conflicts_with = "worktrees")]
    pub group: Option<String>,
}

#[derive(Args)]
pub struct AdoptArgs {
    /// Path, folder name or branch of the worktree.
    #[arg(add = ArgValueCompleter::new(complete::worktrees))]
    pub worktree: String,
    /// Clone name (default: the branch with / turned into -).
    #[arg(short, long)]
    pub name: Option<String>,
    /// Skip setup steps.
    #[arg(long)]
    pub no_setup: bool,
    /// Stay in the current directory (with shell integration, adopt cds by default).
    #[arg(long)]
    pub no_cd: bool,
    /// Keep the worktree's path and name: the clone takes its place, detached ones included, with
    /// uncommitted changes and ignored files that aren't build output. Refused while a process
    /// works inside it.
    #[arg(long, conflicts_with = "name")]
    pub in_place: bool,
}

#[derive(Args)]
pub struct CloseArgs {
    #[arg(add = ArgValueCompleter::new(complete::clones))]
    pub clone: String,
    /// Leave the branch on the remote.
    #[arg(long)]
    pub keep_remote: bool,
    /// Comment posted on the PR as it closes.
    #[arg(long, value_name = "TEXT")]
    pub comment: Option<String>,
    /// Close even with uncommitted changes: they go to the trash with the clone.
    #[arg(short, long)]
    pub force: bool,
    /// Don't ask; needed without a terminal, and with --json.
    #[arg(short, long)]
    pub yes: bool,
}

#[derive(Args)]
pub struct RenameArgs {
    #[arg(add = ArgValueCompleter::new(complete::clones))]
    pub clone: String,
    /// New name (`/` and other characters become `-`, as with `new --name`).
    pub new_name: String,
    /// Rename the branch to this, even if it was pushed.
    #[arg(long, value_name = "BRANCH", conflicts_with = "keep_branch")]
    pub branch: Option<String>,
    /// Leave the branch alone.
    #[arg(long)]
    pub keep_branch: bool,
    /// Rename even while processes use the clone.
    #[arg(short, long)]
    pub force: bool,
}

#[derive(Args)]
pub struct GroupArgs {
    /// Clones, then the group to file them under. With --clear, only clones.
    #[arg(
        value_name = "NAME",
        add = ArgValueCompleter::new(complete::clones_and_groups),
        required_unless_present_any = ["rename", "color", "ungroup"],
        conflicts_with_all = ["rename", "color", "ungroup"]
    )]
    pub names: Vec<String>,
    /// Take the clones out of their group.
    #[arg(long)]
    pub clear: bool,
    /// Move the clones' forks (at any depth) with them. Without it, forks
    /// stay in their groups.
    #[arg(long, conflicts_with_all = ["rename", "color", "ungroup"])]
    pub with_forks: bool,
    /// Rename a group; its clones move with it (into NEW if it exists).
    #[arg(long, num_args = 2, value_names = ["OLD", "NEW"], conflicts_with_all = ["color", "ungroup", "clear"])]
    pub rename: Option<Vec<String>>,
    /// Pick a group's colour: bottle, sage, teal, blue, plum, red, amber or slate.
    #[arg(long, num_args = 2, value_names = ["GROUP", "COLOR"], conflicts_with_all = ["ungroup", "clear"])]
    pub color: Option<Vec<String>>,
    /// Take every clone out of a group, which then no longer exists. The clones stay.
    #[arg(long, value_name = "GROUP", add = ArgValueCompleter::new(complete::groups), conflicts_with = "clear")]
    pub ungroup: Option<String>,
}

#[derive(Args)]
pub struct CdArgs {
    #[arg(add = ArgValueCompleter::new(complete::clones))]
    pub clone: Option<String>,
}

#[derive(Args)]
pub struct PathArgs {
    #[arg(add = ArgValueCompleter::new(complete::clones))]
    pub clone: String,
}

#[derive(Args)]
pub struct EnvArgs {
    /// Default: the clone the current directory is in.
    #[arg(add = ArgValueCompleter::new(complete::clones))]
    pub clone: Option<String>,
}

#[derive(Args)]
pub struct DiffArgs {
    /// The clone (default: the one you are in).
    #[arg(add = ArgValueCompleter::new(complete::clones))]
    pub clone: Option<String>,
    /// Changed lines per file instead of the patch.
    #[arg(long)]
    pub stat: bool,
    /// Counts per package (the nearest package.json, Cargo.toml, go.mod…).
    #[arg(long)]
    pub packages: bool,
}

#[derive(Args)]
pub struct RunArgs {
    #[arg(add = ArgValueCompleter::new(complete::clones))]
    pub clone: String,
    /// Command and arguments.
    #[arg(last = true, required = true)]
    pub command: Vec<String>,
}

#[derive(Args)]
pub struct RefreshArgs {
    /// Every repo clove knows about (used by the service).
    #[arg(long)]
    pub all_repos: bool,
    /// Only if stale: a step's inputs changed on the base, or past [refresh] max_age / max_behind.
    #[arg(long)]
    pub if_stale: bool,
    /// Rerun every warm step, not only those whose inputs changed.
    #[arg(long)]
    pub full: bool,
    /// Stop the refresh running now (the service's, or another terminal's); the current image stays.
    #[arg(long, conflicts_with_all = ["if_stale", "full", "prs"])]
    pub cancel: bool,
    /// Follow the refresh running now (the service's, or another terminal's), step by step, until it ends.
    #[arg(long, conflicts_with_all = ["all_repos", "if_stale", "full", "prs", "cancel"])]
    pub follow: bool,
    /// Also check which clones' PRs are merged, for `clove ls` (the service uses this).
    #[arg(long, hide = true)]
    pub prs: bool,
}

#[derive(Args)]
pub struct WatchPrsArgs {
    /// Every repo clove knows about.
    #[arg(long)]
    pub all_repos: bool,
}

#[derive(Args)]
pub struct SetupArgs {
    /// Clone (default: the one you are in).
    #[arg(add = ArgValueCompleter::new(complete::clones))]
    pub clone: Option<String>,
    /// Rerun every setup step.
    #[arg(long)]
    pub all: bool,
}

#[derive(Args)]
pub struct UpdateArgs {
    /// Clones (default: the one you are in).
    #[arg(add = ArgValueCompleter::new(complete::clones))]
    pub clones: Vec<String>,
    /// Every clone of this repo; one with a conflict doesn't stop the others.
    #[arg(long, conflicts_with = "clones")]
    pub all: bool,
    /// Merge the base instead of rebasing (default: the `update.strategy` setting).
    #[arg(long, conflicts_with = "rebase")]
    pub merge: bool,
    /// Rebase onto the base (overrides `update.strategy = "merge"`).
    #[arg(long)]
    pub rebase: bool,
    /// Set uncommitted changes aside and reapply them after.
    #[arg(long)]
    pub autostash: bool,
    /// After fixing and `git add`-ing the conflicts: finish the update.
    #[arg(long = "continue", conflicts_with_all = ["abort", "all"])]
    pub continue_: bool,
    /// Undo a stopped update: the branch goes back to where it was.
    #[arg(long, conflicts_with = "all")]
    pub abort: bool,
    /// Use the base as last fetched.
    #[arg(long)]
    pub no_fetch: bool,
    /// On conflicts, start the resolver (`update.resolver`, claude by
    /// default) without asking; on a clone already stopped, start it now.
    #[arg(long, conflicts_with_all = ["abort", "all"])]
    pub resolve: bool,
}

#[derive(Args)]
pub struct CheckpointArgs {
    /// Clone (`.` for the one you are in).
    #[arg(add = ArgValueCompleter::new(complete::clones))]
    pub clone: String,
    /// Name for it (default: cp-1, cp-2, ...).
    pub label: Option<String>,
    /// Delete checkpoint <LABEL> instead.
    #[arg(long, requires = "label")]
    pub drop: bool,
}

#[derive(Args)]
pub struct CheckpointsArgs {
    /// Clone (default: the one you are in).
    #[arg(add = ArgValueCompleter::new(complete::clones))]
    pub clone: Option<String>,
}

#[derive(Args)]
pub struct RewindArgs {
    /// Clone (`.` for the one you are in).
    #[arg(add = ArgValueCompleter::new(complete::clones))]
    pub clone: String,
    /// Checkpoint (default: the newest you made).
    pub label: Option<String>,
    /// Unmount even if processes have files open in the clone.
    #[arg(short, long)]
    pub force: bool,
    /// Don't keep the replaced state as `before-rewind`.
    #[arg(long)]
    pub no_save: bool,
}

#[derive(Args)]
pub struct ForkArgs {
    /// Clone to copy (`.` for the one you are in).
    #[arg(add = ArgValueCompleter::new(complete::clones))]
    pub clone: String,
    /// Names of the new clones.
    #[arg(required = true)]
    pub names: Vec<String>,
    /// Branch for the fork (one fork only).
    #[arg(short, long)]
    pub branch: Option<String>,
    /// Detached HEAD at the source's commit instead of a branch.
    #[arg(long, conflicts_with = "branch")]
    pub detach: bool,
    /// The agent session making them, `<agent>:<id>` (default: from the agent's environment).
    #[arg(long, hide = true, value_name = "AGENT:ID")]
    pub made_by: Option<String>,
}

#[derive(Args)]
pub struct PsArgs {
    /// Clones (default: the one you are in; outside one, every clone).
    #[arg(add = ArgValueCompleter::new(complete::clones))]
    pub clones: Vec<String>,
    /// Every clone of this repo.
    #[arg(long, conflicts_with = "clones")]
    pub all: bool,
    /// Stop them: SIGHUP for shells, SIGTERM for the rest. Asks first in a terminal.
    #[arg(long)]
    pub stop: bool,
    /// With --stop: only these pids.
    #[arg(long = "pid", value_name = "PID", requires = "stop")]
    pub pids: Vec<i32>,
    /// With --stop: SIGKILL what still runs after 3s.
    #[arg(long, requires = "stop")]
    pub kill: bool,
    /// With --stop: don't ask.
    #[arg(short, long, requires = "stop")]
    pub yes: bool,
}

#[derive(Args)]
pub struct PrsArgs {
    /// Every repo clove manages (default: this one; outside a repo, all).
    #[arg(long)]
    pub all: bool,
}

#[derive(Args)]
pub struct SessionsArgs {
    #[command(subcommand)]
    pub action: Option<SessionsCmd>,
    /// Clone (default: the one you are in; outside one, every clone).
    #[arg(add = ArgValueCompleter::new(complete::clones))]
    pub clone: Option<String>,
    /// Every clone of this repo.
    #[arg(long, conflicts_with = "clone")]
    pub all: bool,
}

#[derive(Args)]
pub struct MountArgs {
    #[arg(add = ArgValueCompleter::new(complete::clones))]
    pub clones: Vec<String>,
    /// Every repo clove knows about.
    #[arg(long)]
    pub all_repos: bool,
}

#[derive(Args)]
pub struct UnmountArgs {
    #[arg(add = ArgValueCompleter::new(complete::clones))]
    pub clones: Vec<String>,
    /// Unmount even if files are open.
    #[arg(short, long)]
    pub force: bool,
}

#[derive(Args)]
pub struct PruneArgs {
    /// Remove them and their branches without asking.
    #[arg(long)]
    pub apply: bool,
}

#[derive(Args)]
pub struct LogArgs {
    /// How many, newest first.
    #[arg(short = 'n', long, default_value_t = 20)]
    pub limit: usize,
    /// Every repo clove manages, not just this one.
    #[arg(long)]
    pub all_repos: bool,
}

#[derive(Args)]
pub struct DuArgs {
    /// Every repo clove manages, with the disk they take together.
    #[arg(long, conflicts_with = "inside")]
    pub all_repos: bool,
    /// What a clone holds, by folder and by kind (node_modules, target,
    /// .git...). `golden` reads the golden image, `main` the main checkout.
    #[arg(long, value_name = "CLONE", add = ArgValueCompleter::new(complete::clones))]
    pub inside: Option<String>,
}

#[derive(Args)]
pub struct StatsArgs {
    /// Recent creations listed, newest first.
    #[arg(short = 'n', long, default_value_t = 10)]
    pub limit: usize,
    /// Every repo clove manages, not just this one.
    #[arg(long)]
    pub all_repos: bool,
}

#[derive(Args)]
pub struct SuggestArgs {
    /// A repo clove manages, by name (default: the one you are in).
    #[arg(long, add = ArgValueCompleter::new(complete::repos))]
    pub repo: Option<String>,
    /// Add this suggestion to your config for the repo
    /// (~/.config/clove/repos/<repo>.toml); asks first in a terminal.
    #[arg(long, value_name = "NAME")]
    pub apply: Option<String>,
    /// With --apply: don't ask.
    #[arg(short, long, requires = "apply")]
    pub yes: bool,
}

#[derive(Args)]
pub struct GcArgs {
    /// Remove them (default: only list).
    #[arg(long)]
    pub apply: bool,
}

#[derive(Args)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub action: Option<ConfigAction>,
    /// Write .clove.toml with the current steps so the team can share them.
    #[arg(long)]
    pub write: bool,
    /// Open a config file in $EDITOR, creating it if missing: you (this repo,
    /// only you), team (.clove.toml) or all (every repo, only you).
    #[arg(long, value_enum, num_args = 0..=1, default_missing_value = "you")]
    pub edit: Option<Layer>,
}

#[derive(Args)]
pub struct ReposArgs {
    #[command(subcommand)]
    pub action: Option<ReposAction>,
    /// Instead, git repos on this machine clove doesn't manage yet, most
    /// recently used first (looks in the usual code folders).
    #[arg(long)]
    pub candidates: bool,
}

#[derive(Subcommand)]
pub enum ReposAction {
    /// Move a repo in the list every surface shows (CLI, TUI, app).
    Move {
        /// Its name, or a path in it.
        #[arg(add = ArgValueCompleter::new(complete::repos))]
        repo: String,
        /// Where it goes: 1 is first; past the end is last.
        #[arg(value_parser = clap::value_parser!(u32).range(1..))]
        position: u32,
    },
}

#[derive(Args)]
pub struct SpareArgs {
    /// Detach and delete it instead.
    #[arg(long)]
    pub discard: bool,
}

#[derive(Args)]
pub struct ServiceArgs {
    #[command(subcommand)]
    pub action: ServiceAction,
}

#[derive(Args)]
pub struct MachinesArgs {
    #[command(subcommand)]
    pub action: Option<MachinesAction>,
}

#[derive(Subcommand)]
pub enum MachinesAction {
    /// Add a machine, or change the one with that name.
    Add {
        name: String,
        /// The ssh destination: a Host from ~/.ssh/config, or user@host.
        ssh: String,
        /// clove's path there, when its login shell doesn't find it.
        #[arg(long, value_name = "PATH")]
        clove: Option<String>,
        /// The app's icon for it, e.g. server, laptop, desktop, cloud, home, database.
        #[arg(long)]
        icon: Option<String>,
        /// The app's colour for it: bottle, sage, teal, blue, plum, red, amber, slate.
        #[arg(long)]
        color: Option<String>,
    },
    /// Give a machine another name.
    Rename { name: String, new_name: String },
    /// Forget a machine.
    #[command(visible_alias = "rm")]
    Remove { name: String },
    /// Connect and show the clove version and system it runs.
    Check { name: String },
    /// Install clove's latest release there, in ~/.local/bin, over ssh.
    /// Needs curl or wget there; system packages are `clove on <name> doctor`'s.
    Install { name: String },
}

#[derive(Args)]
pub struct OnArgs {
    /// A name from `clove machines`.
    pub machine: String,
    /// The clove command to run there, with its arguments.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub args: Vec<String>,
}

#[derive(Args)]
pub struct ServeArgs {
    /// Talk over stdin and stdout (the only transport so far).
    #[arg(long, required = true)]
    pub stdio: bool,
}

#[derive(Args)]
pub struct AgentsArgs {
    #[command(subcommand)]
    pub action: AgentsAction,
}

#[derive(Args)]
pub struct HookArgs {
    #[command(subcommand)]
    pub action: HookAction,
}

#[derive(Args)]
pub struct ShellInitArgs {
    /// Default: your $SHELL.
    pub shell: Option<shell::Shell>,
    /// Add the line to ~/.zshrc, ~/.bashrc or fish's config.fish.
    #[arg(long)]
    pub install: bool,
}

#[derive(Args)]
pub struct UpgradeArgs {
    /// Only ask GitHub for the latest release and say.
    #[arg(long)]
    pub check: bool,
    /// A quiet `--check` for the hint other commands print.
    #[arg(long, hide = true, requires = "check")]
    pub background: bool,
    /// From the app: wait for this pid to quit, upgrade, open the app again.
    #[arg(long, hide = true, value_name = "PID")]
    pub relaunch_app: Option<u32>,
    /// With --relaunch-app: only the app; the app already upgraded the CLI.
    #[arg(long, hide = true, requires = "relaunch_app")]
    pub app_only: bool,
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Layer {
    /// ~/.config/clove/config.toml: every repo, only you.
    All = 0,
    /// .clove.toml in the repo: shared with the team.
    Team = 1,
    /// ~/.config/clove/repos/<repo>.toml: this repo, only you.
    You = 2,
}

pub fn layer_is_team(l: Layer) -> bool {
    matches!(l, Layer::Team)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("clove").chain(args.iter().copied()))
    }

    fn cmd(args: &[&str]) -> Cmd {
        parse(args).unwrap().cmd.unwrap()
    }

    #[test]
    fn definitions_are_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn globals_go_anywhere() {
        let cli = parse(&["ls", "--json", "-C", "/w", "-v"]).unwrap();
        assert!(cli.json && cli.verbose);
        assert_eq!(cli.dir.as_deref(), Some(std::path::Path::new("/w")));
        assert!(parse(&[]).unwrap().cmd.is_none());
    }

    #[test]
    fn hook_dir_is_not_dash_c() {
        let cli = parse(&["-C", "/a", "hook", "attention", "--dir", "/b"]).unwrap();
        assert_eq!(cli.dir.as_deref(), Some(std::path::Path::new("/a")));
        let Some(Cmd::Hook(h)) = cli.cmd else { panic!() };
        assert!(
            matches!(h.action, HookAction::Attention { dir: Some(d), .. } if d == std::path::Path::new("/b"))
        );
        let cli = parse(&["hook", "attention", "--dir", "/b"]).unwrap();
        assert!(cli.dir.is_none());
        let cli = parse(&["hook", "check", "--dir", "/b"]).unwrap();
        assert!(cli.dir.is_none());
    }

    #[test]
    fn aliases() {
        assert!(matches!(cmd(&["add", "x"]), Cmd::New(_)));
        assert!(matches!(cmd(&["ls"]), Cmd::List(_)));
        assert!(matches!(cmd(&["rm", "x"]), Cmd::Remove(_)));
        assert!(matches!(cmd(&["mv", "x", "y"]), Cmd::Rename(_)));
        assert!(matches!(cmd(&["exec", "x", "--", "true"]), Cmd::Run(_)));
        assert!(matches!(cmd(&["info"]), Cmd::Status));
        assert!(matches!(cmd(&["ui"]), Cmd::Tui));
    }

    #[test]
    fn rm_fork_flags_conflict() {
        assert!(parse(&["rm", "x", "--with-forks", "--keep-forks"]).is_err());
        assert!(parse(&["rm", "x", "--with-forks"]).is_ok());
        assert!(parse(&["rm"]).is_err(), "a clone or --all");
        assert!(parse(&["rm", "--all", "x"]).is_err());
        assert!(parse(&["rm", "x", "-D", "--keep-branch"]).is_err());
        assert!(parse(&["ls", "--flat"]).is_ok());
    }

    #[test]
    fn new_args() {
        let Cmd::New(a) = cmd(&["new", "feat/x", "-b", "origin/dev", "-x", "claude", "--resume"]) else {
            panic!()
        };
        assert_eq!(a.branch.as_deref(), Some("feat/x"));
        assert_eq!(a.base.as_deref(), Some("origin/dev"));
        assert_eq!(a.exec.unwrap(), ["claude", "--resume"]);
        assert!(parse(&["new", "x", "--detach"]).is_err());
        assert!(parse(&["new", "--fetch", "--no-fetch"]).is_err());
    }

    #[test]
    fn update_flags() {
        let Cmd::Update(a) = cmd(&["update", "--continue"]) else {
            panic!()
        };
        assert!(a.continue_ && a.clones.is_empty());
        assert!(parse(&["update", "--all", "x"]).is_err());
        assert!(parse(&["update", "--merge", "--rebase"]).is_err());
        assert!(parse(&["update", "--continue", "--abort"]).is_err());
        assert!(parse(&["update", "--all", "--resolve"]).is_err());
    }

    #[test]
    fn ps_stop_flags_need_stop() {
        assert!(parse(&["ps", "--pid", "1"]).is_err());
        assert!(parse(&["ps", "--kill"]).is_err());
        let Cmd::Ps(a) = cmd(&["ps", "--stop", "--pid", "1", "--pid", "2", "-y"]) else {
            panic!()
        };
        assert_eq!(a.pids, [1, 2]);
        assert!(a.yes);
    }

    #[test]
    fn sessions_takes_a_clone_or_a_subcommand() {
        let Cmd::Sessions(a) = cmd(&["sessions", "feat-x"]) else {
            panic!()
        };
        assert_eq!(a.clone.as_deref(), Some("feat-x"));
        let Cmd::Sessions(a) = cmd(&["sessions", "show", "abc", "--last", "5"]) else {
            panic!()
        };
        assert!(matches!(a.action, Some(SessionsCmd::Show { last: Some(5), .. })));
        assert!(parse(&["sessions", "x", "--all"]).is_err());
    }

    #[test]
    fn config_layers() {
        let Cmd::Config(a) = cmd(&["config", "--edit"]) else {
            panic!()
        };
        assert!(matches!(a.edit, Some(Layer::You)));
        let Cmd::Config(a) = cmd(&["config", "set", "base", "origin/dev", "--layer", "team"]) else {
            panic!()
        };
        assert!(matches!(
            a.action,
            Some(ConfigAction::Set {
                layer: Layer::Team,
                ..
            })
        ));
        assert!(parse(&["config", "get", "no-such-key"]).is_err());
        assert!(parse(&["config", "--write", "get"]).is_err());
    }

    #[test]
    fn defaults() {
        let Cmd::Log(a) = cmd(&["log"]) else { panic!() };
        assert_eq!(a.limit, 20);
        let Cmd::Stats(a) = cmd(&["stats"]) else { panic!() };
        assert_eq!(a.limit, 10);
        let Cmd::Service(a) = cmd(&["service", "install"]) else {
            panic!()
        };
        assert!(matches!(a.action, ServiceAction::Install { ref every } if every == "4h"));
    }

    #[test]
    fn hidden_flags() {
        assert!(parse(&["upgrade", "--background"]).is_err(), "needs --check");
        assert!(parse(&["upgrade", "--app-only"]).is_err(), "needs --relaunch-app");
        assert!(parse(&["refresh", "--all-repos", "--if-stale", "--prs"]).is_ok());
        assert!(parse(&["checkpoint", "x", "--drop"]).is_err(), "needs a label");
    }

    /// Agents learn clove from `clove guide`; a command missing there is one
    /// they won't use.
    #[test]
    fn the_guide_covers_every_command() {
        let cmd = Cli::command();
        let missing: Vec<String> = cmd
            .get_subcommands()
            .filter(|s| !s.is_hide_set())
            .map(|s| s.get_name().to_string())
            .filter(|n| {
                ![
                    "help",
                    "hook",
                    "shell-init",
                    "tui",
                    "completions",
                    "guide",
                    "agents",
                    "service",
                    "upgrade",
                ]
                .contains(&n.as_str())
            })
            .filter(|n| {
                let aliases: Vec<String> = cmd
                    .find_subcommand(n)
                    .map(|s| s.get_all_aliases().map(str::to_string).collect())
                    .unwrap_or_default();
                !std::iter::once(n.clone())
                    .chain(aliases)
                    .any(|a| clove_core::agents::GUIDE.contains(&format!("clove {a}")))
            })
            .collect();
        assert!(missing.is_empty(), "add to agents::GUIDE: {missing:?}");
    }
}
