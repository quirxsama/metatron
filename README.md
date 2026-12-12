# Metatron

**Metatron is a role-routed multi-agent orchestration skill.** It coordinates six specialist
Archangels, installed skills, dependency-aware task plans, bounded parallel execution and
independent verification. Metatron is the sole conductor; it is not a seventh worker.

The [MIT-licensed](LICENSE) project has two entry points: the **Community**
Rust workspace (`4.1.0`, source install on Linux) and the **4.0.0 portable
skill** with its Python helper. The portable install does not install or require the
Rust binaries.

For a fresh multi-file static project, see the [Community team driver](docs/team.md).
It includes a zero-call preview, separate OpenCode sessions, and a checked Git merge.

## Community 4.0: operator-led Linux workflow

The `metatron-cli` crate ships in this workspace. The commands below install the CLI
and the local MCP observer from the source checkout.

From the source checkout root, using a Rust/Cargo toolchain meeting the workspace's
declared Rust 1.89 floor and with Git installed:

```sh
cargo install --path crates/metatron-cli --locked
cargo install --path crates/metatron-mcp --locked
```

Add `--offline` to each Cargo command if the locked dependencies are already cached.
Make sure the installed binaries are on `PATH`. Neither command registers a host
integration. Keep the root MIT `LICENSE` with redistributed copies of Metatron and
retain applicable third-party notices if distributing built binaries.

Before running the CLI, the repository owner must provision a **clean, detached,
linked Git worktree** at the intended commit. Use the canonical paths of the
original checkout and linked worktree as `SOURCE` and `WORKTREE`. Set `BASELINE`
to the full commit ID selected when creating the linked worktree.
Provision a separate, existing, owner-controlled `0700` directory outside the
checkouts and their Git metadata as `PRIVATE_DIR` (for example, `mktemp -d` under
a trusted directory).
Use an unused `ID` and a plan file at `PLAN`. Start a new run only: legacy v3 JSON
**plans** can be imported, but never point the Rust CLI at v3 **runtime state**
or use that state to resume a run.

### Supported host and Git profile

The Community CLI is Linux-only and invokes Git at the absolute path
`/usr/bin/git`; Git must be installed there. Git runs with a cleared environment,
`GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=/dev/null`, system-wide attributes
disabled and network protocols denied, so global and system configuration do not
apply.

`SOURCE` and `WORKTREE` must be canonical absolute paths to checkouts of the same
repository. `WORKTREE` must be a linked worktree with an absolute `.git` pointer,
uniquely registered and detached at `BASELINE`. The Git-visible tree must be clean,
including untracked and ignored files, and the index may contain only single-stage
regular files and symlinks (modes `100644`, `100755`, `120000`) without special
flags; submodule entries are rejected. SHA-1 and SHA-256 object formats are
supported.

Repository-local configuration must stay inside this allowlist:

- `core.repositoryformatversion`, `core.filemode`, `core.bare`,
  `core.logallrefupdates`, `core.symlinks`, `core.ignorecase`,
  `core.excludesfile`
- `extensions.objectformat`, `extensions.refstorage`
- `user.name`, `user.email`
- `remote.<name>.url`, `remote.<name>.pushurl`, `remote.<name>.fetch`
- `remote.url`, `remote.pushurl`, `remote.fetch` (an entry without a subsection)
- `branch.<name>.remote`, `branch.<name>.merge`
- `branch.remote`, `branch.merge` (an entry without a subsection)

A local key outside this allowlist is rejected with `git_binding_rejected`, as is an
identity mismatch or an unsupported pointer and registration; a dirty tree is rejected
with `worktree_dirty`, and a checkpoint that does not match the supplied binding
with `checkpoint_unavailable`.

Run `init` with a umask that preserves owner read and write on new files, such as
`0077`. A umask that would strip either bit makes `init` exit 1 with
`invalid_umask` before it writes anything; both state files are published with
mode `0600`.

```sh
metatron validate "$PLAN"
# Optional: print the normalized v2 plan instead of only validating.
metatron validate "$PLAN" --emit-v2
# Optional: show advisory duplicate-work and overlapping-writer findings.
metatron validate "$PLAN" --governance
metatron init "$PLAN" --source "$SOURCE" --baseline "$BASELINE" \
  --repo "$WORKTREE" --state "$PRIVATE_DIR" --run-id "$ID"
metatron status --source "$SOURCE" --baseline "$BASELINE" \
  --repo "$WORKTREE" --state "$PRIVATE_DIR" --run-id "$ID"
```

