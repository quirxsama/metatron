# Raw telemetry sidecar (versioned observation format)

Status: implemented in Community 4.1.0. `metatron-host-opencode::telemetry` writes and reads
the sidecar, `metatron-host-opencode::measure` and `metatron measure FILE` report over one
file offline, and `metatron_cli::run_observed` is the embedding entry that supplies a
writer. Additive; the checkpoint stays at version 3.

## 1. Why a sidecar

The checkpoint journal is the authority for run state. It has no timestamp and no field
that can carry orchestration cost, and `CHECKPOINT_VERSION` 3 is replayed byte-exact on
live and archived runs. Two consequences follow:

- Adding a timestamp or a conductor usage record to `Event` is a schema change, not a
  feature; it would invalidate every replay and the Pro memory import.
- The core is deliberately clock-free: it never reads a wall clock or an `Instant`, so
  replay is deterministic. Timing must be observed where time actually exists — the
  conductor, the only layer that performs I/O.

The resolved design is therefore a separate, append-only JSONL sidecar written by the
conductor next to the checkpoint. The ledger stays the authority for state; the sidecar is
the authority for raw observation; the analysis layer joins them by run and attempt id.
This keeps v3 intact, keeps the core deterministic, and captures latency at the only point
where it can be captured — live, before it is lost.

## 2. Authority and failure isolation

- Reading the sidecar grants nothing. No dispatch, approval, reservation, capacity or
  review decision may depend on it. It is data, never a capability.
- A telemetry write failure never fails, delays or alters a ledger write. The writer
  returns no error to the caller: it records its own degradation and the caller continues.
- Losing the sidecar loses observations, never state. Losing the ledger is not mitigated
  by the sidecar.
- This asymmetry is deliberate and is stated in the module docs and in tests: a broken
  telemetry path leaves the returned wave report and the checkpoint revision identical.

## 3. Schema `metatron.telemetry/1`

One JSON object per line, UTF-8, no pretty printing. Every line is self-describing; there
is no header record, so a truncated file still yields the lines that survived.

Envelope (every observation):

| Field | Type | Meaning |
|---|---|---|
| `schema_version` | string | Always `metatron.telemetry/1`. A reader refuses any other value. |
| `observation_id` | string | `<process.instance>:<sequence, zero-padded 16>`. Unique per observation. |
| `sequence` | u64 | Per process instance, starting at 1. Contiguity is checked by the reader. |
| `process` | object | `{ "instance": "p-<32 hex>", "started_at_utc": "<RFC 3339>" }`. |
| `observed_at_utc` | string | RFC 3339, UTC, microsecond precision, `Z` suffix. |
| `monotonic_ns` | u64 | Nanoseconds since this process instance opened the writer. |
| `run_id` | string | The run the observation belongs to. |
| `attempt_id` | object or null | `{ "run_id", "task", "number" }` when the observation is attempt-scoped. |
| `role` | `conductor` or `worker` | Record class, not process: `worker` on `worker_usage` and `worker_exit`, `conductor` on every other event. Both classes are written by the conductor process. |
| `model` | string or null | Model the observation is about; null means unknown, never "default". For a routed wave this is the requested route on `spawn_requested` and the host's resolved model on `spawn_confirmed`, `prompt_requested` and `prompt_accepted` when the host reported one. |
| `provider` | string or null | Provider id; null means unknown. |
| `event` | object | `{ "kind": "...", ... }`, see below. |

Events in v1:

