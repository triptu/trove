# Commands reference

[← README](../../README.md)

Generated from the source by `CLOVE_BLESS=1 cargo test -p clove-cli reference`; edit the source, not this file. The guide is [commands.md](../commands.md).

Copy-on-write git worktrees with dependencies already installed

Global options, accepted by every command:

| Argument | Description |
|---|---|
| `-C <DIR>` | Run as if started in &lt;DIR> |
| `--json` | Machine-readable output on stdout |
| `-v, --verbose` | Show every line of step output |

| Command | Summary |
|---|---|
| [`init`](#clove-init) | Build the golden image: checkout of the base branch, warmed. Shows what it will do and asks first in a terminal |
| [`new`](#clove-new) | Create a clone on a branch (new, local, or from origin) |
| [`list`](#clove-list) | List clones, then the repo's other git worktrees (ones clove didn't make) |
| [`adopt`](#clove-adopt) | Turn a plain git worktree into a clone on the same branch. Uncommitted changes move with it; the worktree is removed (`git worktree remove`) once the clone exists. A locked one is refused |
| [`remove`](#clove-remove) | Remove clones: unmount, move them to the trash (`clove restore` brings one back until `trash.keep` passes) and drop the git registration; --purge deletes at once. A plain git worktree (path or folder name) goes with `git worktree remove`; with uncommitted changes only when --force (they're listed). Locked ones and commits on no branch always stay. The branch goes too unless --keep-branch; one holding unpushed commits the base lacks stays, with a warning |
| [`close`](#clove-close) | Give up on a clone's pull request: close the PR on GitHub (via `gh`), move the clone to the trash, delete its branch, and delete the remote branch if it still points at the clone's commit. A merged or closed PR is left as is; with no PR it does the rest. Refuses uncommitted changes unless --force. Asks first, unless -y |
| [`restore`](#clove-restore) | Bring a removed clone back from the trash at its path, files as they were (uncommitted and ignored ones too) with its checkpoints, registered with git again, its branch recreated if it was deleted. Refuses when the name is taken |
| [`trash`](#clove-trash) | Removed clones that `clove restore` can bring back: name, age, the disk each holds, and how it went. `clove trash empty` deletes them |
| [`rename`](#clove-rename) | Rename a clone: its folder, mount point and git registration move to the new name. The branch follows when it was named after the clone and never pushed. Refuses while processes use the clone (they would lose their working directory), unless --force |
| [`group`](#clove-group) | File clones under a group (`clove group feat-a feat-b billing`), take them out with --clear, or rename, recolour or dissolve a group. Groups are yours: kept under ~/.clove, not in the repo. A clone is in one group at most; its forks join it. With one clone, shows its group |
| [`groups`](#clove-groups) | The repo's groups with their clones, then groups worth making: ungrouped clones whose branches share a word (`feat/billing-retry`, `fix/billing-rounding`), with the command that files them |
| [`cd`](#clove-cd) | Change directory to a clone (needs shell integration). No argument: the main checkout |
| [`path`](#clove-path) | Print a clone's worktree path, mounting it if needed |
| [`env`](#clove-env) | Print the environment clove's commands get in a clone (CLOVE_CLONE, CLOVE_PORT_OFFSET, ...) as `export` lines: `eval "$(clove env)"` |
| [`diff`](#clove-diff) | A clone's changes against its base: committed, staged, unstaged and untracked. Pages the patch in a terminal; `--stat` counts per file |
| [`run`](#clove-run) | Run a command inside a clone, in its dev environment (direnv/mise) |
| [`refresh`](#clove-refresh) | Update the golden image to the latest base. Existing clones are untouched |
| [`setup`](#clove-setup) | Re-sync a clone after its branch moved: copy local files, rerun changed setup steps |
| [`update`](#clove-update) | Bring clones up to the latest base: fetch it, rebase onto it (or merge), then rerun the setup steps whose inputs changed. Stops on conflicts with the files listed; --continue or --abort after |
| [`checkpoint`](#clove-checkpoint) | Freeze a clone as it is now (files, ignored ones too, index, HEAD) in about a second. `clove rewind` puts it back |
| [`checkpoints`](#clove-checkpoints) | List a clone's checkpoints: name, age, and the disk only each one holds |
| [`rewind`](#clove-rewind) | Put a clone back to a checkpoint: files, index, HEAD, and its branch. The state it replaces is kept as `before-rewind` |
| [`fork`](#clove-fork) | New clones copied from another clone as it is now, uncommitted work included, each on its own branch (default &lt;branch>-&lt;suffix>: the name minus the source clone's name prefix) |
| [`ps`](#clove-ps) | Processes using clones: pid, program, the app they run under (a terminal, an editor, an agent in between), ports, age. --stop ends them; never clove itself or the shell running it |
| [`prs`](#clove-prs) | PRs of clones (open, merged or closed) and what needs attention on the open ones: failing checks, review asking for changes or open threads, merge conflicts. Read from the PR watcher's cache; with the agent session linked to each clone |
| [`sessions`](#clove-sessions) | Coding-agent sessions (Claude Code and its subagents, Codex, pi, Antigravity) linked to clones: the ones that made a clone, ran in it, ran on its branch, or named it in tool calls. Read from the agents' own logs (the last 30 days, CLOVE_SESSIONS_DAYS); nothing leaves the machine |
| [`status`](#clove-status) | Golden image and clone summary for this repo |
| [`mount`](#clove-mount) | Mount clones (after a reboot). No argument: all of them |
| [`unmount`](#clove-unmount) | Unmount clones without deleting them. No argument: all of them |
| [`doctor`](#clove-doctor) | Check the machine and repo setup |
| [`prune`](#clove-prune) | Remove clones whose pull request is merged (asks GitHub through `gh`), and plain git worktrees whose PR is merged and that are clean and unlocked. Lists them unless --apply, or you confirm the prompt |
| [`log`](#clove-log) | Clones and worktrees clove removed: when, by what (rm, prune, auto-prune, Claude Code, OpenCode), why, and how to get the branch back. Codex and Pi use the regular clove commands |
| [`stats`](#clove-stats) | How fast clones come: median and p90, where the time goes, which clones reran setup, golden image builds, and the recent creations |
| [`du`](#clove-du) | Disk this repo's clove state takes, blocks clones share counted once |
| [`suggest`](#clove-suggest) | Setup steps to add, learned from the agent sessions that ran in this repo's clones: installs, builds and codegen agents ran by hand in 2 clones or more, each with its evidence and an `[[add_step]]` to paste. Reads the agents' logs on this machine; writes nothing unless --apply |
| [`gc`](#clove-gc) | Find leftovers from interrupted operations |
| [`config`](#clove-config) | Show the resolved config and where it comes from, or edit one layer |
| [`repos`](#clove-repos) | Every repo clove manages: clones, golden image state, merged clones |
| [`deinit`](#clove-deinit) | Delete the golden image and clove's state for this repo |
| [`service`](#clove-service) | Background agents: remount clones at login, keep golden images fresh |
| [`agents`](#clove-agents) | Teach Claude Code, Codex, OpenCode and Pi to use clove: skills, global instructions, and hooks or extensions where supported |
| [`guide`](#clove-guide) | How to use clove, written for coding agents (what `clove agents install` points them to) |
| [`hook`](#clove-hook) | Hooks for Claude Code, OpenCode and Pi. Codex uses instructions only |
| [`shell-init`](#clove-shell-init) | Shell integration (cd into clones, completions). `--install` adds it to your rc file; without it, prints the code for `eval "$(clove shell-init zsh)"` |
| [`tui`](#clove-tui) | Terminal UI: repos, clones, live progress. Bare `clove` opens it too |
| [`machines`](#clove-machines) | Other computers you run clove on over SSH, for `clove on` and the app |
| [`on`](#clove-on) | Run clove on another machine over SSH: `clove on lab ls`. No command opens its TUI |
| [`serve`](#clove-serve) | Answer clove's desktop app on another computer: one JSON request per line on stdin, replies and events on stdout. The app starts it over ssh |
| [`upgrade`](#clove-upgrade) | Upgrade clove (and the app) with Homebrew, then restart the service. Other installs get the download link |

## clove init

Build the golden image: checkout of the base branch, warmed. Shows what it will do and asks first in a terminal

```
trove init [OPTIONS]
```

| Argument | Description |
|---|---|
| `-y, --yes` | Don't ask; start right away |

## clove new

Alias: `add`

Create a clone on a branch (new, local, or from origin)

```
trove new [OPTIONS] [BRANCH]
```

| Argument | Description |
|---|---|
| `<BRANCH>` | Branch to check out. Created from --base if it does not exist. `pr:123` checks out a pull request. Omit for a generated name |
| `-b, --base <BASE>` | Start point for a new branch |
| `-n, --name <NAME>` | Clone name (default: branch with / turned into -) |
| `--detach` | Detached HEAD at --base, no branch |
| `--no-setup` | Skip setup steps |
| `--no-fetch` | Do not fetch the base first |
| `--fetch` | Fetch the base even if the repo was fetched recently |
| `--no-cd` | Stay in the current directory (with shell integration, `new` cds by default) |
| `-x, --exec <CMD>` | Run this command in the clone afterwards, e.g. `-x claude` |
| `-g, --group <GROUP>` | File it under this group (see `clove group`) |

## clove list

Alias: `ls`

List clones, then the repo's other git worktrees (ones clove didn't make)

```
trove list [OPTIONS]
```

| Argument | Description |
|---|---|
| `--fast` | Skip git status (faster with many clones) |
| `--worktrees` | Only the plain git worktrees. With --json, their list (plain `ls --json` stays the clones' list) |
| `--flat` | One flat list: forks not drawn as a tree under their parent |
| `-g, --group <GROUP>` | Only the clones in this group |

## clove adopt

Turn a plain git worktree into a clone on the same branch. Uncommitted changes move with it; the worktree is removed (`git worktree remove`) once the clone exists. A locked one is refused

```
trove adopt [OPTIONS] <WORKTREE>
```

| Argument | Description |
|---|---|
| `<WORKTREE>` | Path, folder name or branch of the worktree |
| `-n, --name <NAME>` | Clone name (default: the branch with / turned into -) |
| `--no-setup` | Skip setup steps |
| `--no-cd` | Stay in the current directory (with shell integration, adopt cds by default) |
| `--in-place` | Keep the worktree's path and name: the clone takes its place, detached ones included, with uncommitted changes and ignored files that aren't build output. Refused while a process works inside it |

## clove remove

Alias: `rm`

Remove clones: unmount, move them to the trash (`clove restore` brings one back until `trash.keep` passes) and drop the git registration; --purge deletes at once. A plain git worktree (path or folder name) goes with `git worktree remove`; with uncommitted changes only when --force (they're listed). Locked ones and commits on no branch always stay. The branch goes too unless --keep-branch; one holding unpushed commits the base lacks stays, with a warning

```
trove remove [OPTIONS] [CLONES]...
```

| Argument | Description |
|---|---|
| `<CLONES>...` |  |
| `--all` | Every clone of this repo |
| `-f, --force` | Remove even with uncommitted changes, and force-unmount busy volumes. A clone's changes go to the trash with it (`clove restore` brings them back); --purge or `trash.keep = "0"` deletes them. A plain git worktree's changes are discarded |
| `--keep-branch` | Keep the branch. By default it goes, unless it holds commits that are neither in the base nor pushed: then it stays, with a warning |
| `--unlock` | Plain git worktrees: lift a `git worktree lock` to remove it (the lock goes back if removal fails) |
| `--with-forks` | A clone with forks: remove its forks too (deepest first). Without this or --keep-forks, a terminal asks; a script or --json is refused |
| `--keep-forks` | A clone with forks: remove only it; its forks stay, as clones of the image |
| `--no-teardown` | Skip the steps' teardown commands |
| `--strict-teardown` | Keep the clone when a teardown command fails (by default it warns and the removal goes on) |
| `--purge` | Delete for good instead of moving to the trash |

## clove close

Give up on a clone's pull request: close the PR on GitHub (via `gh`), move the clone to the trash, delete its branch, and delete the remote branch if it still points at the clone's commit. A merged or closed PR is left as is; with no PR it does the rest. Refuses uncommitted changes unless --force. Asks first, unless -y

```
trove close [OPTIONS] <CLONE>
```

| Argument | Description |
|---|---|
| `<CLONE>` |  |
| `--keep-remote` | Leave the branch on the remote |
| `--comment <TEXT>` | Comment posted on the PR as it closes |
| `-f, --force` | Close even with uncommitted changes: they go to the trash with the clone |
| `-y, --yes` | Don't ask; needed without a terminal, and with --json |

## clove restore

Bring a removed clone back from the trash at its path, files as they were (uncommitted and ignored ones too) with its checkpoints, registered with git again, its branch recreated if it was deleted. Refuses when the name is taken

```
trove restore [OPTIONS] <CLONE>
```

| Argument | Description |
|---|---|
| `<CLONE>` | Clone name (its newest entry), branch or trash entry id |
| `--as <NAME>` | Come back under this name, when the old one is taken now |

## clove trash

Removed clones that `clove restore` can bring back: name, age, the disk each holds, and how it went. `clove trash empty` deletes them

```
trove trash [OPTIONS]
trove trash <COMMAND>
```

## clove trash empty

Delete removed clones for good: these entries (names or ids), else every one, or those older than --older-than

```
trove trash empty [OPTIONS] [ENTRIES]...
```

| Argument | Description |
|---|---|
| `<ENTRIES>...` |  |
| `--older-than <AGE>` | Only entries removed longer ago than this, e.g. 2d, 12h |

## clove rename

Alias: `mv`

Rename a clone: its folder, mount point and git registration move to the new name. The branch follows when it was named after the clone and never pushed. Refuses while processes use the clone (they would lose their working directory), unless --force

```
trove rename [OPTIONS] <CLONE> <NEW_NAME>
```

| Argument | Description |
|---|---|
| `<CLONE>` |  |
| `<NEW_NAME>` | New name (`/` and other characters become `-`, as with `new --name`) |
| `--branch <BRANCH>` | Rename the branch to this, even if it was pushed |
| `--keep-branch` | Leave the branch alone |
| `-f, --force` | Rename even while processes use the clone |

## clove group

File clones under a group (`clove group feat-a feat-b billing`), take them out with --clear, or rename, recolour or dissolve a group. Groups are yours: kept under ~/.clove, not in the repo. A clone is in one group at most; its forks join it. With one clone, shows its group

```
clove group <CLONE>... <GROUP> [--with-forks]
clove group <CLONE>... --clear [--with-forks]
clove group <CLONE>
clove group --rename <OLD> <NEW>
clove group --color <GROUP> <COLOR>
clove group --ungroup <GROUP>
```

| Argument | Description |
|---|---|
| `<NAME>...` | Clones, then the group to file them under. With --clear, only clones |
| `--clear` | Take the clones out of their group |
| `--with-forks` | Move the clones' forks (at any depth) with them. Without it, forks stay in their groups |
| `--rename <OLD> <NEW>` | Rename a group; its clones move with it (into NEW if it exists) |
| `--color <GROUP> <COLOR>` | Pick a group's colour: bottle, sage, teal, blue, plum, red, amber or slate |
| `--ungroup <GROUP>` | Take every clone out of a group, which then no longer exists. The clones stay |

## clove groups

The repo's groups with their clones, then groups worth making: ungrouped clones whose branches share a word (`feat/billing-retry`, `fix/billing-rounding`), with the command that files them

```
trove groups [OPTIONS]
```

## clove cd

Change directory to a clone (needs shell integration). No argument: the main checkout

```
trove cd [OPTIONS] [CLONE]
```

| Argument | Description |
|---|---|
| `<CLONE>` |  |

## clove path

Print a clone's worktree path, mounting it if needed

```
trove path [OPTIONS] <CLONE>
```

| Argument | Description |
|---|---|
| `<CLONE>` |  |

## clove env

Print the environment clove's commands get in a clone (CLOVE_CLONE, CLOVE_PORT_OFFSET, ...) as `export` lines: `eval "$(clove env)"`

```
trove env [OPTIONS] [CLONE]
```

| Argument | Description |
|---|---|
| `<CLONE>` | Default: the clone the current directory is in |

## clove diff

A clone's changes against its base: committed, staged, unstaged and untracked. Pages the patch in a terminal; `--stat` counts per file

```
trove diff [OPTIONS] [CLONE]
```

| Argument | Description |
|---|---|
| `<CLONE>` | The clone (default: the one you are in) |
| `--stat` | Changed lines per file instead of the patch |
| `--packages` | Counts per package (the nearest package.json, Cargo.toml, go.mod…) |

## clove run

Alias: `exec`

Run a command inside a clone, in its dev environment (direnv/mise)

```
trove run [OPTIONS] <CLONE> -- <COMMAND>...
```

| Argument | Description |
|---|---|
| `<CLONE>` |  |
| `<COMMAND>...` | Command and arguments |

## clove refresh

Update the golden image to the latest base. Existing clones are untouched

```
trove refresh [OPTIONS]
```

| Argument | Description |
|---|---|
| `--all-repos` | Every repo clove knows about (used by the service) |
| `--if-stale` | Only if stale: a step's inputs changed on the base, or past [refresh] max_age / max_behind |
| `--full` | Rerun every warm step, not only those whose inputs changed |
| `--cancel` | Stop the refresh running now (the service's, or another terminal's); the current image stays |
| `--follow` | Follow the refresh running now (the service's, or another terminal's), step by step, until it ends |

## clove setup

Re-sync a clone after its branch moved: copy local files, rerun changed setup steps

```
trove setup [OPTIONS] [CLONE]
```

| Argument | Description |
|---|---|
| `<CLONE>` | Clone (default: the one you are in) |
| `--all` | Rerun every setup step |

## clove update

Bring clones up to the latest base: fetch it, rebase onto it (or merge), then rerun the setup steps whose inputs changed. Stops on conflicts with the files listed; --continue or --abort after

```
trove update [OPTIONS] [CLONES]...
```

| Argument | Description |
|---|---|
| `<CLONES>...` | Clones (default: the one you are in) |
| `--all` | Every clone of this repo; one with a conflict doesn't stop the others |
| `--merge` | Merge the base instead of rebasing (default: the `update.strategy` setting) |
| `--rebase` | Rebase onto the base (overrides `update.strategy = "merge"`) |
| `--autostash` | Set uncommitted changes aside and reapply them after |
| `--continue` | After fixing and `git add`-ing the conflicts: finish the update |
| `--abort` | Undo a stopped update: the branch goes back to where it was |
| `--no-fetch` | Use the base as last fetched |
| `--resolve` | On conflicts, start the resolver (`update.resolver`, claude by default) without asking; on a clone already stopped, start it now |

## clove checkpoint

Freeze a clone as it is now (files, ignored ones too, index, HEAD) in about a second. `clove rewind` puts it back

```
trove checkpoint [OPTIONS] <CLONE> [LABEL]
```

| Argument | Description |
|---|---|
| `<CLONE>` | Clone (`.` for the one you are in) |
| `<LABEL>` | Name for it (default: cp-1, cp-2, ...) |
| `--drop` | Delete checkpoint &lt;LABEL> instead |

## clove checkpoints

List a clone's checkpoints: name, age, and the disk only each one holds

```
trove checkpoints [OPTIONS] [CLONE]
```

| Argument | Description |
|---|---|
| `<CLONE>` | Clone (default: the one you are in) |

## clove rewind

Put a clone back to a checkpoint: files, index, HEAD, and its branch. The state it replaces is kept as `before-rewind`

```
trove rewind [OPTIONS] <CLONE> [LABEL]
```

| Argument | Description |
|---|---|
| `<CLONE>` | Clone (`.` for the one you are in) |
| `<LABEL>` | Checkpoint (default: the newest you made) |
| `-f, --force` | Unmount even if processes have files open in the clone |
| `--no-save` | Don't keep the replaced state as `before-rewind` |

## clove fork

New clones copied from another clone as it is now, uncommitted work included, each on its own branch (default <branch>-<suffix>: the name minus the source clone's name prefix)

```
trove fork [OPTIONS] <CLONE> <NAMES>...
```

| Argument | Description |
|---|---|
| `<CLONE>` | Clone to copy (`.` for the one you are in) |
| `<NAMES>...` | Names of the new clones |
| `-b, --branch <BRANCH>` | Branch for the fork (one fork only) |
| `--detach` | Detached HEAD at the source's commit instead of a branch |

## clove ps

Processes using clones: pid, program, the app they run under (a terminal, an editor, an agent in between), ports, age. --stop ends them; never clove itself or the shell running it

```
trove ps [OPTIONS] [CLONES]...
```

| Argument | Description |
|---|---|
| `<CLONES>...` | Clones (default: the one you are in; outside one, every clone) |
| `--all` | Every clone of this repo |
| `--stop` | Stop them: SIGHUP for shells, SIGTERM for the rest. Asks first in a terminal |
| `--pid <PID>` | With --stop: only these pids |
| `--kill` | With --stop: SIGKILL what still runs after 3s |
| `-y, --yes` | With --stop: don't ask |

## clove prs

PRs of clones (open, merged or closed) and what needs attention on the open ones: failing checks, review asking for changes or open threads, merge conflicts. Read from the PR watcher's cache; with the agent session linked to each clone

```
trove prs [OPTIONS]
```

| Argument | Description |
|---|---|
| `--all` | Every repo clove manages (default: this one; outside a repo, all) |

## clove sessions

Coding-agent sessions (Claude Code and its subagents, Codex, pi, Antigravity) linked to clones: the ones that made a clone, ran in it, ran on its branch, or named it in tool calls. Read from the agents' own logs (the last 30 days, CLOVE_SESSIONS_DAYS); nothing leaves the machine

```
trove sessions [OPTIONS] [CLONE]
trove sessions <COMMAND>
```

| Argument | Description |
|---|---|
| `<CLONE>` | Clone (default: the one you are in; outside one, every clone) |
| `--all` | Every clone of this repo |

## clove sessions show

Print a session's conversation: prompts, answers, tool calls and their results (clipped). Takes an id or a unique prefix of one

```
trove sessions show [OPTIONS] <ID>
```

| Argument | Description |
|---|---|
| `<ID>` |  |
| `--last <N>` | Only the last N items: prompts, answers, tool calls, notes |
| `--full` | Tool results and thinking in full (as far as clove keeps them) |

## clove sessions resume

Rejoin a session: its agent's resume command, in the folder it ran in (mounting the clone if needed). Refuses while it still runs

```
trove sessions resume [OPTIONS] <ID>
```

| Argument | Description |
|---|---|
| `<ID>` |  |
| `--dry-run` | Print the command instead of running it |

## clove status

Alias: `info`

Golden image and clone summary for this repo

```
trove status [OPTIONS]
```

## clove mount

Mount clones (after a reboot). No argument: all of them

```
trove mount [OPTIONS] [CLONES]...
```

| Argument | Description |
|---|---|
| `<CLONES>...` |  |
| `--all-repos` | Every repo clove knows about |

## clove unmount

Unmount clones without deleting them. No argument: all of them

```
trove unmount [OPTIONS] [CLONES]...
```

| Argument | Description |
|---|---|
| `<CLONES>...` |  |
| `-f, --force` | Unmount even if files are open |

## clove doctor

Check the machine and repo setup

```
trove doctor [OPTIONS]
```

## clove prune

Remove clones whose pull request is merged (asks GitHub through `gh`), and plain git worktrees whose PR is merged and that are clean and unlocked. Lists them unless --apply, or you confirm the prompt

```
trove prune [OPTIONS]
```

| Argument | Description |
|---|---|
| `--apply` | Remove them and their branches without asking |

## clove log

Clones and worktrees clove removed: when, by what (rm, prune, auto-prune, Claude Code, OpenCode), why, and how to get the branch back. Codex and Pi use the regular clove commands

```
trove log [OPTIONS]
```

| Argument | Description |
|---|---|
| `-n, --limit <LIMIT>` | How many, newest first. Default: `20` |
| `--all-repos` | Every repo clove manages, not just this one |

## clove stats

How fast clones come: median and p90, where the time goes, which clones reran setup, golden image builds, and the recent creations

```
trove stats [OPTIONS]
```

| Argument | Description |
|---|---|
| `-n, --limit <LIMIT>` | Recent creations listed, newest first. Default: `10` |
| `--all-repos` | Every repo clove manages, not just this one |

## clove du

Disk this repo's clove state takes, blocks clones share counted once.

One row each for the golden image, each clone (its own bytes, what it shares with the golden image, its checkpoints), the spare, the trash, state and logs, with what removing each would free. --inside shows what a clone holds, by folder.

```
trove du [OPTIONS]
```

| Argument | Description |
|---|---|
| `--all-repos` | Every repo clove manages, with the disk they take together |
| `--inside <CLONE>` | What a clone holds, by folder and by kind (node_modules, target, .git...). `golden` reads the golden image, `main` the main checkout |

## clove suggest

Setup steps to add, learned from the agent sessions that ran in this repo's clones: installs, builds and codegen agents ran by hand in 2 clones or more, each with its evidence and an `[[add_step]]` to paste. Reads the agents' logs on this machine; writes nothing unless --apply

```
trove suggest [OPTIONS]
```

| Argument | Description |
|---|---|
| `--repo <REPO>` | A repo clove manages, by name (default: the one you are in) |
| `--apply <NAME>` | Add this suggestion to your config for the repo (~/.config/clove/repos/&lt;repo>.toml); asks first in a terminal |
| `-y, --yes` | With --apply: don't ask |

## clove gc

Find leftovers from interrupted operations

```
trove gc [OPTIONS]
```

| Argument | Description |
|---|---|
| `--apply` | Remove them (default: only list) |

## clove config

Show the resolved config and where it comes from, or edit one layer

```
trove config [OPTIONS]
trove config <COMMAND>
```

| Argument | Description |
|---|---|
| `--write` | Write .clove.toml with the current steps so the team can share them |
| `--edit <EDIT>` | Open a config file in $EDITOR, creating it if missing: you (this repo, only you), team (.clove.toml) or all (every repo, only you). One of `all`, `team`, `you` |

## clove config get

Show each setting, its value and the file it comes from (or one value)

```
trove config get [OPTIONS] [KEY]
```

| Argument | Description |
|---|---|
| `<KEY>` | One of `base`, `clone_root`, `golden`, `image_size`, `fetch`, `fetch_interval`, `spare`, `exec`, `env`, `copy`, `detect`, `nested_installs`, `refresh.auto`, `refresh.max_age`, `refresh.max_behind`, `prune.auto`, `trash.keep`, `trash.min_free`, `update.strategy`, `update.resolver`, `agents.auto_update` |

## clove config set

Set one setting in one config file, keeping the rest of the file as is

```
trove config set [OPTIONS] <KEY> <VALUE>
```

| Argument | Description |
|---|---|
| `<KEY>` | One of `base`, `clone_root`, `golden`, `image_size`, `fetch`, `fetch_interval`, `spare`, `exec`, `env`, `copy`, `detect`, `nested_installs`, `refresh.auto`, `refresh.max_age`, `refresh.max_behind`, `prune.auto`, `trash.keep`, `trash.min_free`, `update.strategy`, `update.resolver`, `agents.auto_update` |
| `<VALUE>` |  |
| `--layer <LAYER>` | Which file: you (this repo, only you), team (.clove.toml) or all (every repo, only you). Default: `you`. One of `all`, `team`, `you` |

## clove config unset

Remove a setting from one config file so a lower layer or the default applies

```
trove config unset [OPTIONS] <KEY>
```

| Argument | Description |
|---|---|
| `<KEY>` | One of `base`, `clone_root`, `golden`, `image_size`, `fetch`, `fetch_interval`, `spare`, `exec`, `env`, `copy`, `detect`, `nested_installs`, `refresh.auto`, `refresh.max_age`, `refresh.max_behind`, `prune.auto`, `trash.keep`, `trash.min_free`, `update.strategy`, `update.resolver`, `agents.auto_update` |
| `--layer <LAYER>` | Default: `you`. One of `all`, `team`, `you` |

## clove repos

Every repo clove manages: clones, golden image state, merged clones

```
trove repos [OPTIONS]
trove repos <COMMAND>
```

| Argument | Description |
|---|---|
| `--candidates` | Instead, git repos on this machine clove doesn't manage yet, most recently used first (looks in the usual code folders) |

## clove repos move

Move a repo in the list every surface shows (CLI, TUI, app)

```
trove repos move [OPTIONS] <REPO> <POSITION>
```

| Argument | Description |
|---|---|
| `<REPO>` | Its name, or a path in it |
| `<POSITION>` | Where it goes: 1 is first; past the end is last |

## clove deinit

Delete the golden image and clove's state for this repo

```
trove deinit [OPTIONS]
```

| Argument | Description |
|---|---|
| `--all` | Stop using clove on this repo in one go: remove every clone (running its teardown), empty the repo's trash, then deinit. The checkout, its branches and .clove.toml stay. Refuses while a clone has uncommitted changes, unpushed commits or processes using it, unless --force |
| `-f, --force` | With --all: go ahead anyway. Uncommitted changes are deleted for good (not trashed), commits stay on their branches, busy volumes are unmounted from under their processes |

## clove service

Background agents: remount clones at login, keep golden images fresh

```
trove service [OPTIONS] <COMMAND>
```

## clove service install

Install the agents: launchd on macOS, systemd user units on Linux

```
trove service install [OPTIONS]
```

| Argument | Description |
|---|---|
| `--every <EVERY>` | Fallback check for repos nobody fetches in, e.g. 1h, 4h. Fetches and pulls trigger a check right away. Default: `4h` |

## clove service uninstall

Remove the agents: launchd on macOS, systemd user units on Linux

```
trove service uninstall [OPTIONS]
```

## clove service status

Show whether the agents are installed

```
trove service status [OPTIONS]
```

## clove agents

Teach Claude Code, Codex, OpenCode and Pi to use clove: skills, global instructions, and hooks or extensions where supported

```
trove agents [OPTIONS] <COMMAND>
```

## clove agents install

Write the skill, instructions and hooks. Running it again updates them

```
trove agents install [OPTIONS]
```

## clove agents remove

Take out everything `install` wrote, leaving the rest of each file as it was

```
trove agents remove [OPTIONS]
```

## clove agents status

What is installed where

```
trove agents status [OPTIONS]
```

## clove guide

How to use clove, written for coding agents (what `clove agents install` points them to)

```
trove guide [OPTIONS]
```

## clove hook

Hooks for Claude Code, OpenCode and Pi. Codex uses instructions only

```
trove hook [OPTIONS] <COMMAND>
```

## clove hook claude

Print the settings.json block that makes Claude Code use clove for worktrees

```
trove hook claude [OPTIONS]
```

## clove hook opencode

Print the OpenCode plugin (worktree strategy and context hint)

```
trove hook opencode [OPTIONS]
```

## clove hook pi

Print the Pi extension (managed-repo prompt hint)

```
trove hook pi [OPTIONS]
```

## clove hook worktree-create

Claude Code WorktreeCreate hook: JSON on stdin, prints the clone path

```
trove hook worktree-create [OPTIONS]
```

## clove hook worktree-remove

Claude Code WorktreeRemove hook: JSON on stdin with worktree_path

```
trove hook worktree-remove [OPTIONS]
```

## clove hook opencode-worktree-create

OpenCode worktree create: JSON on stdin; prints the resulting directory as JSON

```
trove hook opencode-worktree-create [OPTIONS]
```

## clove hook opencode-worktree-remove

OpenCode worktree remove: JSON on stdin with directory and force

```
trove hook opencode-worktree-remove [OPTIONS]
```

## clove hook opencode-worktree-list

OpenCode worktree list: JSON on stdin; prints clove's worktree inventory as JSON

```
trove hook opencode-worktree-list [OPTIONS]
```

## clove hook attention

Claude Code UserPromptSubmit/PostToolUse hook: when the PR of the clone the agent is in, or of a clone its session made, needs attention or was merged or closed, and the agent wasn't told yet, prints context for it. Reads clove's PR cache and removal log only

```
trove hook attention [OPTIONS]
```

| Argument | Description |
|---|---|
| `--agent <AGENT>` | Who is told: claude (hook JSON on stdin and out) or pi (plain text). Default: `claude` |
| `--dir <DIR>` | Folder the agent works in (default: the hook input's cwd, else this one) |
| `--session <SESSION>` | The agent's session id (default: the hook input's session_id), so it also hears about the clones it made |

## clove shell-init

Shell integration (cd into clones, completions). `--install` adds it to your rc file; without it, prints the code for `eval "$(clove shell-init zsh)"`

```
trove shell-init [OPTIONS] [SHELL]
```

| Argument | Description |
|---|---|
| `<SHELL>` | Default: your $SHELL. One of `zsh`, `bash`, `fish` |
| `--install` | Add the line to ~/.zshrc, ~/.bashrc or fish's config.fish |

## clove tui

Terminal UI: repos, clones, live progress. Bare `clove` opens it too

```
trove tui [OPTIONS]
```

## clove machines

Other computers you run clove on over SSH, for `clove on` and the app

```
trove machines [OPTIONS]
trove machines <COMMAND>
```

## clove machines add

Add a machine, or change the one with that name

```
trove machines add [OPTIONS] <NAME> <SSH>
```

| Argument | Description |
|---|---|
| `<NAME>` |  |
| `<SSH>` | The ssh destination: a Host from ~/.ssh/config, or user@host |
| `--clove <PATH>` | clove's path there, when its login shell doesn't find it |
| `--icon <ICON>` | The app's icon for it, e.g. server, laptop, desktop, cloud, home, database |
| `--color <COLOR>` | The app's colour for it: bottle, sage, teal, blue, plum, red, amber, slate |

## clove machines rename

Give a machine another name

```
trove machines rename [OPTIONS] <NAME> <NEW_NAME>
```

| Argument | Description |
|---|---|
| `<NAME>` |  |
| `<NEW_NAME>` |  |

## clove machines remove

Alias: `rm`

Forget a machine

```
trove machines remove [OPTIONS] <NAME>
```

| Argument | Description |
|---|---|
| `<NAME>` |  |

## clove machines check

Connect and show the clove version and system it runs

```
trove machines check [OPTIONS] <NAME>
```

| Argument | Description |
|---|---|
| `<NAME>` |  |

## clove machines install

Install clove's latest release there, in ~/.local/bin, over ssh. Needs curl or wget there; system packages are `clove on <name> doctor`'s

```
trove machines install [OPTIONS] <NAME>
```

| Argument | Description |
|---|---|
| `<NAME>` |  |

## clove on

Run clove on another machine over SSH: `clove on lab ls`. No command opens its TUI

```
trove on [OPTIONS] <MACHINE> [ARGS]...
```

| Argument | Description |
|---|---|
| `<MACHINE>` | A name from `clove machines` |
| `<ARGS>...` | The clove command to run there, with its arguments |

## clove serve

Answer clove's desktop app on another computer: one JSON request per line on stdin, replies and events on stdout. The app starts it over ssh

```
trove serve [OPTIONS] --stdio
```

| Argument | Description |
|---|---|
| `--stdio` | Talk over stdin and stdout (the only transport so far) |

## clove upgrade

Upgrade clove (and the app) with Homebrew, then restart the service. Other installs get the download link

```
trove upgrade [OPTIONS]
```

| Argument | Description |
|---|---|
| `--check` | Only ask GitHub for the latest release and say |
