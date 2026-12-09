# OpenCode adapter

These are native OpenCode Markdown subagent profiles for the six Metatron Archangels.
The current OpenCode documentation supports project-level `.opencode/agents/<name>.md`
and global `~/.config/opencode/agents/<name>.md` files. Setting `mode: subagent` makes
these profiles callable as child agents. See the official docs:
https://opencode.ai/docs/agents

## Installation

The adapter has a separate installer. It requires an explicit target and never overwrites
existing profile files unless `--replace` is supplied. Existing files are backed up before
replacement.

Project-local (recommended for a versioned project):

```sh
sh adapters/opencode/install.sh --project . --dry-run
sh adapters/opencode/install.sh --project .
```

Global (available across projects):

```sh
sh adapters/opencode/install.sh --global --dry-run
sh adapters/opencode/install.sh --global
```

Use `--replace` only when you intend to replace existing agent definitions. Backups are
stored under `~/.local/state/metatron/opencode-agent-backups/` by default. Set
`METATRON_OPENCODE_BACKUP_ROOT` to change that location. If redistributing the profiles,
include the repository's [MIT notice](../../LICENSE).

Project-local profiles are usually preferable when the role prompts should be versioned
with the project. Global profiles make the same six agents available across projects.
Review existing files before copying; do not overwrite custom agents blindly.

## Optional Community alpha observer

The native profiles are separate from the Linux Rust CLI and local MCP observer.
Installing the profiles does not register an MCP server or automatically dispatch
workers. For the operator-led CLI sequence, see the [Community alpha workflow](../../README.md#community-alpha-operator-led-linux-workflow).

The existing MCP observer takes these arguments:

```text
metatron-mcp <checkpoint-directory> observer <run-id> <backend> <worktree> <sha1|sha256>
```

Use the private checkpoint directory, not the checkpoint file. Use the launch argument
array from `metatron status` JSON, with each argument kept separate. Follow the [trusted launcher requirements](../../crates/metatron-mcp/README.md).
The observer exposes `status` only. Check the installed OpenCode version and verify
its local MCP configuration format in an isolated environment before opting in; no
global or project configuration changes are required for the CLI workflow.

## Permission template

`subagent-permissions.jsonc` is an optional configuration fragment. Merge it into the
existing primary orchestrator agent's `permissions` array. It denies child spawning to the
orchestrator except for the six Archangels. Replace `build` with the actual primary agent
ID that loads Metatron if you use a different orchestrator. Do not replace the entire
OpenCode config with this fragment.

Read-only profiles (URIEL, GABRIEL and RAPHAEL) explicitly deny edit permission. All six
profiles deny recursive subagent spawning. Other permissions continue to follow host
configuration; inspect your existing global/project permission policies before enabling.
