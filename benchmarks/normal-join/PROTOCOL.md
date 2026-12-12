# Trial protocol

This protocol defines comparable inputs for the single-agent, v3 and normal v4
planes on the normal-join fixture. It follows the decision table and evidence
rules in [BENCHMARK_PLAN.md](../../BENCHMARK_PLAN.md). It authorizes no model
calls; a trial needs an approved benchmark budget.

## 1. Frozen inputs

Before any dispatch, record for every trial:

- The fixture commit and `tree_sha256` printed by `prepare_workspace.py`.
- The brief set each plane receives (`00-context.md` plus the assigned briefs).
- Lead and worker model versions, provider, and tool permissions.
- Starting baseline commit or snapshot for each workspace.
- Host, OS, Python version, cache state, network access, and timeout limits.
- The exact acceptance command and its timeout.

Use a fresh workspace from `prepare_workspace.py` for every worker and every
verification tree. Do not reuse a dirty workspace between trials or planes.
Setup time is excluded consistently; record it for every trial anyway.

## 2. Plane definitions

All planes receive the same starter snapshot and the same briefs. Only the
coordination shape differs.

### Single agent

- One agent gets `00-context.md`, `01-pricing.md` and `02-formatting.md`.
- It edits `app/pricing.py` and `app/formatting.py` in one workspace, serially.
- No subagents, no extra checkouts.
- An independent reviewer (a separate agent or the operator) reviews the final
  diff before acceptance. This counts as review, not as a worker dispatch.

### v3

- Use the pinned v3 revision under test. The recorded baseline helper is at
  commit `c6295f6`; record any other revision.
- Build a plan with two independent FORGE tasks: P1 writes `app/pricing.py`,
  F1 writes `app/formatting.py`, both `depends_on: []`, disjoint scopes.
- Dispatch both in the same wave when `max_parallel >= 2`; otherwise record the
  serial fallback as a different configuration.
- Join the two results by taking both edited files onto one fresh starter
  workspace. The files are disjoint, so this is a file-level union, not a merge.
- An independent reviewer inspects the joined diff.
- The operator, not a worker, runs acceptance once on the joined workspace.

### Normal v4

- Use the pinned v4 revision under test; record the exact revision.
- Run two independent one-task plans as two separate runs. The P1 plan contains
  only the pricing task (`app/pricing.py`); the F1 plan contains only the
  formatting task (`app/formatting.py`). Do not put both tasks in one plan and
  do not share a run between them.
- Start each run's controller from the same original baseline in its own
  detached checkout, with its own private state directory:
  `--source SOURCE --baseline OID --repo ASSIGNED --state STATE --run-id RUN_ID`.
  One run must not contain the other task's change.
- Finish each run independently, including the required independent review. A
  join input must be a distinct clean, fully verified delivery at its recorded
  tip, with no occupied slot and no unreconciled action.
- The operator prepares one detached integration checkout at the same baseline,
  then creates a merge with exactly the two verified tips as direct parents.
  With all three checkouts quiescent, run:

  ```sh
  metatron normal join \
    --source SOURCE --baseline OID --repo INTEGRATION \
    --input RUN_ID ASSIGNED STATE \
    --input RUN_ID ASSIGNED STATE
  ```

  Each `--input` group is one completed run: its run ID, its assigned checkout
  and its private state directory.
- `normal join` is a structural check only. It accepts a clean merge of the two
  recorded parents and their verified file deltas and reports
  `"verified": false` with the candidate, parents and changed paths. It does
  not establish that the joined result is correct, does not run tests and does
  not replace review.
- In the trusted embedding, invoke `normal verify-join` with the same flags.
  Its driver observes the independent Sentinel review of the joined diff and
  one full acceptance run on that exact merge. Use different, authenticated
  identities for integration, testing and review, excluding the workers.
  Confirm `verified: true` and `delivery_commit` equal to the merge ID.
  Standalone `normal.host_required` is not an acceptance result.
  A `normal.join_not_ready`,
  `normal.join_conflict` or `normal.join_mismatch` refusal ends that trial; do
  not substitute an operator merge for the recorded join.

