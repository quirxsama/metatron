# Portable V4 contract

This document defines the portable (Markdown-led) V4 behavior of Metatron. It is a contract
for the conductor, not a runtime. Loading it proves nothing about the host, the workers, the
models or the filesystem.

V4 adds four things to the V3 contract in `SKILL.md`:

1. named activation;
2. operator-owned (manual) model configuration;
3. structured specialist requests with five decisions;
4. an optional Rust bridge with migration rules.

V4 does not add automatic model discovery or routing, a permission sandbox, live worker
monitoring, cost measurement or independent verification. The V3 rules for roles, modes,
plans, waves, scope, approvals, retries and review still apply.

## 1. Named activation

A V4 run begins when this skill is invoked or assigned by name, or when the host loads it
for a task that asks for Metatron. If that intent is unclear, state the assumption before
acting. V3 runs are unchanged and need no V4 activation record.

Named activation means every role in the run is activated by role and codename and recorded
before dispatch. It does not mean the operator must use a fixed phrase.

Before the first dispatch, METATRON records one activation. If no durable store is
available, keep the same record in the run ledger and state that it is conversational.

```json
{
  "run_id": "upload-retry",
  "objective": "Add one bounded retry to the uploader",
  "mode": "Standard",
  "activated": [
    {
      "role": "FORGE",
      "codename": "MICHAEL",
      "task": "T1",
      "reason": "authorized implementation with a known contract",
      "backend": "native subagent: michael",
      "model": "unset"
    }
  ],
  "omitted": [
    {"role": "ORACLE", "codename": "GABRIEL", "reason": "no rendered surface"}
  ],
  "approvals": ["run the local test suite"],
  "backend": "native subagents"
}
```

Rules:

- `run_id`, objective, mode, backend and every activated role are explicit. Do not leave an
  activation implicit in prose.
- Each activated role carries its operational role (`SCOUT`), codename (`URIEL`), task ID,
  reason and the backend that will actually receive it. The codename is not a tool ID.
- `backend` is exactly one backend for the run: Ensemble, native subagents or serial
  degraded mode. Do not mix backends to hide capacity or permission limits.
- The backend value must match something the session can observe. If the host has no
  `michael` agent and no subagent tool, record `serial` and perform the role directly. Do
  not rename an unrelated agent to satisfy the record.
- Record omitted roles with a reason when the omission could be questioned. Silence is not
  an omission decision.
- Only METATRON amends the activation. Record the reason and keep the previous decision.
- Activation is not routing-policy activation and not a model claim. Those are separate
  records with separate evidence.

V4 activation is a naming and record-keeping contract. It does not create agents, grant
permissions or raise any limit.

## 2. Portable execution without Rust

The six Archangels are role prompts, not processes. Their activation criteria and write
boundaries remain those of `references/routing.md`, `references/archangels.md` and
`agents/<role>.md`.

| Role | Codename | Activate when | Portable write boundary |
|---|---|---|---|
| SCOUT | URIEL | Material facts are unknown | Read-only |
| VISIONARY | JOPHIEL | A user-facing design decision is needed | Assigned design contract only |
| ARCHITECT | RAZIEL | Boundaries, interfaces or contracts are non-trivial | Assigned architecture/plan only |
| FORGE | MICHAEL | An authorized artifact must change | Assigned paths only |
| ORACLE | GABRIEL | A real rendered experience must be inspected | Read-only; findings outside source |
| SENTINEL | RAPHAEL | Integrated technical assurance is required | Read-only; findings outside source |

Without Rust, METATRON performs these functions manually or with the optional Python helper:

- **Plan validation.** Check required fields, the six role/codename pairs, literal
  project-relative scopes, acyclic dependencies, mode ceilings and `writes` rules.
  `python3 scripts/metatron.py validate PLAN` is available from the package root when
  Python is present; otherwise state that mechanical validation was not run.
- **State.** Track `pending → running → reported → verified`, with failures moving to
  `failed` and at most two retries. A `reported` task keeps its slot and scopes until
  METATRON verifies or fails it.
- **Waves.** Build the ready batch from verified dependencies, available slots, remaining
  dispatch budget and non-conflicting read/write scopes. Dispatch that wave only. Verify
  and integrate it before scheduling the next. Standard uses up to 4 workers and 12
  dispatches; Orchestra up to 10 and 40. These are ceilings.
