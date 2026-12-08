# Metatron 3.0.0

**Metatron is a role-routed multi-agent orchestration skill.** It coordinates six specialist
Archangels, installed skills, dependency-aware task plans, bounded parallel execution and
independent verification. Metatron is the sole conductor; it is not a seventh worker.

## The Archangels

| Operational role | Archangel | Responsibility |
|---|---|---|
| SCOUT | **URIEL** | Research, requirements, codebase discovery and evidence |
| VISIONARY | **JOPHIEL** | UI/UX direction, visual systems and interaction contracts |
| ARCHITECT | **RAZIEL** | System architecture, interfaces, data flow and task decomposition |
| FORGE | **MICHAEL** | Bounded implementation, tests and approved fixes |
| ORACLE | **GABRIEL** | Independent inspection of the real rendered user experience |
| SENTINEL | **RAPHAEL** | Independent technical, security and regression review |

**METATRON** is the conductor and highest-level coordinating identity in this naming
scheme. RAZIEL is the ARCHITECT worker; the two are intentionally distinct. The names are
operational codenames, not a claim that every religious tradition uses one identical hierarchy.

## Role routing

- **URIEL** is activated when material facts are unknown: unfamiliar repositories, unclear
  requirements, external research, changing dependencies, uncertain root causes or reverse
  engineering. Skip when the needed context is already known.
- **JOPHIEL** is activated when a user-facing experience needs a design decision: new screens,
  redesigns, design systems, complex flows or substantial responsive changes. Skip backend,
  API and CLI-only work and mechanical visual fixes with a known target.
- **RAZIEL** is activated for non-trivial architecture: module boundaries, APIs, schemas,
  data flow, migrations, concurrency, security/performance constraints or dependent workstreams.
  Skip routine localized changes.
- **MICHAEL** is activated when an authorized artifact must be changed. He receives exact
  paths, accepted contracts and checks. He does not define the design or review his own work.
- **GABRIEL** is activated after UI changes are integrated and the real application can be
  rendered. He checks workflows, viewports, focus and accessibility. Backend-only work is
  excluded; static source inspection is not visual proof.
- **RAPHAEL** is activated for independent technical review after integration, especially
  multi-agent changes, auth/security, data, migrations, critical paths and release gates.
  He inspects actual diffs and evidence; he does not fix the code under review.

The complete activation matrix, exclusions and scenario combinations live in
`metatron/references/routing.md`.

## Typical flows

```text
Backend feature:
URIEL (if discovery needed) -> RAZIEL (if contracts are non-trivial) -> MICHAEL -> RAPHAEL

New user-facing feature:
URIEL (if needed) -> [RAZIEL + JOPHIEL] -> MICHAEL -> [GABRIEL + RAPHAEL]

UI defect with known intended behavior:
URIEL (if root cause unclear) -> MICHAEL -> GABRIEL + RAPHAEL

Major redesign:
URIEL (if needed) -> [JOPHIEL + RAZIEL] -> MICHAEL -> [GABRIEL + RAPHAEL]

Research only:
URIEL -> report (RAPHAEL only if independent technical validation is material)
```

Brackets indicate parallel work only when read/write scopes and backend capacity permit it.
A role is never dispatched merely to fill a slot.

## Portable Agent Skills installation

The core package uses the portable `SKILL.md` directory format and installs the same
`metatron/` skill into each supported host's user-level skill directory. The default
installer targets all five hosts below. Availability and discovery can depend on the
installed host version and its own skill settings.