| `kind` | Payload | Producer |
|---|---|---|
| `dispatch_wave_started` | `admitted: usize` | Conductor, before the first reservation. |
| `dispatch_wave_finished` | `outcome: "ok" \| "failed"`, `reserved: usize?`, `held: usize?` | Conductor, after the last host effect of the wave. Counts are null on failure; the committed prefix is the ledger's account. |
| `spawn_requested` | `session: string` | Conductor, immediately before `create_session`. |
| `spawn_confirmed` | `session: string`, `elapsed_ns: u64` | Conductor, after the host confirmed the session. |
| `spawn_ambiguous` | `session: string`, `elapsed_ns: u64` | Conductor, when the host call failed after the request was sent. Also used to fence a session the host created on a model other than the requested route: the create succeeded, but the attempt must not be prompted, and core offers no other fence. |
| `prompt_requested` | `session: string` | Conductor, immediately before `prompt`. |
| `prompt_accepted` | `session: string`, `elapsed_ns: u64` | Conductor, when the host accepted the prompt. Acceptance is not proof the turn ran. |
| `prompt_ambiguous` | `session: string`, `elapsed_ns: u64` | Conductor, when `prompt` failed after the request was sent. |
| `session_observed` | `state: "live" \| "idle" \| "terminal" \| "undecidable"` | Conductor, one per `Host::state` answer that matches the attempt's session id and worktree. A host error or identity mismatch writes none. |
| `worker_usage` | `usage: UsageObservation` | Conductor, in reconciliation, after the attempt's terminal journal write commits. Session totals from `Host::state`. |
| `conductor_usage` | `usage: UsageObservation` | Conductor, once per wave, immediately before `dispatch_wave_finished`. |
| `worker_exit` | `exit: "completed" \| "failed" \| "stopped"` | Conductor, same pass and position as `worker_usage`. `stopped` also covers a host outcome this client does not model. |
| `retry_requested` | `task: string`, `reason_source: "task_id_only"` | Reserved in v1: the current conductor applies no retry control, so it emits no such line and measure reports a measured zero. |
| `reconcile_finished` | `outcome: "ok" \| "failed"`, `reconciled: usize?`, `needs: usize?` | Conductor, after one reconciliation pass. |
| `telemetry_limit_reached` | `written: u64` | Writer, once, when the cap is hit. |

A terminal worker attempt records, in order: `session_observed`, the terminal journal
write, `worker_usage`, `worker_exit`. The dispatch path never writes the two worker
records; only reconciliation does. Section 10 states the ordering guarantee and what its
absence means.

`UsageObservation`:

```json
{
  "tokens": { "input": 0, "output": 0, "reasoning": 0, "cache_read": 0, "cache_write": 0 },
  "token_source": "host_reported",
  "cost": { "source": "unknown", "currency": null, "micros": null },
  "unknown": null
}
```

- `tokens: null` with `token_source: "unknown"` means the number is not known. A present
  token block is reported even when every counter is zero, so "unknown" and "zero" stay
  distinguishable — the same rule the host adapter already applies to `SessionState.tokens`.
- `cost.source` is exactly one of `actual`, `estimated`, `operator_reported`, `unknown`.
  `actual` requires a billing or provider statement. The OpenCode session `cost` field is
  **not** used: the probe measured `0` for a paid model, so it cannot be distinguished from
  a real zero. That figure is recorded as `unknown`, not as `actual` and not as `estimated`.
- `unknown` carries a reason when it is known: `conductor_not_hosted`, `host_omitted`,
  `not_observed`.

## 4. Time

- `observed_at_utc` comes from `SystemTime`, formatted as RFC 3339 UTC. It is the only
  wall-clock value and it is never used for arithmetic between observations.
- `monotonic_ns` comes from `Instant` since the writer opened. It is process-local. Two
  observations may be subtracted **only** when `process.instance` is identical; the reader
  exposes `elapsed_ns` which refuses a cross-instance comparison instead of returning a
  plausible wrong duration.
- A duration is therefore always a value one process measured, never a value two clocks
  were compared to produce. `started_at_utc` exists to place the instance on the UTC
  timeline, not to convert `monotonic_ns` into a timestamp.

## 5. Integrity rules

The reader never repairs, guesses or drops silently. `TelemetryReader::read` returns both
the valid observations and an explicit fault list; a caller that consumes the data must
refuse to compute a metric when a fault is present.

| Condition | Detection | Result |
|---|---|---|
| Unsupported schema version | `schema_version != metatron.telemetry/1` | `UnsupportedSchemaVersion` fault at that line. |
| Malformed line | JSON parse failure | `MalformedLine` fault with the line number and a bounded parser detail. |
| Duplicate observation | Repeated `observation_id` | `DuplicateObservation` fault; the duplicate is not appended to the valid set. |
| Lost observation between two written lines | `sequence` gap within one `process.instance` | `SequenceGap { instance, expected, found }` fault. |
| Attempt and run disagree | `attempt_id.run_id != run_id` | `InconsistentObservation` fault; the line is not appended to the valid set. |
| Unterminated final line | The last byte of the file is not `\n` | `TornTail { line }` fault; the surviving bytes are kept. |
| Writer reopens a torn file | `TelemetryWriter::open` scans the tail | It appends only the missing `\n` and sets `degraded`; on the next read the torn record is a `MalformedLine` fault. Nothing is deleted. |