- **Scope.** Compare declared paths, then inspect real paths, symlinks, generated files and
  the actual diff. Lexical comparison is not confinement.
- **Budgets.** Count confirmed dispatches and retries. Do not claim token, cost or duration
  measurements the host did not report.
- **Approvals.** Enforce the same gates as the V3 contract. A plan's `approvals` field lists
  requirements; it never grants approval.

Each dispatch still carries the shared preamble and the required task payload from
`references/agent-dispatch.md`, plus:

```text
Activation: {run_id} / {task_id} / {ROLE} / {CODENAME}
Backend: {observed backend identifier}
Model: {operator-supplied model or unset}
```

A handoff is a claim until METATRON inspects the files, diff, commands and results. If no
genuinely separate worker exists, serial work is allowed but must not be described as
independent review.

## 3. Manual model configuration

Model selection in this package is manual. The operator supplies the mapping; METATRON
records and applies it. METATRON does not discover providers, rank models, infer
capabilities from names or change configuration.

Record one mapping per activated role, or per task when the operator pins a task:

```text
FORGE / MICHAEL   primary=<provider/model>  fallback=<provider/model|none>  escalation=none
SENTINEL/RAPHAEL  primary=<provider/model>  fallback=none                   escalation=<provider/model|none>
```

Rules:

- A model is identified by the host's exact provider and model identifiers. If the operator
  gives none, record `unset` and use the host default without claiming which model served.
- Never invent, guess or normalize an identifier. Unknown availability or capability stays
  unknown.
- Do not change the host's model configuration, credentials or global agent settings. If a
  session or agent already has a model, read it; do not silently rewrite it.
- A fallback or escalation is used only when the operator authorized that path and the
  backend exposes the selection. Count the new attempt against the dispatch budget.
- Paid usage, new providers and raised spend ceilings require explicit approval.
- A model name is not evidence of tool support, context size, quality or independence.
- Changing a model mid-attempt is not allowed. Let the attempt settle first.

The Rust bridge can compile an operator-authored preset into an execution policy, but the
policy is still operator configuration and the host's resolved echo does not prove which
model served a turn. See section 5.

## 4. Specialist requests

A bound worker of an open attempt that needs another specialist submits a request instead of
spawning one. Required fields, named as in the canonical protocol:

```text
requester: {bound worker identity} / {task_id} / {role} / attempt {n}
requested: {ROLE} / skills [{installed skill, ...}]
goal: {the bounded work that needs the specialist}
blocker: {what cannot proceed}
evidence: {what was tried and observed}
attempts_made: {count of attempts already made}
proposed_reads: [{literal project-relative path}, ...]
proposed_writes: [{literal project-relative path}, ...]
deliverable: {expected output}
```

Requested skills select method for the executor profile; they add no permission or
authority. A suggested installed skill is a hint for METATRON and must be verified as
installed before use.

METATRON evaluates the request and records exactly one decision. The requester never decides
its own request:

| Decision | Action |
|---|---|
| `APPROVE` | Grant the requested role and skills for the task's next attempt. The plan task, its goal, scopes, checks and approvals are unchanged, and nothing spawns beside the live attempt. |
| `GUIDE` | Return specific guidance to the requester and close the request; dispatch nothing. |
| `REDIRECT` | Point the need at an existing task and its role, and close the request; create no task. |
| `DEFER` | Close the request when a named prerequisite is missing; a later attempt needs a new request with fresh evidence. |
| `SELF-RESOLVE` | Close the request; the requester continues within its current scope and evidence. |

Rules:

- Only METATRON dispatches. A request never authorizes a worker to spawn, message another
  worker or widen its own scope.
- Collapse duplicate requests for the same blocker and requested role into one open request;
  a re-ask with unchanged evidence is the same request.
- One open request is allowed per bound attempt. Open requests, open grants and total
  requests per run are bounded per mode: Lite 1/1/2, Standard 2/2/6, Orchestra 4/4/12.
- Proposed reads and writes must already be members of the task's validated scopes, and the
  requested role must be able to execute the task's write policy. A request cannot expand
  scopes, permissions, approvals or spending.