If the runtime cannot attach the operator acceptance evidence to its own record,
report that as a coverage gap. Do not substitute a worker's claim for the
acceptance result.

## 3. Comparable-input rules

- Same fixture digest, briefs, acceptance file and timeout in every plane.
- Same model family and version for lead and workers across planes; record
  actual served model identity, not the requested alias.
- Same tool permissions, filesystem layout class, cache state and network
  policy. Do not give one plane extra context or private hints.
- Workers in every plane may run inline probes but must not run, read or copy
  the acceptance suite during the timed run. Probes must not leave artifacts:
  run Python with `-B` and keep scratch files outside the workspace.
  Operator-run acceptance is the only gate.
- Randomize plane order across repeated trials and keep setup exclusions
  identical. Report every trial, including failures and abandoned runs.
- Use one rework policy for all planes. Default: no automatic retry; a failed
  acceptance ends the trial. A permitted retry is a recorded retry, never a
  silent restart, and must be available equally in every plane.

## 4. Acceptance and scope gate

From the repository root, on the joined workspace:

```sh
python3 -B benchmarks/normal-join/acceptance.py "$WORKSPACE" --json
```

Acceptance checks the workspace tree and pinned fixed files before importing
any workspace module and again after the checks. It refuses `python3 -O` because optimized mode strips
its assertions. The run is accepted only when all of the following hold:

1. `acceptance.py` exits 0 with `integrity`, `pricing`, `formatting` and `join`
   passing.
2. The independent review of the joined diff is complete.
3. The workspace contains exactly the starter layout plus the two assigned
   module files. `README.md`, `app/__init__.py`, `app/report.py` and
   `run_report.py` must match the pins in `manifest.json`. Added or deleted
   entries, symlinks and a nested `.git` are scope violations; one top-level
   `.git` is allowed for a detached checkout.

The `scope_violations` array in the JSON output is authoritative and is copied
into the trial record. Inspect the content diff as well: for a checkout,
`git -C "$WORKSPACE" status --porcelain` must be empty after committing and
`git -C "$WORKSPACE" diff --name-only "$BASELINE" HEAD` should show only
`app/pricing.py` and `app/formatting.py`; for a copied workspace,
`diff -ru benchmarks/normal-join/task/starter "$WORKSPACE"` should show the same.
Expected differences are exactly the two assigned module files, each fully
implemented. Keep the acceptance output and the diff with the trial record.

## 5. Record template

Store one JSON object per trial; use `null` for unknown values and never infer
a missing cost.

```json
{
  "fixture": "normal-join/v1",
  "plane": "single",
  "fixture_commit": null,
  "starting_snapshot_sha256": null,
  "model_lead": null,
  "model_workers": null,
  "host": null,
  "started_utc": null,
  "accepted_utc": null,
  "wall_time_to_acceptance_s": null,
  "phases_s": {
    "setup": null,
    "planning": null,
    "dispatch": null,
    "worker_execution": null,
    "dependency_wait": null,
    "integration": null,
    "review": null,
    "verification": null,
    "retries": null
  },
  "dispatches": null,
  "reviewer_dispatches": null,
  "repeated_checks": null,
  "tokens": {"lead": null, "workers": null},
  "cost_usd": null,
  "checks": {
    "integrity": null,
    "pricing": null,
    "formatting": null,
    "join": null
  },
  "acceptance_exit": null,
  "acceptance_log": null,
  "scope_violations": [],
  "human_interventions": 0,
  "result": null,
  "notes": ""
}
```

Report verified completions first. A faster failed or partial run never
outranks a slower accepted run, and an accepted run with a missing required
check is reported as incomplete coverage, not as a win. Set `result` to
`accepted` or `rejected` before storing the record.

## 6. Cleanup

Remove trial workspaces and copied acceptance logs you no longer need. This
fixture itself lives only under `benchmarks/normal-join/`; trials belong outside
the repository.