What the file cannot prove: a write that never happened leaves no trace. Missing telemetry
is therefore detected by the analysis layer joining the sidecar against ledger events
(every `Reserved` should have a `spawn_requested`, every spawned attempt a
`spawn_confirmed` or a `spawn_ambiguous`), and by reporting coverage. Absence is never read
as zero and never padded with a guess.

## 6. Bounds and cost

- One line per observation, serialized to memory first and rejected as a whole if the
  encoded line plus its newline exceeds `MAX_LINE_BYTES` (4 KiB). A rejected observation
  is not partially written.
- `MAX_OBSERVATIONS` (10 000) observations per file. At the cap the writer appends one
  `telemetry_limit_reached` marker (so a capped file has 10 001 lines) and stops; the file
  does not grow without bound. A writer opening a file already at or over the cap starts
  stopped and degraded, and writes nothing.
- `TelemetryWriter::open` is the only fallible step: it can fail to create or scan the
  file. `record` has no `Result`, so a write failure only updates `health()`.
- Writes are a single append per observation, no per-line `fsync`. Durability of telemetry
  is best-effort by design; durability of state is the checkpoint's job.
- Identifiers are bounded (≤128 bytes) and control characters are refused, so a caller
  cannot smuggle multi-line content into one observation. The bound covers `run_id`,
  `model`, `provider`, `session`, `task`, `attempt_id.run_id` and `attempt_id.task`.
- The reader loads at most `MAX_READ_BYTES` (64 MiB). A larger file is refused with a
  `FileTooLarge` fault instead of being read into memory.
- The reader keeps every line that passed and lists every fault; it never repairs or
  drops. A consumer that reports a metric must refuse the whole file on any fault, which
  `measure` does by leaving `measurements` null.

## 7. What is deliberately not in telemetry

- Prompts, source code, diffs, tool output, API keys and the server password. There is no
  free-text field in the schema; every string is an id or an enum. A test asserts the
  serialized keys and that no prompt-shaped value can be attached.
- Verification facts. `CheckObservation` and `ReviewObservation` are never written here;
  they are per-attempt ledger facts and the analysis layer joins them by attempt id.
  `worker_exit` is the one terminal record that is also a ledger fact, and it is written
  only after the ledger's terminal write commits (§10): the sidecar records that the host
  terminal state was observed, the ledger decides what it means. Its absence proves
  nothing, and the ledger remains the only authority for a worker's end state.
- Derived metrics. CVO, tokens per verified outcome, rework rate, unnecessary dispatch
  rate, cost per attempt, every percentile and every wall-clock duration are computed in
  the analysis layer from raw observations plus ledger state, or not at all. `measure`
  (§12) reports only sums, extrema and coverage of recorded values; it computes no rate,
  ratio or normalized figure, so no unmeasured number can leak into a claim.

## 8. Retry reasons

`TrustedAction::Retry(String)` carries the **task id**, not a reason: `ControlIntent::Retry`
accepts the task to retry and the lifecycle only checks that the task may retry. There is
no free-text reason anywhere in the journal. Telemetry records `reason_source:
"task_id_only"` rather than inventing one. A real reason would be a new field and is not
part of v1.

## 9. Conductor usage

The conductor is a library, not a host session: it creates sessions for workers and never
for itself, and it makes no model call. Its token consumption is therefore **not observable
through the host**, and `conductor_usage` is written with `tokens: null`,
`token_source: "unknown"` and `unknown: "conductor_not_hosted"` for every wave. This is
recorded so the absence is explicit and countable; a later orchestration that does own a
host session can report real numbers under the same schema without a version bump.

## 10. Worker terminal records and the terminal CAS

`worker_usage` and `worker_exit` are emitted by `conductor::reconcile_inner`, not by the
dispatch path and not by a host adapter. One reconciliation pass visits each candidate in
`AttemptId` order and makes exactly one `Host::state` call per candidate. For a candidate
whose state names a terminal outcome, the order is:

1. `session_observed` — written for every `Host::state` answer whose session id and
   worktree match the attempt, before any decision is taken.