- An `APPROVE` grant is not a dispatch: it consumes no dispatch credit until the task's next
  reservation, which still needs a credit and the same approval gates as any other attempt.
- Keep the request, decision and reason with the run record so the decision is auditable.
- A worker that acts without a request is out of protocol: request its stop if the backend
  supports it, reconcile its state, and do not treat its result as authorized.

The optional Rust implementation carries a pure, in-memory decision engine in
`crates/metatron-core/src/srp.rs`, not a specialist-request runtime: it owns no store,
performs no I/O, spawns nothing, dispatches nothing and is not wired to the journal. This
section defines the protocol METATRON applies; it is not mechanical enforcement, and no
durable event is implied when none was written.

## 5. Optional Rust bridge

The Linux Community alpha CLI is optional. It is a separate delivery route, not a
requirement of this skill, and it does not turn the portable contract into a verified
runtime.

### 5.1 Preconditions

The operator provisions:

- `SOURCE`: the original checkout, used for binding and identity;
- `ASSIGNED`: a clean, detached, linked Git worktree at the full baseline OID;
- `PRIVATE_DIR`: an existing, empty, owner-controlled `0700` directory outside the
  checkouts and Git metadata;
- a umask that preserves owner read and write, such as `0077`;
- `PLAN` and a run ID.

Never reuse a previous run's state directory, worktree or legacy Python state. `init`
refuses a dirty worktree, a non-empty state directory, an unsupported binding and an unsafe
umask.

### 5.2 Commands

```sh
metatron validate "$PLAN"
metatron validate "$PLAN" --emit-v2
metatron validate "$PLAN" --governance

metatron init "$PLAN" --source "$SOURCE" --baseline "$BASELINE" \
  --repo "$ASSIGNED" --state "$PRIVATE_DIR" --run-id "$RUN_ID"
metatron status --source "$SOURCE" --baseline "$BASELINE" \
  --repo "$ASSIGNED" --state "$PRIVATE_DIR" --run-id "$RUN_ID"

metatron normal preview --source "$SOURCE" --baseline "$BASELINE" \
  --repo "$ASSIGNED" --state "$PRIVATE_DIR" --run-id "$RUN_ID"
metatron normal step --source "$SOURCE" --baseline "$BASELINE" \
  --repo "$ASSIGNED" --state "$PRIVATE_DIR" --run-id "$RUN_ID"
metatron normal recheck SEQUENCE --source "$SOURCE" --baseline "$BASELINE" \
  --repo "$ASSIGNED" --state "$PRIVATE_DIR" --run-id "$RUN_ID"
```

Routing commands use `--run-dir` in place of `--state`:

```sh
metatron routing compile --preset "$PRESET" --plan "$PLAN" \
  [--snapshot "$SNAPSHOT"] [--overrides "$OVERRIDES"] [--out "$POLICY"] [--check]
metatron routing preview --policy "$POLICY" --plan "$PLAN"
metatron routing activate --policy "$POLICY" --run-dir "$PRIVATE_DIR" \
  --source "$SOURCE" --baseline "$BASELINE" --repo "$ASSIGNED" --run-id "$RUN_ID"
metatron routing reserve --policy "$POLICY" --task "$TASK" \
  [--intent primary|fallback|escalation] [--index N] \
  --run-dir "$PRIVATE_DIR" --source "$SOURCE" --baseline "$BASELINE" \
  --repo "$ASSIGNED" --run-id "$RUN_ID"
metatron routing status --run-dir "$PRIVATE_DIR" --source "$SOURCE" \
  --baseline "$BASELINE" --repo "$ASSIGNED" --run-id "$RUN_ID"
```

### 5.3 What the bridge does and does not prove

- `validate` parses a bounded plan. `--emit-v2` prints the normalized v2 JSON to standard
  output; it does not overwrite the input. `--governance` adds advisory findings, separate
  from validity.
- `init`, `status` and `normal preview` are local journal operations. `init` creates the
  checkpoint; `status` is read-only; `preview` neither contacts the host nor changes the
  journal.
- `normal step` performs at most one indicated action and, for host actions, requires a
  trusted embedding. The standalone binary refuses with `normal.host_required` and starts
  no session. There is no CLI flag that asserts permissions. A driver must establish
  effective tools, permissions, root and transport limits for the prepared session.