`--governance` reports findings separately from plan validity. A structurally
valid plan can exit `0` with a `reject` finding, for example `duplicate_work`.
`validate` remains advisory. Normal dispatch blocks on `reject` findings;
warnings do not block and tasks are never merged automatically.

Use `status` as the first inspection step. After any `init` error, including
`output_failed`, run `status` before retrying `init`: a retry of a run whose
checkpoint was already published reports `state_not_empty`, while `status` shows
whether the run exists. Its `observerCommand` array starts
with `metatron-mcp` and contains the separate arguments for the optional local
observer. See the [observer launch contract](crates/metatron-mcp/README.md).

`status` prints one JSON object with exactly these fields:

| Field | Type | Meaning |
|---|---|---|
| `revision` | integer | Revision of the checkpoint that was read. |
| `state` | string | Run state: `running`, `paused` or `cancelled`. |
| `dispatches` | integer | Dispatches consumed against the run's dispatch budget. |
| `occupiedSlots` | integer | Open attempts currently occupying a concurrency slot. |
| `unreconciledAttempts` | integer | Attempts still awaiting reconciliation after a reopen. |
| `ready` | array of strings | Task IDs dispatchable now; empty when dispatch is closed. |
| `observerCommand` | array of strings | The `metatron-mcp` argv that launches the read-only observer. |

The observer exposes read-only run status. Neither the standalone CLI nor
the observer starts a model turn.

### Normal mode: one decision per checkout

After `init`, preview the next action from the journal. Keep the **original**
baseline, including when the worker has moved the detached HEAD.

```sh
metatron normal preview --source "$SOURCE" --baseline "$BASELINE" \
  --repo "$WORKTREE" --state "$PRIVATE_DIR" --run-id "$ID"
```

`preview` neither contacts the host nor changes the journal. `normal step`
takes the same flags and performs at most the indicated action. For host
actions the standalone binary refuses with `normal.host_required`. A trusted
embedding must use `metatron_cli::run_with_host` and implement `NormalHost`.
There is no CLI flag to assert permissions. A driver must establish effective
tools, permissions, root and transport limits for the prepared session and
keep them in force. The OpenCode adapter alone does not prove this.

