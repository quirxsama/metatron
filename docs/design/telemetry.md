# Raw telemetry sidecar (versioned observation format)

Status: implemented in Community 4.1.0 (`metatron-host-opencode::telemetry`). Additive; the
checkpoint stays at version 3.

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
| `role` | `conductor` or `worker` | Which side of the run produced the observation. |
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
| `spawn_ambiguous` | `session: string`, `elapsed_ns: u64` | Conductor, when the host call failed after the request was sent. |
| `prompt_requested` | `session: string` | Conductor, immediately before `prompt`. |
| `prompt_accepted` | `session: string`, `elapsed_ns: u64` | Conductor, when the host accepted the prompt. Acceptance is not proof the turn ran. |
| `prompt_ambiguous` | `session: string`, `elapsed_ns: u64` | Conductor, when `prompt` failed after the request was sent. |
| `session_observed` | `state: "live" \| "idle" \| "terminal" \| "undecidable"` | Conductor, one per `Host::state` call in reconciliation. |
| `worker_usage` | `usage: UsageObservation` | Adapter, from a host usage report. |
| `conductor_usage` | `usage: UsageObservation` | Conductor, once per wave. |
| `worker_exit` | `exit: "completed" \| "failed" \| "stopped"` | Adapter, from a host outcome. |
| `retry_requested` | `task: string`, `reason_source: "task_id_only"` | Conductor, when a retry control is applied. |
| `reconcile_finished` | `outcome: "ok" \| "failed"`, `reconciled: usize?`, `needs: usize?` | Conductor, after one reconciliation pass. |
| `telemetry_limit_reached` | `written: u64` | Writer, once, when the cap is hit. |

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
| Malformed / truncated line | JSON parse failure, or a final line without `\n` | `MalformedLine` fault with the line number. |
| Duplicate observation | Repeated `observation_id` | `DuplicateObservation` fault; the duplicate is not appended to the valid set. |
| Lost observation between two written lines | `sequence` gap within one `process.instance` | `SequenceGap { instance, expected, found }` fault. |
| Attempt and run disagree | `attempt_id.run_id != run_id` | `AttemptRunMismatch` fault. |
| Half-written trailing record | File does not end with `\n` | Writer appends a newline boundary and marks its health degraded; the reader reports the same line as malformed. Nothing is deleted. |

What the file cannot prove: a write that never happened leaves no trace. Missing telemetry
is therefore detected by the analysis layer joining the sidecar against ledger events
(every `Reserved` should have a `spawn_requested`, every bound attempt a `spawn_confirmed`),
and by reporting coverage. Absence is never read as zero and never padded with a guess.

## 6. Bounds and cost

- One line per observation, serialized to memory first and rejected if it exceeds
  `MAX_LINE_BYTES` (4 KiB). A rejected observation is not partially written.
- `MAX_OBSERVATIONS` (10 000) per run. At the cap the writer emits one
  `telemetry_limit_reached` line and stops; the file does not grow without bound.
- Writes are a single append per observation, no per-line `fsync`. Durability of telemetry
  is best-effort by design; durability of state is the checkpoint's job.
- Identifiers are bounded (≤128 bytes) and control characters are refused, so a caller
  cannot smuggle multi-line content into one observation.

## 7. What is deliberately not in telemetry

- Prompts, source code, diffs, tool output, API keys and the server password. There is no
  free-text field in the schema; every string is an id or an enum. A test asserts the
  serialized keys and that no prompt-shaped value can be attached.
- Verification facts. `CheckObservation`, `ReviewObservation` and `WorkerExit` are already
  per-attempt ledger facts; duplicating them here would create a second authority. The
  analysis layer joins them from the ledger by attempt id.
- Derived metrics. CVO, tokens per verified outcome, rework rate, unnecessary dispatch
  rate, cost per attempt and every percentile are computed in the analysis layer from raw
  observations plus ledger state. The runtime computes none of them, so no unmeasured
  number can leak into a claim.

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