2. The terminal decision — `TrustedAction::Terminal` when the attempt is already bound,
   `TrustedAction::ReconcileStopped` when it is not.
3. `Runtime::attest(revision, action)` — core's compare-and-swap at the revision current
   when the candidate is visited. A refusal returns `DispatchError::Reconcile` with the
   committed prefix and writes no worker record.
4. `worker_usage`, then `worker_exit` — both attempt-scoped, `role: worker`, carrying the
   model the host reported on the state, and written only after step 3 returned a
   committed revision.

A refused terminal write therefore leaves `session_observed` alone. That combination — a
terminal session observation with no worker record — means either the terminal write was
refused or the worker records were lost (the at-most-once rule below); it is not evidence
that the worker is still running.

What the order guarantees: a `worker_exit` line exists only if this process first committed
the matching terminal write to the journal. The record observes the host's terminal state
after the ledger settled it, so it cannot describe an attempt the journal does not have.

What it does not guarantee, and why the ledger stays the authority:

- **At most once.** The record is written after the commit and before the next candidate.
  A crash, a killed process or a failed append between the two leaves the ledger settled
  and the sidecar without worker records. A later pass does not retry: a terminal attempt
  is no longer a candidate, because the committed terminal write clears the reconcile
  fence and the recorded terminal fact excludes the ambiguity-only path, so the loss is
  permanent.
- **No durability by design.** There is no `fsync` (§6), so a machine crash can lose the
  worker records after the journal survived.
- **No inference from absence.** An attempt without `worker_exit` may be in flight, may
  have had its terminal write refused, or may have lost the append. Only the journal
  distinguishes these.

The usage figure is the session total in `Host::state.tokens` at the terminal state, not a
per-turn delta; it is written once per terminal attempt. A host that omits `tokens` yields
`worker_usage` with `tokens: null`, `token_source: "unknown"` and
`unknown: "host_omitted"`, never a zero block. Cost is always `unknown`: the host's
advisory `cost` is not used (§3), so a conductor-produced terminal worker record has tokens
or an explicit unknown but never an actual or estimated price.

`terminal_outcome()` requires confirmed idleness. An idle session whose raw outcome is
`Unknown(_)` maps to `stopped`; an outcome this client does not model is never reported as
`completed`. A state that is idle without a terminal outcome, or whose `busy` timestamp is
absent, is `undecidable` in `session_observed` and produces no worker record, because
"never started" and "finished without a settlement" cannot be told apart. The dispatch path
emits no worker record at all: a live stream is observed only as `session_observed` in a
later pass.

## 11. The observed CLI path (`run_observed`)

The shipped `metatron` binary calls `metatron_cli::run`, which supplies no writer, so a
normal CLI invocation writes no sidecar. Telemetry is opt-in for an embedding binary
through `metatron_cli::run_observed(args, host, writer)`; `run_with_host` also supplies no
writer. The embedding:

1. opens `TelemetryWriter::open(state_dir)`, which appends to `<state>/telemetry.jsonl`;
2. passes `&mut writer` to one Community invocation;
3. reads `writer.health()` itself — `path`, `observations_written`, `failed_writes`,
   `degraded`, `stopped` — because the process exit code, the command's JSON response and
   the checkpoint revision carry no telemetry status. A failed write appears only in
   `health()`, never as a command failure (§2).

`TelemetryWriter::open` is the only fallible step: it creates the file, so on a fresh state
directory an invocation that makes no host call leaves an empty `telemetry.jsonl`.
`record` never returns an error.

Which commands write:

| Invocation | Sidecar |
|---|---|
| `normal step`, dispatch branch | `dispatch_wave_started`, then per admitted attempt `spawn_requested`, `spawn_confirmed` or `spawn_ambiguous`, `prompt_requested`, `prompt_accepted` or `prompt_ambiguous`; last `conductor_usage` then `dispatch_wave_finished`. |
| `normal step`, reconcile branch | `session_observed` per matching `Host::state`; on a committed terminal state, `worker_usage` then `worker_exit`; last `reconcile_finished`. |
| `normal preview` | Nothing. The writer is never consulted; preview reports `reconcile` or `dispatch` as the next action without performing it. |
| `normal recheck`, review and verification | Nothing. Verification is a ledger fact and carries no telemetry. |
| `normal join`, `init`, `status`, `validate`, `tui`, every `routing` command | Nothing. Only the `normal step` path consults the writer; `join` does not receive it. |