To exercise [scoped tools on Linux](docs/probes/opencode-sdk-1.19.3.md#13-permission-decisions-and-actual-tools)
with OpenCode 2.5.0, run `python3 scripts/check-tool-boundary.py` and repeat
with `--pair`. The latter runs two workers through scoped writes, recovery,
Git merge and joint acceptance in disposable checkouts. Both checks use a
local scripted provider; reviewer identities are test fixtures.

| `next` | Meaning |
|---|---|
| `dispatch` | One ready task on a clean checkout at `base_commit`. Preview shows the requested model and prompt fingerprint. Step checks the driver boundary and journal revision, then reserves before creating or prompting. |
| `reconcile` | Query existing attempts only, even on a dirty checkout or after policy expiry. A bound session still reporting busy appears in `observed_busy` without a checkpoint write. Inspect `needs_operator`: `session_not_found` means lookup returned 404, `host_unavailable` covers other lookup failures. Neither releases the reservation or permits resending. |
| `review` | Inspect `candidate`, `changed_paths` and `stage`. Each step records at most one evidence event for this exact detached commit. |
| `operator` | Inspect failed or stopped work, a negative observation or a required checkout handoff. No automatic retry or reset. |
| `blocked` | Resolve governance rejections before launch. Step refuses with `normal.governance_rejected`. |
| `idle` | No task is ready. This does not establish completion. |

Review advances through `report` (authenticated worker and matching commit),
`integrate` (an independent integrator selects that commit without merging it)
and `verify` (one result per required check and an independent review).
The trusted driver must keep the checkout quiescent and authenticate the
observations. Check names are identifiers, not shell commands. The controller
checks the clean, scoped commit before and after collecting evidence. After
`checkpoint_conflict`, preview again to find the first unrecorded stage.

A successful command can record a **failed** check. Inspect `verified` and
`verified_tasks` (task ID to commit). After a negative result, ordinary steps
wait for the operator. When `rechecks_remaining` is positive, the embedding
can invoke `normal recheck SEQUENCE` with the same flags, using the latest
`negative_sequence`. The driver must supply a reason and fresh evidence for
failed gates. Each attempt allows at most two verification observations.

Use one controller per assigned checkout. The checkout allows one open
attempt even if the plan permits parallel work. Git observations do not
provide confinement. Each successful verification advances `base_commit`
for the next task in this checkout. The binding still uses the original
`--baseline`. Each reviewed commit must descend from the preceding base,
and only its new delta is checked against the current task's scopes.
`checkout_handoff` gives the `required_head` to restore before dispatch.
The controller never resets the tree or transfers commits between checkouts.
For routed runs it selects only the
primary from the [active archive](docs/design/checkpoint-v4.md#routed-dispatch).
Do not run `routing reserve` as a preparatory step: it already consumes an
attempt. After a failure, preview again before deciding what to do.

An idle preview identifies `delivery_commit` only when the running journal
has verified every task and the checkout is clean at the last verified tip.
`history_unproven` means the verified commits could not be connected to the
baseline. Preserve the journal and restore the missing history before retrying.

### Start independent runs together

```sh
metatron normal wave --source "$SOURCE" --baseline "$BASELINE" \
  --input "$ID_A" "$TREE_A" "$STATE_A" --input "$ID_B" "$TREE_B" "$STATE_B"
```

`wave` previews the first worker of each of 2 to 10 fresh runs. Use separate
private state directories and detached linked checkouts on one baseline.
The preview checks all tasks for cross-run read/write conflicts and reports
the selected sessions and prompt fingerprints without reserving work.

A trusted embedding can use `dispatch-wave` with the same arguments. It must
hold all checkout and host boundaries throughout submission and have capacity
for each worker. The controller checks every boundary and revalidates the
whole group before the first reservation. It then submits in input order
without waiting for preceding workers to finish.

Each journal commits separately. A failure after launch may leave some workers
running. Inspect **each** run with `normal preview` and recover it separately
with `normal step`. Reusing the original group is refused after any dispatch.

### Check a merge from independent runs

Keep each input worktree at its verified tip. Prepare a clean detached merge
in a separate linked worktree of the same repository. Stop writers to all
these trees and journals during inspection.

```sh
metatron normal join --source "$SOURCE" --baseline "$BASELINE" --repo "$JOINED" \
  --input "$ID_A" "$TREE_A" "$STATE_A" --input "$ID_B" "$TREE_B" "$STATE_B"
```

Supply 2 to 10 distinct runs with the same original baseline. Where either
run writes, their declared scopes must not overlap. The direct parents must
be exactly the verified tips. The combined change must match the union of
the inputs down to paths, file modes and object IDs. A squash, an extra
edit or an omitted file fails this check.

`join` reports `next: verify_join` and `verified: false`. A trusted embedding
can call `normal verify-join` with the same arguments. Its `verify_join`
callback must authenticate the integrator, joint acceptance runner and
independent Sentinel reviewer for the **merge commit**. The three must be
distinct and cannot be input workers. Both gates must pass. The command
checks the trees and journal revisions again before returning `delivery_commit`.
The result is a point-in-time observation. Neither command merges files,
updates a branch or records a new decision in the input journals.

### Observe work and measure recorded activity

```sh
metatron tui --source "$SOURCE" --baseline "$BASELINE" \
  --repo "$WORKTREE" --state "$PRIVATE_DIR" --run-id "$ID"
metatron measure "$TRACE"
```

Use `j`/`k` to navigate, `r` to reload and `q` to quit. Add `--once` after
`tui` for a JSON snapshot. Both views work during recovery. They omit goals,
paths and evidence bodies.

An embedding can pass a `TelemetryWriter` to `metatron_cli::run_observed`
to collect a [JSONL trace](docs/design/telemetry.md). `measure` reads that
file offline. Check `status` before consuming the report: `refused` means
`measurements` is null. A clean trace describes only recorded observations;
it proves neither full coverage nor spend.

### Routing preset compilation

`metatron routing compile` compiles an operator-authored routing preset and a validated plan
into one deterministic execution-policy artifact. It makes no network, host or model call,
reads no wall clock, and writes nothing unless you name an output file.

```sh
metatron routing compile --preset "$PRESET" --plan "$PLAN" \
  [--snapshot "$SNAPSHOT"] [--overrides "$OVERRIDES"] [--out "$POLICY"] [--check]
```

- `--preset` and `--plan` are required. The preset is strict JSON bounded to 256 KiB; the
  plan is the same validated v2 plan `validate` accepts.
- `--snapshot` supplies the host capability/availability observation. A route with
  capability requirements needs it under the default `require_known` policy; without one the
  compile refuses because the required facts are unknown.
- `--overrides` supplies the §3.7 override array separately from the preset. It is merged
  into the preset document and re-validated, so a conflicting duplicate or an unknown task
  target is refused with the preset code.
- `--out` writes the canonical artifact (one JSON object, no trailing whitespace beyond the
  final newline) to that path. Without `--out`, the artifact is printed on stdout.
- `--check` validates and prints a short report (`valid`, `policy_digest`, counts and
  `valid_until_unix_s`) instead of the artifact, and never writes a file.

Exit codes follow the routing contract: `0` success, `2` invalid preset or plan, `3`
capability, independence or spend refusal, `4` the host probe data is unavailable, and `5`
unsupported preset/snapshot version or edition. A refusal prints one JSON object on stderr
with a stable `code`, a bounded `message`, and `task` when the refusal is attributed to a
plan task:

```json
{"error":{"code":"routing.spend.cost_tier","message":"…","task":"build"}}
```

The artifact records `preset_digest`, `plan_digest`, `policy_digest`, optional
`capability_snapshot_digest` and `override_digest`, and `valid_until_unix_s` (null without a
snapshot). `valid_until_unix_s` is derived only from the snapshot's `observed_at_unix_s` and
the TTL classes the compile actually used, so an identical input set always produces
byte-identical output. `policy_digest` excludes its own field from the hash; re-deriving it
from the emitted bytes reproduces the recorded value.

### Reading a compiled policy

`metatron routing preview` reports what one frozen policy would do for every task of a plan.
It parses the artifact, verifies the artifact's own `policy_digest`, verifies that the
policy's `plan_digest` is the plan you passed, and then prints one JSON object. It never
activates the policy, recompiles it, or writes, locks or launches anything.

```sh
metatron routing preview --policy "$POLICY" --plan "$PLAN"
```

```json
{
  "policy_digest": "…",
  "plan_digest": "…",
  "valid_until_unix_s": 1700000300,
  "expired": true,
  "decisions": [
    {"task":"build","intent":"primary","ref":{"provider":"opencode","model":"host-m-a"},
     "reason":"route:forge-default"},
    {"task":"build","intent":"fallback","ref":{"provider":"opencode","model":"host-m-b"},
     "reason":"route:forge-default"}
  ]
}
```

- `decisions` is in plan order and holds one entry per frozen chain slot, so a task with a
  fallback and an escalation yields `primary`, `fallback` and `escalation` entries. The
  `reason` is the string the artifact already carries for that task; preview does not invent
  a per-entry reason.
- `expired` compares `valid_until_unix_s` against the wall clock at read time. Compile never
  reads a clock, and preview reports expiry as a field rather than an exit status because
  reading an expired policy is how you learn that recompilation is due.
- Exit codes: `0` success, `2` a malformed artifact or invalid plan, `5` an unsupported
  policy version or a policy compiled for a different plan
  (`routing.preview.plan_mismatch`). A body that does not hash to its recorded
  `policy_digest` is refused (`routing.policy.digest_mismatch`, exit `2`) instead of being
  reported as an authoritative policy.

### Activating and inspecting a policy

`routing activate` opts a fresh run into checkpoint v4. `routing reserve` consumes
a dispatch slot for a task on a frozen route; it does not start a worker. Both
refuse expired policies (`routing.policy.expired`, exit `3`). For reservation,
`--policy` must match the active digest and the archived copy must still verify
(`routing.policy.evidence_missing`, exit `3` if missing or unverifiable).
See [checkpoint v4](docs/design/checkpoint-v4.md#cli) for the commands and limits.

`metatron routing status` reads one run directory's checkpoint and any archived policy the
run directory carries, and prints the run id, state, revision, ready tasks and routing
policy. `--run-dir` names the private run directory that holds `checkpoint.json`; the other
four flags are the same binding `status` uses, because the checkpoint is reopened through
the run identity it was created with.

```sh
metatron routing status --run-dir "$STATE" --source "$SOURCE" \
  --baseline "$BASELINE" --repo "$ASSIGNED" --run-id "$RUN"
```

```json
{"run_id":"run","state":"running","revision":1,"ready":["build"],"active_policy_digest":"…",
 "policy":{"policy_digest":"…","valid_until_unix_s":1700000300,"expired":true}}
```

- With an active digest, status checks only `routing/policy-<digest>.json`. A missing
  copy yields `policy.artifact_missing: true` even when other policies exist.
- Before activation, `active_policy_digest` is `null`. No archived policy yields
  `policy: null`; one can be inspected without activating it. Multiple candidates
  are ambiguous (`routing.status.policy_ambiguous`, exit `2`).
- The existing `status` command is unchanged; `routing status` is a separate subcommand and
  is read-only. Neither command writes a policy, mutates a checkpoint or launches anything.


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
the backup location. Each destination is validated before installation begins. Each
installed skill directory includes a copy of the root MIT `LICENSE`.

To check the installed version and notice without touching your normal skill directory:

```sh
test_home=$(mktemp -d)
HOME="$test_home" XDG_CONFIG_HOME="$test_home/.config" sh install.sh --platforms opencode
skill="$test_home/.config/opencode/skills/metatron"
grep -x "  version: '4.0.0'" "$skill/SKILL.md"
cmp LICENSE "$skill/LICENSE"
```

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
├── .gitignore
├── README.md
├── CHANGELOG.md
├── LICENSE
├── install.sh
├── Cargo.toml                  # Workspace manifest
├── Cargo.lock                  # Locked dependency graph
├── ARCHITECTURE.md             # Contracts, invariants and trust boundaries
├── ACCEPTANCE_CRITERIA.md      # Release acceptance gates
├── BENCHMARK_PLAN.md           # Deterministic baseline measurement plan
├── CURRENT_STATE.md            # Baseline audit and verified current state
├── FEATURE_MATRIX.md           # 4.0 edition targets, not availability
├── MIGRATION_PLAN.md           # 3.0 to 4.0 migration rules
├── ROADMAP.md                  # Dispatch ledger and release gates
├── THREAT_MODEL.md             # Threat model and refusal boundaries
├── crates/
│   ├── metatron-cli/           # Operator CLI: validate, init, status
│   ├── metatron-core/          # Plan, lifecycle, runtime and checkpoint store
│   ├── metatron-git/           # Read-only linked-worktree binding
│   ├── metatron-host-opencode/ # OpenCode host adapter
│   └── metatron-mcp/           # Local stdio observer and conductor
├── docs/                       # Design notes, adapter probes and release checklist
├── scripts/release.sh          # Source archive and checksum builder
├── adapters/opencode/          # Native OpenCode subagents + permission template
├── metatron/
│   ├── SKILL.md                # Portable entry point
│   ├── agents/                 # Six full Archangel role contracts
│   ├── references/             # Routing, DAG, dispatch, safety, skills, REA, QA
│   ├── scripts/metatron.py     # Standard-library DAG/state helper
│   ├── schemas/plan.schema.json
│   └── examples/               # Feature, redesign and debug plans
├── benchmarks/                 # v3 baseline benchmark helper
└── tests/                      # Portable-skill and plan-schema tests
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

The Rust runtime caps the worktree: a run admits ten attempts while no budget ceiling is
frozen, and nine once one is, because each attempt under a frozen ceiling also books its own
budget credit inside the 1 MiB checkpoint; the reconciliation credit is booked for every open
attempt, with or without a ceiling. The tenth attempt is refused with
`checkpoint_limit` (`Store(TooLarge)` from the API) before any reservation is written.

## Python plan helper (portable fallback)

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
claims. Metatron must inspect actual artifacts and evidence. The helper's state files are
for portable runs only; they are not inputs to the Community CLI.

## Verification philosophy

GABRIEL and RAPHAEL are deliberately separate. One verifies the rendered product and real
user journey; the other verifies source-level correctness, security, regressions and tests.
They only run when their respective gates apply. If a browser, device or independent worker
is unavailable, the report must say so. Unrun checks are never reported as passing.

## GitHub upload

Create a repository and upload the **contents of this directory**, so `README.md`,
`install.sh`, `metatron/` and `tests/` are at repository root. Do not upload the ZIP as the
only repository file.
