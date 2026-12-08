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
`METATRON_OPENCODE_BACKUP_ROOT` to change that location. Project-local profiles are usually
preferable when the prompts should be versioned with the project.

Project-local profiles are usually preferable when the role prompts should be versioned
with the project. Global profiles make the same six agents available across projects.
Review existing files before copying; do not overwrite custom agents blindly.

## Permission template

`subagent-permissions.jsonc` is an optional configuration fragment. Merge it into the
existing primary orchestrator agent's `permissions` array. It denies child spawning to the
orchestrator except for the six Archangels. Replace `build` with the actual primary agent
ID that loads Metatron if you use a different orchestrator. Do not replace the entire
OpenCode config with this fragment.

Read-only profiles (URIEL, GABRIEL and RAPHAEL) explicitly deny edit permission. All six
profiles deny recursive subagent spawning. Other permissions continue to follow host
configuration; inspect your existing global/project permission policies before enabling.