A refusal that happens before the host call (usage, boundary, governance, worktree, policy
digest) leaves a fresh file empty rather than making an observation it did not take. An
empty file measures clean with zero observations (§12).

A `normal step` that fails after the wave opens still writes the per-attempt event it
reached and one pass-level `*_finished` event with null counts; the ledger's committed
prefix is not restated in telemetry. A check that refuses before the wave opens writes
neither.

Successive `normal step` invocations may reopen the same file. Each writer is a new
`process.instance`, its `sequence` starts at 1, and the reader requires contiguity only
inside an instance. A resumed run is therefore accepted, appears as more than one entry in
`processes`, and is flagged `resumed` by measure. Two writers in one process are two
instances for the same reason. Durations summed by measure remain single-call measurements
because no value is produced by subtracting two instances' clocks.

The writer never changes admission, a prompt, a reservation, a review decision or the exit
code.

## 12. `metatron measure FILE`

One offline report over one `telemetry.jsonl`. It reads no ledger, starts no host, reads no
clock and touches no network. The report is data and grants nothing.

```
metatron measure /path/to/state/telemetry.jsonl
```

On success the command writes one JSON object to standard output and exits `0`. A JSON
refusal on standard error and exit `1` (`measure.unreadable`) means the path is not a
readable regular file or reading it failed; the message is fixed and carries no path or
parser detail. A missing or extra argument is the ordinary usage refusal (exit `2`). A
readable file with bad lines is not an error: the command exits `0` with
`status: "refused"` and `measurements: null`, so the faults are inspectable without a
second tool.

Top level:

| Field | Meaning |
|---|---|
| `schema` | Always `metatron.measure/1`. |
| `input.bytes` | Size of the regular file at measurement time, before reading. |
| `input.observations` | Lines that passed every reader check. |
| `input.fault_count` | Faults found, including those not listed. |
| `status` | `clean` or `refused`. |
| `faults` | At most 64 faults: `kind`, `line`, and only schema-validated values (`instance`, `id`, `expected`, `found`, `bytes`, a static `detail`). |
| `measurements` | Present only when `status` is `clean`; `null` on any fault. |

A clean report contains `scope: "recorded_observations"` and the aggregates below. Every
category key is serialized even at zero, so a measured zero is distinguishable from a
category the build does not know.

- `runs`, `process_instances`, `attempts` — distinct counts over the file.
- `counts` — `roles` (`conductor`, `worker`), `attempt_scoped`, `run_scoped`, `events`
  (all 15 kinds), `worker_exits` (`completed`, `failed`, `stopped`) and
  `session_observed` (`live`, `idle`, `terminal`, `undecidable`).
- `durations_ns` — for `spawn_confirmed`, `spawn_ambiguous`, `prompt_accepted` and
  `prompt_ambiguous`: `observations`, `total_ns`, `min_ns`, `max_ns`, `overflowed`. Only
  the `elapsed_ns` the conductor measured around one host call is aggregated; no duration
  comes from subtracting two observations.
- `processes` — per instance `observations`, `first_monotonic_ns`, `last_monotonic_ns`
  and `observed_span_ns` (`null` for one observation or a backwards reading). At most 16
  instances are listed; `process_instances` is the true count, and spans are never summed
  across instances.
- `usage` — `worker` and `conductor` counts (`host_reported`/`unknown`),
  `worker_unattributed`, `unknown_reasons` (`conductor_not_hosted`, `host_omitted`,
  `not_observed`, `unrecorded`), `tokens` or `null`, `tokens_overflowed`, `cost` groups,
  `cost_groups_total`, `cost_truncated`, `unknown_cost_observations`,
  `excluded_attempts_multiple_usage`.
- `coverage` — `attempts_with_worker_usage`, `attempts_without_worker_usage`,
  `attempts_with_worker_exit`, `attempts_without_worker_exit`, `unattributed_worker_exit`,
  `runs_with_multiple_instances`.
- `flags` — `truncated` (the `telemetry_limit_reached` marker is present) and `resumed`
  (at least one run appears under more than one process instance).

Illustrative shape, not a measurement:

```json
{
  "schema": "metatron.measure/1",
  "input": { "bytes": 2841, "observations": 13, "fault_count": 0 },
  "status": "clean",
  "faults": [],
  "measurements": {
    "scope": "recorded_observations",
    "runs": 1,
    "process_instances": 3,
    "attempts": 1,
    "counts": {
      "roles": { "conductor": 11, "worker": 2 },
      "attempt_scoped": 8,
      "run_scoped": 5,
      "events": {
        "dispatch_wave_started": 1, "dispatch_wave_finished": 1,
        "spawn_requested": 1, "spawn_confirmed": 1, "spawn_ambiguous": 0,
        "prompt_requested": 1, "prompt_accepted": 1, "prompt_ambiguous": 0,
        "session_observed": 2, "worker_usage": 1, "conductor_usage": 1,
        "worker_exit": 1, "retry_requested": 0, "reconcile_finished": 2,
        "telemetry_limit_reached": 0
      },
      "worker_exits": { "completed": 1, "failed": 0, "stopped": 0 },
      "session_observed": { "live": 1, "idle": 0, "terminal": 1, "undecidable": 0 }
    },
    "durations_ns": {
      "spawn_confirmed": { "observations": 1, "total_ns": 8123456, "min_ns": 8123456, "max_ns": 8123456, "overflowed": false },
      "spawn_ambiguous": { "observations": 0, "total_ns": null, "min_ns": null, "max_ns": null, "overflowed": false },
      "prompt_accepted": { "observations": 1, "total_ns": 1901112, "min_ns": 1901112, "max_ns": 1901112, "overflowed": false },
      "prompt_ambiguous": { "observations": 0, "total_ns": null, "min_ns": null, "max_ns": null, "overflowed": false }
    },
    "processes": [
      { "instance": "p-7f3a1c9d5ab0246e8f1d3c5b7a9e0f42", "observations": 7, "first_monotonic_ns": 1024, "last_monotonic_ns": 9402311, "observed_span_ns": 9401287 },
      { "instance": "p-1c9d5ab0246e8f1d3c5b7a9e0f427f3a", "observations": 2, "first_monotonic_ns": 2048, "last_monotonic_ns": 301204, "observed_span_ns": 299156 },
      { "instance": "p-5ab0246e8f1d3c5b7a9e0f427f3a1c9d", "observations": 4, "first_monotonic_ns": 4096, "last_monotonic_ns": 1802007, "observed_span_ns": 1797911 }
    ],
    "usage": {
      "worker": { "host_reported": 1, "unknown": 0 },
      "worker_unattributed": 0,
      "conductor": { "host_reported": 0, "unknown": 1 },
      "unknown_reasons": { "conductor_not_hosted": 1, "host_omitted": 0, "not_observed": 0, "unrecorded": 0 },
      "tokens": { "contributing_worker_attempts": 1, "contributing_conductor_waves": 0, "input": 12000, "output": 3500, "reasoning": 0, "cache_read": 0, "cache_write": 0 },
      "tokens_overflowed": false,
      "cost": [],
      "cost_groups_total": 0,
      "cost_truncated": false,
      "unknown_cost_observations": 2,
      "excluded_attempts_multiple_usage": 0
    },
    "coverage": {
      "attempts_with_worker_usage": 1,
      "attempts_without_worker_usage": 0,
      "attempts_with_worker_exit": 1,
      "attempts_without_worker_exit": 0,
      "unattributed_worker_exit": 0,
      "runs_with_multiple_instances": 1
    },
    "flags": { "truncated": false, "resumed": true }
  }
}
```

The report never echoes a run id, task id, session id, prompt or parser message. A fault
carries only its kind, line and a schema-validated process-instance or observation id. The
report is per file, not per run: `runs` is a count, and no number is attributed to a run.

### Observed, unknown and missing

The report distinguishes three states and never turns one into another:

- **Observed** — a line exists and passed every check. Only observed values contribute to
  a sum, a count or a duration. A clean file with no observations is a measured zero: all
  category keys are present with `0`, and token and cost totals are `null` because no
  observation contributed.
- **Unknown** — the line exists and records that the value is not known. A `worker_usage`
  with no token block counts in `usage.worker.unknown` and in `unknown_reasons` by reason
  (`host_omitted` for a host that omitted the field, `not_observed` for an observation
  that never asked, `unrecorded` for a usage block with no reason). A cost with source
  `unknown` counts in `unknown_cost_observations`. In production every worker and
  conductor cost is unknown (§3, §10), so `usage.cost` is empty and every usage
  observation is counted as an unknown cost.