- `routing compile` is deterministic and makes no model call. `--check` validates and
  reports without writing a file.
- `routing activate` archives the policy and records the activation in the journal.
  `routing reserve` consumes a dispatch slot for a frozen route. Neither starts a worker,
  selects a served model or proves model behavior.
- `routing preview` and `routing status` are read-only. The plain `metatron status`
  command also prints an `observerCommand` array for the optional local MCP observer; that
  observer is read-only and does not dispatch.
- Exit codes: `0` success; `2` usage or a routing input refusal; `1` another Community
  refusal; `3` a capability, independence or spend refusal; `4` unavailable host probe
  data; `5` an unsupported preset, snapshot or edition. A refusal does not prove that no
  earlier effect occurred; inspect `status` and reconcile.

The bridge records decisions and validates inputs. It does not establish filesystem
isolation, worker behavior, independent review, permission enforcement, served models or
live features.

## 6. Install and migration

### 6.1 From V3 skill to V4 skill

1. Preview the package. The installer copies the entire `metatron/` directory and the MIT
   notice; it does not install Rust binaries or native agents.

   ```sh
   sh install.sh --dry-run
   ```

2. Install into the intended hosts. Use `--replace` only when replacing an existing
   Metatron skill; it backs up the previous directory first.

   ```sh
   sh install.sh --platforms codex,claude,opencode
   sh install.sh --platforms opencode --replace   # only when intended
   ```

3. Check the installed package before starting a session: `SKILL.md` must declare
   `name: metatron` and `metadata.version: '4.0.0'`, and the `LICENSE` file must be present.
4. Start a new session so the host reloads the skill. Updating the skill does not update
   native OpenCode agent profiles; those use their separate installer.

### 6.2 Plans

- Existing unversioned plans remain the V3 input shape. The Rust bridge recognizes them as
  v1 and the Python helper still validates them.
- Prefer an explicit `plan_version: 2` plan for new work. Convert by inspecting
  `metatron validate PLAN --emit-v2` and saving the result yourself; do not assume an
  in-place rewrite or a semantic upgrade.
- Preserve role IDs, codenames, scopes, plan order, limits, goals, checks, approvals and
  optional task metadata. Report unsupported fields instead of dropping them.

### 6.3 State, worktrees and rollback

- Python `version 1` state is not a Rust checkpoint. Never import it, auto-resume it or
  treat its handles and evidence strings as proof. Finish the work under V3, or start a new
  run from the plan after reconciling old processes and worktrees.
- A Rust run starts with `init` in a fresh empty state directory. Do not point two runs at
  one state directory or one assigned checkout.
- A checkpoint that opted into version 4 is forward-only. Do not hand-edit, downgrade or copy
  it into another run. Start a new run if the journal is not usable.
- Rollback is a package rollback, not a data migration: restore the previous skill directory
  from the installer backup or reinstall the previous release. The current file keeps the V3
  behavior, so plans and workflows remain valid; no V4 record is required to continue.
- Never reset, clean, force-checkout or delete a worktree to make migration easier without
  the owner's explicit authorization.

### 6.4 V3 fallback

The V3 contract remains valid and its rules are preserved in `SKILL.md`; V4 is opt-in.
Choose V3 when the host cannot carry the activation record, the operator declines V4, or the
V4 reference is unavailable. A V3 run uses the same roles, modes, plans, waves, scopes,
approvals, retries and review gates, and requires no V4 artifact.

Do not label a run V4 without its activation record, and do not invent a record to satisfy
the label. A run that starts as V3 does not become V4 midway; finish it or start a new run.

## 7. Reporting

For a V4 run, report: the activation record and any amendments; the actual backend and
operator-supplied model mapping, or `unset`; each task's role, codename, scope and handoff;
the wave sequence; every specialist request with its one decision; checks actually run with
commands, exit codes and results; changed files; unresolved findings; and limitations.

Do not report a V4 run as enforced, isolated, independently verified, model-routed or
complete merely because a record exists. Evidence still has to be observed, and the final
status remains `COMPLETE`, `INCOMPLETE` or `BLOCKED`.
