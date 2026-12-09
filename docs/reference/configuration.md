# Configuration reference

[← README](../../README.md)

Generated from the source by `CLOVE_BLESS=1 cargo test -p clove-cli reference`; edit the source, not this file. The guide is [configuration.md](../configuration.md).

Keys of `~/.config/clove/config.toml`, `.clove.toml` and `~/.config/clove/repos/<repo>.toml`; later files win. Dotted keys live in a table: `refresh.max_age` is `max_age` under `[refresh]`.

## clones

| Key | Type | Default | Description |
|---|---|---|---|
| `base` | string | per repo | ref new clones branch from, e.g. origin/main |
| `clone_root` | string | per repo | where clones mount; {repo}, {repo_parent} and ~ expand |
| `golden` | `checkout`, `image` | per repo | what clones copy: the main checkout itself (macOS), or a separate golden disk image |
| `image_size` | size (`300G`) | `300G` | maximum size of each image; sparse, only used blocks cost disk |
| `fetch` | bool | `true` | fetch the base ref before creating a clone |
| `fetch_interval` | seconds (`90`, `5m`, `2h`) | `5m` | skip that fetch when the last one is this recent, e.g. 5m |
| `spare` | bool | `true` | keep one clone mounted ahead of time so new skips the mount (macOS) |
| `exec` | `auto`, `direnv`, `mise`, `none` | `auto` | wrap step commands in direnv or mise; auto picks from the repo |
| `env` | table of strings | empty | extra environment for every step and clove run: NAME=value, ... |
| `copy` | list of strings | detected | files only your checkout has, copied into clones; comma separated pathspecs |
| `update.strategy` | `rebase`, `merge` | `rebase` | how clove update brings a clone's branch onto the latest base |
| `update.resolver` | string | `claude` | offered when an update stops on conflicts: run in the clone with a prompt; e.g. claude --model opus, codex; off turns it off |

## steps

| Key | Type | Default | Description |
|---|---|---|---|
| `detect` | bool | `true` | detect steps from repo files when none are configured |
| `nested_installs` | integer | `25` | nested projects with their own lockfile whose installs are warmed, per kind (js, python, go, ...); a kind above it gets none, and init, config, status and doctor name them; 0 turns them off |

## freshness

| Key | Type | Default | Description |
|---|---|---|---|
| `refresh.auto` | bool | `true` | refresh in the background when a new clone finds the image stale |
| `refresh.max_age` | duration (`12h`, `2d`) | `24h` | stale after this long, e.g. 12h, 2d |
| `refresh.max_behind` | integer | `100` | stale when the base is this many commits past the golden commit |

## cleanup

| Key | Type | Default | Description |
|---|---|---|---|
| `prune.auto` | bool | `false` | the service removes clones whose PR merged, once clean and idle for an hour; clove log lists them |
| `trash.keep` | duration (`12h`, `2d`) | `1d` | removed clones stay in the trash this long, restorable with clove restore; 0 deletes them at once |
| `trash.min_free` | size or share (`50G`, `10%`, `0`) | `10%, up to 50G` | below this much free disk the oldest trash goes early: a size (50G) or a share (10%); 0 never |

## agents

| Key | Type | Default | Description |
|---|---|---|---|
| `agents.auto_update` | bool | `true` | after a clove upgrade, refresh the agent setup clove agents install wrote; read from ~/.config/clove/config.toml only |

## `[[step]]` and `[[add_step]]`

`[[step]]` tables replace the detected steps; `[[add_step]]` tables are appended to them. Both take these keys.

| Key | Type | Default | Description |
|---|---|---|---|
| `name` | string | required | names the step in output, stats and `clove doctor` |
| `warm` | string | none | command run in the golden image on init and refresh; may be slow |
| `setup` | string | none | command run in each new clone when a watch path changed; should be incremental |
| `teardown` | string | none | command run in a clone before it is removed, last step first; a failure warns unless `clove rm --strict-teardown` |
| `watch` | list of strings | empty | pathspecs compared between the golden commit and the clone's HEAD; empty means setup always runs |
| `wrap` | bool | `true` | run inside the exec environment (direnv/mise); off for steps that set it up |
| `env` | table of strings | empty | extra environment for this step only |
| `tool` | string | inferred | the toolchain it runs (pnpm, uv, ...): `clove doctor` checks its binary and its hooks apply |