- **Missing** — no line exists. A sidecar cannot prove absence, so measure does not invent
  a coverage number that would. `coverage` reports only what the file contains: among
  attempts that appear in at least one attempt-scoped observation, how many have a worker
  usage and a worker exit. `attempts_without_*` therefore mixes "not yet terminal",
  "terminal write refused", "append lost" and "never observed", and cannot distinguish
  them. The ledger join that would say "this reserved attempt should have a usage" is an
  analysis-layer task and is not implemented here.

Consequently:

- A settled attempt with a `worker_usage` line carrying `tokens: null` is **unknown** and
  still counts in `attempts_with_worker_usage`; an attempt with no usage line at all is
  **missing** and counts in `attempts_without_worker_usage`. The two are different defects
  and the report does not merge them.
- `worker_exits.stopped` includes a host outcome this client does not model, so it means
  "did not end as completed or failed", not necessarily "the operator stopped it". An
  attempt with no exit line is missing, not stopped.
- `attempts_without_worker_exit` on a settled attempt is possible because emission is at
  most once after the CAS (§10). Nothing in the report may be read as the ledger's end
  state.

### Accounting rules

- **Any fault refuses every number.** `measurements` is `null`, and no sum, count, duration
  or coverage figure is reported. A duplicate, a gap, a torn tail, a malformed line or an
  inconsistent observation is never averaged away.
- **One attempt, one usage.** A worker usage contributes to `tokens` and `cost` only when
  its attempt has exactly one worker usage observation. An attempt with several is
  excluded and counted in `excluded_attempts_multiple_usage`; it still counts in
  `usage.worker` and in `attempts_with_worker_usage`. An unattributed worker usage counts
  in `worker_unattributed` and contributes to no attempt. Production emits at most once
  after the CAS; the guard covers a reopened or duplicated trace.
- **Unknown is never zero.** `tokens` is `null` when no observation contributed, never a
  zero block. A present block is a host report even when every counter is zero.
- **Currencies are never mixed.** Cost sums are grouped by `(source, currency)`. The
  currency label is echoed only when it is 1–8 ASCII alphanumeric bytes; anything else is
  bucketed as `unrecognized`, and different labels are never added. `cost_groups_total` is
  the true group count; `cost_truncated` says more than 16 exist, and each listed sum is
  still accurate for its group.
- **Overflow is explicit.** Every token and cost sum is a `u64`; a sum that does not fit is
  `null` with `overflowed` or `tokens_overflowed`, never a saturated number.
- **No duration from two clocks.** Only the four conductor `elapsed_ns` payloads are
  aggregated, and each is one call. `processes[].observed_span_ns` is one instance's own
  span. No wall-clock value is read or reported.
- **No authority.** No dispatch, approval, reservation, capacity or review decision may
  read the report.

### Limits

- **Input.** Exactly one regular file. A symlink is not followed, and a directory, FIFO or
  device is refused before reading; all are `measure.unreadable`, not a report. At most
  64 MiB is read; a larger file is a `file_too_large` fault and `status: "refused"`.
- **Faults.** `faults` lists at most 64; `input.fault_count` is the total, so a file with
  more faults is not understated.
- **Processes and cost groups.** At most 16 process spans and 16 cost groups are listed;
  the true counts (`process_instances`, `cost_groups_total`) and their truncation flags
  are reported.
- **No locking.** The file is read once without a lock. `input.bytes` is taken before the
  read, so a file appended meanwhile can show a smaller byte count; if that leaves a torn
  tail, the report refuses. Measuring a live sidecar is safe for the ledger and may be
  incomplete; measure a finished file for a stable report.
- **No join.** The report describes one file. A run whose sidecar was split, rotated or
  lost is a partial trace: missing lines refuse it when detectable (gap, duplicate, torn
  tail) and are otherwise invisible. `flags.truncated` and `flags.resumed` bound what the
  file can mean; neither claims a complete run.
- **Empty is clean.** An empty file has `input.observations: 0`, `status: "clean"` and a
  zero-filled report: a measured zero over nothing, not an error.
