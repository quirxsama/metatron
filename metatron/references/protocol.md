# METATRON task DAG and execution protocol

## Plan model

A plan is a directed acyclic graph (DAG). Each task has one owner and a specific output.
Dependencies express contracts and integration order; they are not decorative labels.

Required task properties:

- `id`: unique stable ID.
- `role`: one of SCOUT, VISIONARY, ARCHITECT, FORGE, ORACLE, SENTINEL.
- `goal`: measurable, one-task outcome.
- `depends_on`: predecessor task IDs; all must be verified before dispatch.
- `reads`: literal project-relative paths the worker may inspect.
- `writes`: literal project-relative paths the worker may alter; `[]` means read-only.
- `checks`: acceptance checks that METATRON can evaluate.
- `skills`: installed skills selected by METATRON; `[]` is valid.

Optional run metadata may include `run_id`, `objective`, `risk`, `approvals`, `notes`, and
`max_parallel`/`max_dispatches` at plan level. Never put credentials, tokens or personal
data into plan/state files.

## Scope rules

- Use explicit paths. No glob patterns, absolute paths, `..`, or ambiguous aliases.
- Use `.` only when a task truly needs whole-repository read access.
- For a read-only task, set `writes: []`.
- VISIONARY/ARCHITECT may write only assigned Markdown planning/contract documents.
- SCOUT/ORACLE/SENTINEL are read-only for production project files.
- FORGE writes only the exact assigned source/test/config paths.
- Include all read paths that can be changed by concurrent tasks. Unknown read scope is `.`.
- Prefix paths are treated as overlapping directories. `src/api` conflicts with
  `src/api/routes.ts`, but not with `src/apis`.
- The helper checks lexical paths only. METATRON must check actual paths, symlinks,
  generated files, mounts and backend worktree behavior.

## State machine

`pending → running → reported → verified`

Failure path: `running|reported → failed → pending` via `retry`, up to three total
attempts. A failed task blocks its dependent descendants until recovered. A `reported`
task still occupies a slot and retains its scopes until METATRON verifies or fails it.

A task is **not** complete merely because a worker says it is. It is verified only after
METATRON inspects the artifact and required evidence. For a FORGE task, local acceptance
checks and scope validation precede downstream unlock. Final ORACLE/SENTINEL review occurs
after implementation tasks are integrated.

## Commands

Run from the repository root (POSIX shell):

```sh
python3 metatron/scripts/metatron.py validate metatron/examples/feature.json
python3 metatron/scripts/metatron.py init /tmp/metatron-plan.json /tmp/metatron-state.json
python3 metatron/scripts/metatron.py ready /tmp/metatron-state.json
python3 metatron/scripts/metatron.py start /tmp/metatron-state.json T1 --handle 'actual-session-id'
python3 metatron/scripts/metatron.py report /tmp/metatron-state.json T1 --evidence 'diff and check output'
python3 metatron/scripts/metatron.py verify /tmp/metatron-state.json T1 --evidence 'lead verification result'
python3 metatron/scripts/metatron.py fail /tmp/metatron-state.json T1 --reason 'observed failure'
python3 metatron/scripts/metatron.py retry /tmp/metatron-state.json T1
python3 metatron/scripts/metatron.py status /tmp/metatron-state.json
```

In Fish, commands above work when invoked through `python3`; no shell variable syntax is
required. Store state in an external scratch directory, not in tracked project files.
Use an exclusive create for initial state; do not overwrite an existing run's state.

## Scheduling rules

1. Validate the plan before dispatch.
2. Identify ready tasks: every dependency is verified, the task is pending, attempt budget
   remains, a worker slot and dispatch budget remain, and no active task has a read/write
   or write/write conflict.
3. Prioritize tasks on the longest remaining dependency path, then preserve plan order.
4. Dispatch only the ready batch. Record actual backend handles after confirmed spawn.
5. Recompute ready tasks after every state transition; do not pre-dispatch downstream work.
6. `max_parallel` counts `running` and `reported` tasks conservatively.
7. Never exceed backend capacity, user cap, mode cap or approved dispatch budget.

## Recommended lifecycle

### A. Discover and define

- Inspect worktree state and project instructions.
- Use URIEL only for material unknowns.
- Decide whether RAZIEL and/or JOPHIEL contracts are required.
- Confirm approvals and dependencies before implementation.

### B. Build the DAG

- Split work by deliverable and file scope, not by arbitrary number of agents.
- Keep write scopes disjoint for parallel MICHAEL tasks.
- Make visual and technical review depend on all relevant implementation tasks.
- Do not force GABRIEL on non-visual work or JOPHIEL on backend-only work.

### C. Dispatch and collect

- Choose one backend and send task-scoped prompts.
- Verify spawn handles and worker state.
- Inspect results and actual diffs before state transitions.
- Do not let failed or unverified prerequisites unlock downstream tasks.

### D. Integrate and verify

- Integrate accepted isolated work serially.
- Re-run impacted checks after integration.
- Run GABRIEL and RAPHAEL independently against the integrated result when their gates
  apply.
- If a reviewer finds an issue, create a bounded corrective task and re-run affected
  checks/review. Preserve the original findings in the run report.

## Recovery and revision limits

- Maximum three attempts per task (initial plus two retries), unless a selected skill has
  a stricter limit.
- Before retrying, confirm the old worker is stopped. Never duplicate a possibly live run.
- A transient failure gets a retry only after its cause is understood or isolated.
- A poor result gets a narrow corrective prompt, not a full reset.
- Maximum three major revision cycles per run by default.
- Retries and corrective tasks count toward the dispatch budget.
- Carry remaining global budget across successor plans. The helper enforces budget within
  one state file; METATRON must enforce the total run budget across files.
- If a prerequisite cannot be met, mark downstream work blocked rather than fabricating
  completion.

## Conflict and integration policy

- No two writers touch overlapping scopes simultaneously in a shared worktree.
- If isolation is supported, verify returned branch/worktree and inspect actual diffs.
- Even isolated tasks with overlapping ownership are serialized unless an explicit safe
  merge strategy is approved.
- Integrate in dependency order. Do not force-merge, clean branches or remove worktrees
  without authorization.
- If integration changes the tested artifact, repeat impacted checks and reviews.

## Final state

A run is complete only when all required tasks are verified, final checks are observed,
critical/high findings are resolved or explicitly accepted by an authorized human, and
unrun checks/limitations are disclosed. If a required tool or approval is unavailable,
report `BLOCKED` or `INCOMPLETE`.