| Host | Global skill directory | Documentation |
|---|---|---|
| Codex | `~/.agents/skills/metatron/` | [Codex skills](https://developers.openai.com/codex/skills) |
| Claude Code | `~/.claude/skills/metatron/` | [Claude Code skills](https://docs.anthropic.com/en/docs/claude-code/skills) |
| OpenCode | `~/.config/opencode/skills/metatron/` | [OpenCode skills](https://opencode.ai/docs/skills) |
| Gemini CLI | `~/.gemini/skills/metatron/` | [Gemini CLI skills](https://geminicli.com/docs/cli/using-agent-skills/) |
| Cursor | `~/.cursor/skills/metatron/` | [Cursor skills](https://cursor.com/docs/skills) |

OpenCode, Gemini CLI and other compatible tools may also discover shared `~/.agents/skills/`
locations. The installer writes host-specific directories as well, avoiding reliance on
cross-host aliases. Windsurf and other hosts without a verified compatible global discovery
path are not advertised as supported by this installer.

Requirements: Python 3.9+ and POSIX shell. Linux/macOS are supported; on Windows use a POSIX
shell environment such as WSL or Git Bash.

```sh
# Preview all five global destinations (default)
sh install.sh --dry-run

# Install globally for all supported hosts
sh install.sh

# Install only selected hosts
sh install.sh --platforms codex,claude,opencode

# Back up and replace existing Metatron skill directories
sh install.sh --replace
```

Existing targets are never silently overwritten. `--replace` moves the previous skill into
`~/.local/state/metatron/backups/` before installing. Set `METATRON_BACKUP_ROOT` to change
the backup location. Each destination is validated before installation begins.

### Native OpenCode subagents

The six Archangels are also supplied as native OpenCode `mode: subagent` profiles. These are
separate from the portable skill and must be installed separately if you want native child
agent IDs and per-agent permission rules:

```sh
sh adapters/opencode/install.sh --global --dry-run
sh adapters/opencode/install.sh --global
```

For a project-local setup, replace `--global` with `--project /path/to/project`. Existing
agent files require `--replace` and are backed up. The optional permission fragment is a
merge template; do not replace your complete OpenCode configuration with it.

## Package contents

```text
.
├── README.md
├── CHANGELOG.md
├── LICENSE
├── install.sh
├── adapters/opencode/          # Native OpenCode subagents + permission template
├── metatron/
│   ├── SKILL.md                # Portable entry point
│   ├── agents/                 # Six full Archangel role contracts
│   ├── references/             # Routing, DAG, dispatch, safety, skills, REA, QA
│   ├── scripts/metatron.py     # Standard-library DAG/state helper
│   ├── schemas/plan.schema.json
│   └── examples/               # Feature, redesign and debug plans
└── tests/
```

## Usage

Start a new agent session and invoke Metatron. Example:

> Load Metatron 3.0. Inspect this repository and implement the requested feature. Choose the
> smallest sufficient team. Use Uriel only for material unknowns, Raziel for non-trivial
> architecture, Jophiel for user-facing design, Michael for scoped implementation, Gabriel
> for real rendered UX review and Raphael for independent technical verification. Discover
> installed skills and the actual worker backend first. Do not exceed 4 concurrent workers.

Metatron chooses Lite, Standard or Orchestra based on risk, dependencies, uncertainty and
write scope. Limits are ceilings, not targets:

| Mode | Parallel workers | Dispatch budget | Typical use |
|---|---:|---:|---|
| Lite | 1 | 1 | Tiny low-risk change or direct work |
| Standard | 1–4 | 12 | Bounded feature/debug/design/audit |
| Orchestra | 1–10 | 40 | Cross-domain feature, large redesign or migration |

## Plan helper

```sh
python3 metatron/scripts/metatron.py validate metatron/examples/feature.json
python3 metatron/scripts/metatron.py roles
python3 metatron/scripts/metatron.py inventory --query 'design accessibility'
python3 metatron/scripts/metatron.py init /tmp/plan.json /tmp/state.json
python3 metatron/scripts/metatron.py ready /tmp/state.json
python3 metatron/scripts/metatron.py start /tmp/state.json T1 --handle 'actual-worker-session'
python3 metatron/scripts/metatron.py report /tmp/state.json T1 --evidence 'diff and test output'
python3 metatron/scripts/metatron.py verify /tmp/state.json T1 --evidence 'lead inspected result'
python3 metatron/scripts/metatron.py status /tmp/state.json
```

The helper validates role/codename alignment, dependency cycles, task budgets, lexical path
conflicts, state transitions and dispatch accounting. It does not launch agents, enforce
filesystem permissions, detect all symlink aliases, measure cost/tokens or prove a worker's
claims. Metatron must inspect actual artifacts and evidence.

## Verification philosophy

GABRIEL and RAPHAEL are deliberately separate. One verifies the rendered product and real
user journey; the other verifies source-level correctness, security, regressions and tests.
They only run when their respective gates apply. If a browser, device or independent worker
is unavailable, the report must say so. Unrun checks are never reported as passing.

## GitHub upload

Create a repository and upload the **contents of this directory**, so `README.md`,
`install.sh`, `metatron/` and `tests/` are at repository root. Do not upload the ZIP as the
only repository file.
