# Specialist Request Protocol, complexity governor and shared performance

Status: proposed design (P1D). Read-only deliverable. No source changes, no commits, no
delegation, no model claims.

Reviewed inputs: `ARCHITECTURE.md`, `THREAT_MODEL.md`, `ROADMAP.md`, `CURRENT_STATE.md`,
`ACCEPTANCE_CRITERIA.md`, `FEATURE_MATRIX.md`, `BENCHMARK_PLAN.md`, `MIGRATION_PLAN.md`,
`crates/metatron-core/src/{plan,lifecycle,runtime,store,lib}.rs`,
`crates/metatron-core/tests/{plan,lifecycle,runtime,store}.rs`, the three shipped plan
examples, and `docs/design/routing-mir.md` (P4D) for checkpoint and routing boundaries.

Implementation is gated on P1R and on the approval items in §14.

The design is additive. The plan v2 wire schema, the six role/codename pairs, the lifecycle
task states, the checkpoint store semantics, the host-adapter trust model, independent review,
immutable artifacts and every mandatory gate remain intact. No task is added to a validated
plan; APPROVE is an entitlement for the next attempt of an existing task, not a second
scheduler.

---

## 1. Requirements and non-goals

### 1.1 Requirements

1. A worker may ask for another specialist only through a structured, bounded request:
   requester identity and attempt, requested role/skills, goal, blocker, evidence, attempts
   already made, proposed read/write scope and expected deliverable.
2. Metatron evaluates the request and records exactly one durable decision: `APPROVE`,
   `GUIDE`, `REDIRECT`, `DEFER` or `SELF-RESOLVE`. Only the conductor dispatches.
3. Duplicate requests for the same blocker and requested specialist are collapsed. Open
   requests, grants and their dispatches are bounded. A request can never expand task scopes,
   plan checks, approvals, permissions, worker slots or spending.
4. APPROVE uses the existing reservation path. The granted role/skills select the executor
   profile of the task's next attempt; the plan task's goal, checks, scopes and approvals are
   unchanged.
5. Denials, guidance, grants, releases and expiries are replayable events. A lost
   acknowledgement or a crash never silently dispatches or forgets a decision.
6. A deterministic complexity governor rejects decomposition that is disproportionate to
   risk and write surface. It has no LLM call, no learning and no override that rewards
   over-decomposition. Task count, documentation scopes, per-task test depth, planning,
   verification and research fan-out are bounded.
7. The scheduler remains event-driven. Time-aware admission starts long-running critical
   work early and makes deadlines explicit without polling. The core never reads a clock;
   timestamps are conductor-supplied scheduling inputs.
8. Evidence and repeated checks are keyed by immutable artifact digest and check identity.
   An identical check on the same digest is reusable; a negative observation invalidates the
   reusable positive. Reuse never weakens independent review or the required-check set.
9. Task payloads stay compact and role-scoped. The core exposes a bounded dispatch view and
   rejects oversized plan tasks at admission.
10. Orchestration overhead and critical path are measurable separately from worker latency.
    No mandatory gate is removed to buy a timing result.

### 1.2 Non-goals

- No concurrent consultant dispatch. APPROVE does not spawn a second writer beside a live
  attempt; it entitles the task's next attempt. A concurrent derived-task model would need a
  separate quiescence and scope-handoff design and is explicitly deferred.
- No new plan tasks, no derived plan graph and no plan mutation after `ValidatedPlan`.
- No change to the plan v2 wire schema. Time hints and specialist grants are run-level,
  trusted events, not plan fields.
- No new crate, async runtime, Tokio, database, network or process I/O in `metatron-core`.
- No cross-run, cross-project or persistent evidence cache. Reuse is run-local and rebuilt
  from the event log.
- No model/provider selection in the core. The granted role/skills are an executor profile;
  the routing policy (P4D) still selects the model inside the approved pool. A request never
  enlarges the approved pool or spending ceiling.
- No cryptographic dedupe hash. Dedupe uses a bounded normalized text key; collisions are
  not a security boundary because open/run caps remain.
- No operator override that loosens the governor, the dispatch budget, reviewer independence,
  artifact binding or scope checks. A plan that the governor rejects must be merged or split
  into another run.
- No TUI/CLI, MCP surface or host adapter implementation in this phase.
- No claim that a worker received a GUIDE/REDIRECT or that a host timeout stopped a worker.
  Those remain adapter/host facts.

---

## 2. Current-state constraints and invariants

These facts are load-bearing for the design; each is visible in the named source.

| Current fact | Consequence for this design |
|---|---|
| `metatron-core` is pure, `#![forbid(unsafe_code)]`, with `serde`/`serde_json`/`tempfile` only (`src/lib.rs`, `Cargo.toml`). | New logic is pure Rust; no new dependency; the event loop stays outside the core. |
| `ValidatedPlan` is immutable after validation and owns the topological priority (`plan.rs`). | SRP cannot add tasks. APPROVE must reuse `Run::reserve` on an existing task. |
| `Run::record_reservation` revalidates membership in `self.ready()` during replay (`lifecycle.rs`). | Any time-aware selection must be persisted and re-evaluated deterministically, or it breaks exact replay. |
| Reservations charge `dispatches` before the host is invoked; `Runtime::reserve` atomically appends `Reserved` and `ReservationPersisted` (`lifecycle.rs`, `runtime.rs`). | A specialist dispatch is a normal reservation; no second spawn path and no bypass of the persist-before-spawn gate. |
| `MAX_ATTEMPTS = 3`, `MAX_VERIFICATIONS_PER_ATTEMPT = 2`; a retry is a new attempt and a dispatch (`lifecycle.rs`). | A grant covers one next attempt; failures consume attempts and dispatches like any other. |
| Independent review requires a reviewer distinct from the author and integrator, with an approved reviewer role and evidence on the integrated artifact (`record_verification`). | The specialist actor becomes the attempt author; the same review gate applies. The grant cannot alter it. |
| `CheckObservation` is bound to attempt + immutable `ArtifactFingerprint`; `last_negative` is keyed by `(task, digest)`; `Recheck` requires fresh evidence (`lifecycle.rs`). | Check reuse extends this model; negative invalidation must be at least as strict as `fresh_evidence`. |
| `check_capacity` precomputes worst-case future event bytes before a reservation (`runtime.rs`). | New events/fields must update the reserve or a run can become unable to finish a dispatch. |
| The store is one 1 MiB JSON checkpoint, exclusive-locked, atomically replaced; no host I/O under the lock (`store.rs`, `runtime.rs`). | SRP/evidence state is event-derived; no side files; a request or decision that does not fit fails atomically. |
| `EventKind` and `TrustedAction` are closed, `deny_unknown_fields` enums (`lifecycle.rs`). | Adding variants is a checkpoint-reader change; bump the version once for the 4.0 extension envelope. |
| `Plan` limits: 40 tasks, 256 KiB, 64 scopes/task, 512 scopes/plan, 1024 bytes/scope; role/write policy; `valid_scope` (`plan.rs`, `plan-v2.schema.json`). | The governor and payload cap are additional lexical/runtime checks; they do not replace plan validation. The schema remains the wire contract. |
| `ValidatedPlan::ready` prioritizes the longest successor path with plan-order ties; conflicts are lexical (`plan.rs`). | Time-aware admission is a deterministic refinement of this priority; eligibility and conflicts are unchanged. |
| The store/checkpoint version is private (`CHECKPOINT_VERSION = 1`). | v1→v2 is an in-memory upgrade; old binaries fail explicitly, not silently. |
| `docs/design/routing-mir.md` also proposes checkpoint v2 when routing lands. | The version bump is shared; see §7.4. |

---

## 3. Terms

| Term | Meaning |
|---|---|
| Request | A bounded worker claim recorded as `EventKind::SrpRequested`; not authority. |
| Decision | A trusted `SrpDecide` event; exactly one per request; five outcomes. |
| Grant | A live entitlement derived from an APPROVE decision; at most one per task. |
| Executor profile | `SpecialistProfile { role, skills }` selected by the conductor for the next attempt. It changes method, not plan responsibility or permissions. |
| Admission plan | One trusted `Admit` event with per-task expected duration and optional deadline; scheduling input only. |
| Check identity | `(artifact digest, required check name, optional runner profile digest)`. |
| Reuse | A `CheckObservation` with `reused_from = Some(sequence)` that reproduces a latest cached pass. |
| Conductor | The trusted runtime/driver principal that submits decisions, reservations and trusted observations. A worker is never the conductor. |

---

## 4. Specialist Request Protocol

### 4.1 Semantics in one page

1. A bound worker of an open attempt submits a `SpecialistRequest` through the authenticated
   worker channel. The runtime records it; recording grants nothing.
2. The conductor evaluates it and appends exactly one `SrpDecision` through trusted control.
   A second decision for the same request is rejected.
3. `APPROVE` creates a **grant** for the requester's task. The grant does not spawn, does not
   change the task and does not reserve a dispatch credit. It selects the executor profile of
   the task's next reservation and records a bounded brief.
4. The requester continues or ends its current attempt. If the task reaches `Verified`,
   `Skipped` or `Cancelled`, the grant is released and never used. If the task fails and the
   conductor retries it, the next `Run::reserve` for that task carries the grant ref. The host
   driver reads the committed profile and dispatches the specialist. The reservation charges
   the normal dispatch budget and obeys every existing gate.
5. `GUIDE`, `REDIRECT`, `DEFER` and `SELF-RESOLVE` close the request with a durable audit
   record and never spawn. `DEFER` is terminal: a later attempt needs a new request with fresh
   evidence.
6. A grant can be released explicitly (`SrpRelease`) or implicitly when the task becomes
   ineligible to retry. Release never un-decides the request; the decision remains historical.
7. A request can never add a task, a dependency, a check, an approval, a worker slot or a
   write outside the task's declared scopes.

Why a grant rather than a derived task: the plan is immutable, the scheduler is validated
once, and the host driver has one reservation protocol. A derived task would require plan
mutation, priority recomputation, a second eligibility path and new quiescence rules. The
grant model gives a specialist dispatch the same persistence, ambiguity, recovery, budget and
verification behavior as every other attempt with a fraction of the risk. The cost is that a
worker cannot have a concurrent consultant; it must end its attempt and let the specialist
take the next one. This is a deliberate safety property, not an oversight.

### 4.2 Exact types (`src/srp.rs`)

```rust
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::lifecycle::{AttemptId, LifecycleError, WorkerIdentity};
use crate::plan::{Mode, Role, Task};

pub const MAX_REQUEST_TEXT_BYTES: usize = 512;
pub const MAX_BLOCKER_BYTES: usize = 256;
pub const MAX_SRP_SCOPES: usize = 8;
pub const MAX_SRP_SKILLS: usize = 8;
pub const MAX_SRP_SKILL_BYTES: usize = 64;
pub const MAX_SRP_DECISION_TEXT_BYTES: usize = 512;
pub const MAX_OPEN_REQUESTS_PER_ATTEMPT: usize = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SrpRequestId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpecialistProfile {
    pub role: Role,
    pub skills: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpecialistRequest {
    pub requester: WorkerIdentity,
    pub attempt: AttemptId,
    pub requested: SpecialistProfile,
    pub goal: String,
    pub blocker: String,
    pub evidence: String,
    pub attempts_made: u8,
    pub proposed_reads: Vec<String>,
    pub proposed_writes: Vec<String>,
    pub deliverable: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpecialistGrantRef {
    pub request: SrpRequestId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SpecialistGrant {
    pub request: SrpRequestId,
    pub task: String,
    pub profile: SpecialistProfile,
    pub brief: String,
    pub consumed_by: Option<AttemptId>,
    pub released: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SrpDecision {
    pub request: SrpRequestId,
    pub actor: String,
    pub outcome: SrpOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum SrpOutcome {
    Approve { specialist: SpecialistProfile, brief: String },
    Guide { guidance: String },
    Redirect { task: String, guidance: String },
    Defer { reason: String },
    SelfResolve { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SrpRelease {
    pub request: SrpRequestId,
    pub actor: String,
    pub reason: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestState {
    Open,
    Approved,
    Guided,
    Redirected,
    Deferred,
    SelfResolved,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestOutcome {
    Recorded(SrpRequestId),
    /// A duplicate open request, or a closed key with the same evidence.
    /// No event is appended; the returned id is the earlier request.
    Duplicate(SrpRequestId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SrpLimits {
    pub open_requests: usize,
    pub open_grants: usize,
    pub requests_per_run: usize,
}

impl SrpLimits {
    pub const fn for_mode(mode: Mode) -> Self {
        match mode {
            Mode::Lite => Self { open_requests: 1, open_grants: 1, requests_per_run: 2 },
            Mode::Standard => Self { open_requests: 2, open_grants: 2, requests_per_run: 6 },
            Mode::Orchestra => Self { open_requests: 4, open_grants: 4, requests_per_run: 12 },
        }
    }
}
```

State is derived from events; it is not a separate checkpoint record.

```rust
#[derive(Debug, Default)]
pub(crate) struct SrpState {
    requests: BTreeMap<SrpRequestId, RequestSlot>,
    open: BTreeMap<DedupeKey, SrpRequestId>,
    open_by_attempt: BTreeMap<AttemptId, SrpRequestId>,
    closed: BTreeMap<DedupeKey, String>, // normalized evidence of the latest closed request
    grants: BTreeMap<SrpRequestId, SpecialistGrant>,
    recorded: usize,
}

#[derive(Debug)]
struct RequestSlot {
    request: SpecialistRequest,
    decision: Option<DecisionRecord>,
}

#[derive(Debug)]
struct DecisionRecord {
    actor: String,
    outcome: SrpOutcome,
}

type DedupeKey = (String, &'static str); // normalized blocker, role key
```

`SrpState` exposes only narrow helpers to `lifecycle.rs` (`open_count`, `grant_count`,
`recorded`, `find_open`, `closed_evidence`, `has_open_for_attempt`, `request`, `state`,
`insert`, `close`, `grant`, `live_grant`, `insert_grant`, `consume`, `release`,
`release_for_task`, `release_all`, `cancel_open`). All policy validation lives in `Run` so it
can see the plan task, attempt, approvals and budget without widening field visibility.

`SrpOutcome` stays externally tagged like the existing enums, e.g.
`{"approve":{"specialist":{...},"brief":"..."}}`, and `SrpDecision` is
`{"request":N,"actor":"...","outcome":{...}}`.

### 4.3 Request validation (all checked before an event is appended)

| # | Rule | Failure |
|---|---|---|
| R1 | `RunState != Cancelled`. | `invalid SRP request` |
| R2 | `observed == request.requester` (adapter-authenticated sender). | `request sender identity mismatch` |
| R3 | `request.attempt.run_id` matches the context and `attempt.task` is a plan task; `attempt.number == progress.attempts`; the attempt is open. | `unknown or closed attempt` |
| R4 | The attempt has a bound worker equal to `observed`; it is not `ambiguous` and not in `reconcile`. | `request requires a bound reconciled worker` |
| R5 | The task can still attempt: state is not `Verified`/`Skipped`/`Cancelled`/`Blocked` and `attempts < MAX_ATTEMPTS`. | `task cannot request a specialist` |
| R6 | `attempts_made < attempt.number` (the in-flight attempt is not counted) and `attempts_made <= 3`. | `invalid attempts_made` |
| R7 | Text fields: `goal`, `evidence`, `deliverable` are 1..=512 bytes and nonblank; `blocker` is 1..=512 bytes raw; normalized blocker is 1..=256 bytes. | `invalid request field` |
| R8 | `requested.role` is a known `Role`; skills ≤ 8, each 1..=64 bytes, nonblank, unique. | `invalid specialist profile` |
| R9 | Proposed reads are exact members of `task.reads ∪ task.writes`; proposed writes are exact members of `task.writes`; ≤ 8 combined, each ≤ 1024 bytes, nonblank, unique. `.` is allowed only if it is a declared read. | `request expands the task scope` |
| R10 | `recorded < limits.requests_per_run`. | `request budget exhausted` |
| R11 | Open requests `< limits.open_requests`; no other open request for this attempt. | `open request limit reached` |
| R12 | Dedupe key `(normalize(blocker), role_key(requested.role))` is not open and is not closed with the same normalized evidence. | returns `RequestOutcome::Duplicate(existing)` with no event |
| R13 | `request.attempt` is unique in `open_by_attempt`. | `open request limit reached` |

`normalize(text)` is `text.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase()`.
It is a bound, not a security digest. Non-ASCII case variants can evade the key; the open and
per-run caps still bound amplification.

Scope proposals use **exact declared scopes**, not path parsing. This avoids duplicating the
plan's `valid_scope` (device names, aliases, control characters) and guarantees no lexical
escape: a proposal is either one of the task's already-validated scope strings or rejected.
The proposal is audit data; the task's scopes are the dispatch authorization.

### 4.4 Decision validation (exactly one per request)

| Decision | Required conditions | Effect |
|---|---|---|
| `Approve` | Actor nonblank and not the requester's worker actor or handle. No live grant for the task. Task can still attempt. `specialist.role` is compatible with the task's write policy. `specialist` is not identical to the task's plan role+skills. Specialist profile valid; `brief` 1..=512 bytes. `dispatches < mode/plan limit` (at least one credit exists at decision time). Open grants `< limits.open_grants`. | Inserts a live grant. No dispatch and no dispatch-counter change. |
| `Guide` | Actor as above. `guidance` 1..=512 bytes. | Closes the request; no grant. |
| `Redirect` | Actor as above. `task` exists, is not the requester's task, and is not terminal (`Verified`/`Skipped`/`Cancelled`/`Blocked`). `guidance` 1..=512 bytes. | Closes the request; records the target. No dispatch. |
| `Defer` | Actor as above. `reason` 1..=512 bytes. | Closes the request. Terminal; a new request needs fresh evidence. |
| `SelfResolve` | Actor as above. `reason` 1..=512 bytes. | Closes the request; no grant. |

Role/write compatibility mirrors the plan's task policy for the task's declared writes:

```rust
fn role_can_execute(role: Role, writes: &[String]) -> bool {
    if writes.is_empty() {
        return true;
    }
    match role {
        Role::Forge => true,
        Role::Visionary | Role::Architect => writes.iter().all(|path| path.ends_with(".md")),
        Role::Scout | Role::Oracle | Role::Sentinel => false,
    }
}

fn profile_differs(task: &Task, profile: &SpecialistProfile) -> bool {
    profile.role != task.role || profile.skills != task.skills // order-insensitive comparison required
}
```

`profile.skills != task.skills` is illustrative; implementation compares as sets (or sorted
vectors). A profile that only reorders the task's skills is not a different executor.

The conductor may select a profile different from the requested one. The request is a
structured proposal; the decision is authoritative and records the actual profile. The
decision's audit shows both `requested` (in the request event) and `specialist` (in the
decision). A future CLI should display substitution explicitly; the core cannot judge whether
the substitution is better.

Skills are method, not permission. The adapter must resolve the profile to installed skills
and must keep the task's effective host permissions unchanged. If a profile cannot be
resolved, the driver must refuse to spawn and the conductor releases the grant; the core
cannot prove skill installation.

### 4.5 Dedupe, caps and budget

| Bound | Lite | Standard | Orchestra |
|---|---:|---:|---:|
| Open requests | 1 | 2 | 4 |
| Live grants | 1 | 2 | 4 |
| Accepted requests/run | 2 | 6 | 12 |
| Open requests/attempt | 1 | 1 | 1 |
| Specialist dispatches | charged as normal reservations (1 per attempt) | | |

- Dedupe is only for **open** requests. A closed key may be asked again only with different
  normalized evidence; otherwise it returns `Duplicate` without an event. This prevents a
  worker from re-asking the same question after a GUIDE/DEFER and prevents ledger flooding
  from identical retries.
- `recorded` counts accepted requests, not duplicates. A rejected request (scope, identity,
  cap) is not an event; the adapter returns a structured error and may log it outside the
  trusted ledger.
- A grant is **not** a reserved dispatch credit. APPROVE requires that a credit exists at
  decision time, but the credit is charged only when the next reservation commits. The
  conductor must order retry → reserve promptly. If another task consumes the last credit,
  the reservation fails and the conductor releases the grant (`SrpRelease`) or accepts the
  blocked task. This trade-off avoids a second funded-batch scheduler and replay edge cases;
  the alternative is recorded in §13.
- A grant does not add a worker slot, a task, an attempt, an approval, a check or a scope.
- A request that cannot attempt (attempts exhausted, task terminal) is refused at submission.
  The conductor handles the task outcome through the existing failure/retry/verification
  paths.

### 4.6 Lifecycle integration (exact deltas)

#### Events

```rust
pub enum EventKind {
    Reserved(Reservation),
    Trusted(TrustedAction),
    WorkerReported(WorkerReport),
    /// Adapter-authenticated worker claim; recording it grants nothing.
    SrpRequested(SpecialistRequest),
    RecoveryStarted,
}

pub enum TrustedAction {
    // ... existing variants ...
    SrpDecide(SrpDecision),
    SrpRelease(SrpRelease),
    /// One per run, before any reservation. Scheduling input only.
    Admit { actor: String, admission: AdmissionPlan },
}

pub struct Reservation {
    pub attempt: AttemptId,
    pub sequence: u64,
    /// Present when the conductor approved an executor profile for this attempt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub specialist: Option<SpecialistGrantRef>,
    /// Conductor scheduling time used to select the batch; replayed during validation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admitted_at_ms: Option<u64>,
}
```

`SrpRequested` is a worker claim, parallel to `WorkerReported`; it never grants authority.
`SrpDecide` and `SrpRelease` are trusted actions and never reachable from a worker channel.

#### `Run` methods

```rust
impl Run {
    pub fn submit_request(
        &mut self,
        observed: &WorkerIdentity,
        request: SpecialistRequest,
    ) -> Result<RequestOutcome>;

    fn record_request(&mut self, sequence: u64, request: &SpecialistRequest) -> Result<()>;

    fn decide(&mut self, decision: &SrpDecision) -> Result<()>;
    fn release_grant(&mut self, release: &SrpRelease) -> Result<()>;

    pub fn open_requests(&self) -> usize;
    pub fn request(&self, id: SrpRequestId) -> Option<&SpecialistRequest>;
    pub fn request_state(&self, id: SrpRequestId) -> Option<RequestState>;
    pub fn grant_for_task(&self, task: &str) -> Option<&SpecialistGrant>;
    pub fn specialist_grant(&self, reference: &SpecialistGrantRef) -> Option<&SpecialistGrant>;
    pub fn admission(&self) -> Option<&AdmissionPlan>;
}
```

`submit_request` validates §4.3, inserts the slot, increments `recorded`, and appends
`EventKind::SrpRequested`. `record_request` is the replay path and applies the same checks.
`decide` validates §4.4, inserts the grant or closes the request, and is called from
`record_trusted`. `release_grant` requires a live grant and marks it released.

#### Reservation coupling

`Run::reserve` (and `reserve_at`, §6.1) includes the live grant ref when one exists:

```rust
let specialist = self.srp.live_grant(task).map(|grant| SpecialistGrantRef { request: grant.request });
```

`record_reservation` adds two checks before any mutation:

1. If `reservation.specialist` is `Some`, the referenced grant exists, belongs to this task,
   is not consumed and is not released. Then it is consumed (`consumed_by = Some(attempt)`).
2. If `reservation.specialist` is `None`, no live grant exists for the task. A live grant
   must not be silently bypassed; to retry normally the conductor releases it first.

The reservation remains an ordinary reservation: attempt number, scope conflicts, approvals,
budget, persistence acknowledgement, bind, terminal and recovery are unchanged. The host
driver reads the committed reservation and looks up the grant:

```rust
let profile = run.specialist_grant(&reservation.specialist.unwrap())
    .map(|grant| (&grant.profile, grant.brief.as_str()));
```

The driver must verify the profile is installed and within the approved routing pool before
spawning; a missing profile is a driver refusal, not a core spawn.

#### Grant release

A live grant is released when the task can no longer consume it:

- task reaches `Verified`, `Skipped` or `Cancelled`;
- task fails with `attempts == MAX_ATTEMPTS` (no retry possible);
- the conductor records `SrpRelease` with a bounded reason;
- the run is cancelled (all grants).

Release is derived from the same events during replay; no separate expiry sweep and no
polling. The decision remains `Approved`; release only ends the entitlement.

#### Verification

The specialist attempt is verified exactly like any other attempt:

- `record_verification` still requires one observation for every plan check and an
  independent review bound to the integrated artifact.
- The reviewer role is derived from the **plan task role**, not the specialist role.
- The reviewer must differ from the attempt's worker actor and the integrator. The
  specialist actor is the attempt author, so it cannot review itself.
- `Integration` still requires a worker other than the integrator; the specialist writes under
  the task's declared scope and its changes are part of the task artifact.

The grant cannot substitute a check, add an approval, change a scope or relax a review.

### 4.7 Recovery and replay

| Crash/uncertainty point | Replay result |
|---|---|
| After `SrpRequested`, before decision | Request is open. Replay revalidates identity, attempt, caps and dedupe from prior events. No host effect exists. |
| After `SrpDecide`, before any reservation | Grant is live. Replay reconstructs it from the decision event. The conductor may release or let the next retry consume it. |
| After `Reserved` with a grant, before `ReservationPersisted` | The `Runtime::reserve` transaction is atomic: either both events exist or neither. A partial externally written journal is rejected by sequence/capacity checks. |
| After `ReservationPersisted`, before spawn | Existing recovery fence/reconcile applies. The grant is consumed by the reservation; if the spawn is ambiguous, no redispatch until reconciliation. No duplicate specialist spawn. |
| After an ambiguous spawn | `ReconcileActive`/`ReconcileStopped` binds the confirmed worker; the grant remains consumed. A new specialist dispatch requires a new request/approval. |
| After `SrpRelease` | Grant is released; replay applies it. A reservation afterwards that references the grant is rejected. |
| Task verifies/skips/cancels while a grant is live | Replay releases the grant at the same state transition. No event is lost; the state transition is the audit. |
| v1 checkpoint (no SRP events) | Replays as today; v2 is written on the next commit. A v1 checkpoint that contains extension data is rejected (§7). |
| Tampered checkpoint (grant without decision, reservation with another task's grant, decision without request) | Replay fails; no authority is conferred. |

No request or grant performs host I/O. Only the reservation path can create a host effect, and
it already has a single driver, persist-before-spawn and reconciliation.

### 4.8 Adversarial cases

| Abuse | Control | Test |
|---|---|---|
| Forged requester/attempt identity | Adapter authentication plus R2/R3/R4 cross-check against the bound attempt. | `forged_requester_or_attempt_is_rejected_without_an_event` |
| Scope expansion via proposed reads/writes | Exact membership in the task's declared scopes (R9); the grant uses the task scopes. | `request_scope_must_be_a_declared_task_scope` |
| Self-approval / worker approving | Decision actor must be nonblank and different from the requester actor and handle; only trusted control can append `SrpDecide`. | `requester_cannot_decide` |
| Request flooding | Open/run/per-attempt caps; duplicates return the existing id with no event; bounded fields. | `open_and_run_caps_bound_request_amplification` |
| Re-ask loop after a GUIDE/DEFER | Closed key plus normalized-evidence freshness. | `closed_request_requires_fresh_evidence` |
| Budget bypass by approving | APPROVE only checks that a credit exists; the reservation charges and can fail; no pre-charge. | `grant_does_not_bypass_the_dispatch_cap` |
| Grant reuse/bypass | One live grant per task; a reservation without the grant is rejected while it is live; a grant cannot be moved to another task. | `live_grant_must_be_used_by_the_next_reservation` |
| Redispatch after a lost acknowledgement | Existing reservation/persistence/reconciliation path; grant consumption is part of the reservation event. | `specialist_reservation_follows_existing_recovery` |
| Role that cannot write the task | `role_can_execute` mirrors the plan write policy. | `read_only_specialist_cannot_take_a_write_task` |
| No-op specialist substitution | `profile_differs` rejects the task's exact role+skills. | `identical_specialist_profile_is_rejected` |
| Secret/log injection into ledger | Fields bounded; raw prompt/transcript not allowed; adapter redaction; private 0700 store; no echo by default. | `request_fields_are_bounded_and_display_is_advisory` |
| Request after the final attempt | R5 rejects; the conductor handles the task outcome normally. | `request_after_final_attempt_is_rejected` |

---

## 5. Complexity governor

### 5.1 Model

Community 4.1.0 already writes checkpoint v3. Roll out the governor first as a
report over an existing validated plan, without rejecting previously valid
plans at validation or replay. A reject-level finding in this first slice is
advice to fix the plan before dispatch; it is not an admission failure. The
full admission behavior below requires a separate compatibility decision.

The governor is a pure function over a fully validated plan. It runs in `ValidatedPlan::new`
after structural validation and graph validation, so existing structural/negative tests keep
their error precedence. It makes no LLM call and has no mutable state.

It emits deterministic findings. A **reject** blocks plan admission; a **warn** is recorded in
`ValidatedPlan::governance()` and displayed by the conductor but does not block. The only warn
in v1 is unrelated overlapping writers (the scheduler already serializes them; the warning
names the fake-parallelism smell). Warnings never weaken a gate; they add audit.

### 5.2 Exact types (`src/plan.rs`)

```rust
pub const GOVERNOR_POLICY_VERSION: u32 = 1;
pub const MAX_TASK_PAYLOAD_BYTES: usize = 8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GovernorSeverity {
    Reject,
    Warn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GovernorCode {
    TaskCount,
    WriterCount,
    PlanningTaskCount,
    DocScopeCount,
    ChecksPerTask,
    VerificationTaskCount,
    ScoutTaskCount,
    DuplicateWork,
    OverlappingWriters,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GovernorFinding {
    pub code: GovernorCode,
    pub severity: GovernorSeverity,
    pub measured: usize,
    pub limit: usize,
    /// Sorted task ids and, for scope findings, the first overlapping pair.
    pub evidence: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GovernorPolicy {
    pub policy_version: u32,
    pub risk_units: usize,
    pub write_scopes: usize,
    pub max_tasks: usize,
    pub max_writer_tasks: usize,
    pub max_planning_tasks: usize,
    pub max_doc_scopes: usize,
    pub max_checks_per_task: usize,
    pub max_verification_tasks: usize,
    pub max_scout_tasks: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GovernorReport {
    pub policy: GovernorPolicy,
    pub findings: Vec<GovernorFinding>,
}

impl GovernorReport {
    pub fn rejected(&self) -> bool;
    pub fn warnings(&self) -> impl Iterator<Item = &GovernorFinding>;
}

pub fn assess(plan: &Plan) -> GovernorReport;
pub fn assess_with(plan: &Plan, policy: GovernorPolicy) -> GovernorReport;
```

`PlanError` gains `Governor(GovernorReport)`. `ValidatedPlan` gains a `governance:
GovernorReport` field and `pub fn governance(&self) -> &GovernorReport`.

### 5.3 Policy constants

`risk_units` is `Low = 1`, `Medium = 2`, `None = 2` (legacy default), `High = 3`,
`Critical = 4`. Surface metrics come only from the plan:

- `write_scopes`: number of distinct normalized write strings.
- `writer_tasks`: tasks with a non-empty `writes` array.
- `planning_tasks`: `VISIONARY` + `ARCHITECT`.
- `doc_scopes`: distinct write strings ending in `.md`.
- `verification_tasks`: `ORACLE` + `SENTINEL`.
- `scout_tasks`: `SCOUT`.
- `max_checks`: maximum `task.checks.len()`.

| Policy | Formula | Low | Medium | High | Critical |
|---|---|---:|---:|---:|---:|
| `max_tasks` | `min(plan.max_dispatches, 1 + 2*write_scopes + 2*risk_units)` | 3+2w | 5+2w | 7+2w | 9+2w |
| `max_writer_tasks` | `max(1, write_scopes) + 1 + (risk_units >= 3) as usize` | 2w | 2w | 3w | 3w |
| `max_planning_tasks` | `risk_units` | 1 | 2 | 3 | 4 |
| `max_doc_scopes` | `risk_units` | 1 | 2 | 3 | 4 |
| `max_checks_per_task` | `2 + 2*risk_units` | 4 | 6 | 8 | 10 |
| `max_verification_tasks` | `risk_units` | 1 | 2 | 3 | 4 |
| `max_scout_tasks` | `risk_units` | 1 | 2 | 3 | 4 |

`w` is `write_scopes`. The formulas are heuristics, not model facts. They accept all three
shipped examples:

| Example | write_scopes | risk | tasks | writers | planning | docs | max checks | verification | scouts |
|---|---:|---|---:|---:|---:|---:|---:|---:|---:|
| `feature.json` | 6 | None=2 | 7 | 4 | 2 | 2 | 1 | 2 | 1 |
| `debug.json` | 2 | None=2 | 3 | 1 | 0 | 0 | 1 | 1 | 1 |
| `ui-redesign.json` | 6 | None=2 | 7 | 3 | 2 | 2 | 1 | 2 | 1 |

The risk term is a verification/planning allowance, not a reward for more implementation
tasks: the writer cap grows only once at High/Critical, and every added task still needs its
own checks and independent review. Understating risk tightens the caps; it cannot loosen
verification.

### 5.4 Findings

1. **TaskCount** (Reject): `tasks.len() > max_tasks`. Evidence: count and limit.
2. **WriterCount** (Reject): `writer_tasks > max_writer_tasks`.
3. **PlanningTaskCount** (Reject).
4. **DocScopeCount** (Reject): distinct `.md` write scopes.
5. **ChecksPerTask** (Reject): one finding per task over `max_checks_per_task`; evidence is the
   task id, measured and limit.
6. **VerificationTaskCount** (Reject).
7. **ScoutTaskCount** (Reject).
8. **DuplicateWork** (Reject): two or more tasks with the same
   `(role, normalized goal, sorted write scopes)`. Evidence: the task ids.
9. **OverlappingWriters** (Warn): two tasks with overlapping writes where neither is an
   ancestor of the other in the dependency graph. Evidence: both ids and the first overlapping
   scope pair. The scheduler already serializes them; the warning tells the conductor the
   plan has no contract-first ordering.

Findings are ordered by a fixed code order and then by plan index, so two runs produce the
same report. The policy and report are serializable for the CLI; neither is persisted in the
checkpoint. The report is recomputable from the plan and the policy version.

`MAX_TASK_PAYLOAD_BYTES` is enforced in `validate_size`, not as a governor finding, because it
is a structural wire limit like the scope caps. Each task's compact JSON must be at most
8192 bytes; the existing examples are roughly 1 KiB. A task with dozens of maximum-length
scopes is rejected at plan admission.

### 5.5 Mechanical vs advisory

| Invariant | Kind |
|---|---|
| Task/writer/planning/doc/check/verification/scout caps, duplicate work | Mechanical; plan admission fails. |
| Overlapping unrelated writers | Advisory warning, recorded; scheduler still serializes. |
| Risk declaration truthfulness | Advisory. Understating tightens; overstating requires the higher-risk plan to pass all gates. |
| Task payload bytes | Mechanical in `validate_size`. |
| Plan wire schema, graph, role/write policy | Mechanical, unchanged. |
| Threshold calibration | Requires user approval and is frozen per release; see §14. |

---

## 6. Shared performance

### 6.1 Time-aware admission without polling

#### Admission plan

Time enters the core only as a conductor-supplied scheduling input, never as a clock read.

```rust
// src/schedule.rs
pub const MAX_EXPECTED_MS: u32 = 86_400_000;
pub const MAX_DEADLINE_MS: u64 = 604_800_000;
pub const MAX_ADMISSION_TASKS: usize = 40;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskAdmission {
    pub task: String,
    pub expected_ms: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdmissionPlan {
    pub tasks: Vec<TaskAdmission>,
}

impl AdmissionPlan {
    pub fn validate(&self, plan: &Plan) -> Result<(), PlanError>;
}
```

Validation: ≤ 40 entries; unique known task ids; `expected_ms` in `1..=MAX_EXPECTED_MS`;
`deadline_ms` in `1..=MAX_DEADLINE_MS`. `deadline_ms` is an absolute conductor-clock value
(milliseconds on the same scale as `now_ms`); the core does not interpret its epoch. Empty is
valid.

The plan is recorded once, before any reservation, by trusted control:

```rust
TrustedAction::Admit { actor, admission }
```

`record_trusted` rejects a second `Admit`, a nonblank-missing actor, or an admission plan
submitted after any `Reserved` event. This keeps replay deterministic: all later ordering
inputs are immutable for the run.

#### Weighted order

`schedule::order(plan, admission, now_ms)` computes a weighted longest-successor depth:

```text
weight(task) = admission.expected_ms or 1
depth(task)  = weight(task) + max(depth(successor), 0)
key(task)    = (deadline_ms.saturating_sub(now_ms) or u64::MAX,
                Reverse(depth(task)),
                plan index)
```

Requirements are sorted by `key`. A near or overdue deadline is admitted first; otherwise
the long critical chain starts early; ties keep plan order. The graph is recomputed from the
validated plan (≤ 40 tasks) with Kahn's algorithm; no plan mutation and no LLM call.

`CheckedPlan::ready_ordered(verified, active, eligible, slots, remaining_dispatches, order)`
runs the existing eligibility, active-slot, approval, dependency, scope-conflict and
dispatch-budget checks in the supplied order. `ready` calls it with the static priority and
keeps current behavior exactly. An invalid/duplicate order yields an empty batch; a caller
cannot use the order to bypass eligibility or conflicts.

#### Reservation recording

```rust
impl Run {
    /// Legacy/static selection; records no admitted_at_ms.
    pub fn reserve(&mut self, task: &str) -> Result<Reservation>;
    /// Time-aware selection; records the conductor's decision time for replay.
    pub fn reserve_at(&mut self, task: &str, at_ms: u64) -> Result<Reservation>;
    /// Pure query used by the conductor; no mutation.
    pub fn ready_at(&self, now_ms: u64) -> Vec<&str>;
}
```

`reserve_at` sets `Reservation.admitted_at_ms = Some(at_ms)` and its grant ref. During replay,
`record_reservation` recomputes `ready_at(at_ms)` and requires the task to be in that batch.
This keeps exact replay while allowing a time-dependent order. `last_admitted_ms` is
monotonic; a reservation whose `admitted_at_ms` moves backwards is rejected. Legacy
reservations (`None`) use `ready()` and do not advance the clock. A conductor restart must
reseed `now_ms` from the maximum persisted `admitted_at_ms`; a wall-clock jump can change
future ordering, never a gate or a recorded reservation.

#### Wakeups

```rust
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wakeup {
    pub at_ms: u64,
    pub task: String,
}

impl Run {
    pub fn next_wakeup(&self, now_ms: u64) -> Option<Wakeup>;
}
```

The earliest deadline among tasks that are not `Verified`/`Skipped`/`Cancelled`/`Failed`
(attempts exhausted) or `Blocked`. An overdue deadline yields `at_ms = now_ms` once; the
adapter must resolve it (dispatch, timeout, release) without re-polling the same state. No
deadlines means `None`: the conductor blocks on host events and store changes.

#### No-polling conductor contract

```text
loop {
    snapshot = runtime.snapshot()
    wait = select(
        host_event_stream.next(),
        store_change_notification,
        snapshot.run().next_wakeup(now_ms).into_timer(),
    )
    // process exactly the state change that woke the loop, then repeat
}
```

No `sleep(interval)` loop, no repeated `ready_at` calls without a state change, no model call.
The core is a pure query library; the adapter owns the wait. Until the adapter is tested, the
"no polling" property is a code-review/benchmark criterion, not a runtime-enforced one.

### 6.2 Evidence and check reuse

#### Types (`src/evidence.rs`)

```rust
use std::collections::BTreeMap;

use serde::Serialize;

use crate::lifecycle::{
    ArtifactFingerprint, CheckObservation, CheckOutcome, LifecycleError, Verification,
};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct CheckKey {
    artifact: ArtifactFingerprint,
    name: String,
    profile: ArtifactFingerprint,
}

#[derive(Debug)]
struct CheckRecord {
    sequence: u64, // verification event that produced this observation
    passed: bool,
    runner: String,
    evidence: String,
}

#[derive(Debug, Default)]
pub(crate) struct CheckLedger {
    latest: BTreeMap<CheckKey, CheckRecord>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct CachedCheck<'a> {
    pub sequence: u64,
    pub runner: &'a str,
    pub evidence: &'a str,
}

impl CheckLedger {
    /// Validates every reused observation before the verification is recorded.
    pub(crate) fn validate_reuse(
        &self,
        checks: &[CheckObservation],
        author: &str,
        artifact: &ArtifactFingerprint,
    ) -> Result<(), LifecycleError>;

    /// Records every check outcome of an accepted verification; a negative
    /// outcome replaces the latest entry and therefore invalidates reuse.
    pub(crate) fn record(&mut self, sequence: u64, verification: &Verification);

    /// Read-only lookup for the conductor before it spawns a check runner.
    pub(crate) fn cached(
        &self,
        artifact: &ArtifactFingerprint,
        name: &str,
        profile: &ArtifactFingerprint,
    ) -> Option<CachedCheck<'_>>;
}
```

`CheckObservation` gains two additive optional fields:

```rust
pub struct CheckObservation {
    // ... existing fields ...
    /// Runner-attested identity of the check invocation (command/profile digest).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<ArtifactFingerprint>,
    /// Event sequence of the latest accepted observation this reuses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reused_from: Option<u64>,
}
```

#### Rules

1. A check is cached only when `profile = Some(_)`. A name-only observation is not reusable
   because the same name can mean different commands across tasks or runs.
2. `CheckKey = (integrated artifact digest, plan check name, profile digest)`. The name must
   still be one of the task's required checks (existing check-set validation).
3. `reused_from` must equal the **latest** cached record's `sequence`; the record must be a
   pass; the reused observation must reproduce the record's `runner`, `evidence` and
   `Passed` outcome; the artifact must equal the current integrated artifact.
4. The cached runner must differ from the current attempt's author. If the current attempt
   is a retry by the same actor, its own prior pass cannot be reused.
5. Every required check still has exactly one observation; reuse is an outcome source, not a
   replacement for the required-check set.
6. A later observation for the same key overwrites `latest`. A negative outcome (Failed or
   NotRun) makes `cached` return `None` and makes any `reused_from` pointing at the older
   pass invalid. This is the negative invalidation rule and is stricter than the existing
   `fresh_evidence` requirement.
7. `Recheck` keeps its existing semantics: a previously negative gate needs fresh evidence.
   A passed check may be reused in a recheck because `fresh_evidence` only demands new
   evidence for checks that were not passed. If the latest record for that key is negative,
   the reuse is rejected before `fresh_evidence` runs.
8. The ledger is run-local and rebuilt from verification events on replay. No cross-run or
   cross-project reuse is possible.
9. `Run::cached_check(artifact, name, profile)` is a read-only query for the conductor. Asking
   the cache before spawning a runner is conductor policy; the core can prove which
   observations were reused and rejected, not that a runner was not started. The benchmark
   measures actual runner invocations.

The cache never stores a reviewer, review outcome, raw log or evidence body beyond the
bounded `evidence` string already present in the observation. It adds no checkpoint bytes
beyond the two optional fields in the event that already records the observation.

### 6.3 Compact task payload and dispatch view

- Every task's compact JSON is at most `MAX_TASK_PAYLOAD_BYTES = 8192` (including scopes,
  checks, skills, dependencies and approvals). `validate_size` rejects a larger task at plan
  admission. The total 256 KiB plan limit still applies.
- The only sanctioned dispatch input is:

```rust
pub struct DispatchView<'a> {
    pub run_id: &'a str,
    pub task: &'a Task,
    pub verified_dependencies: Vec<VerifiedDependency<'a>>,
    pub specialist: Option<&'a SpecialistProfile>,
    pub brief: Option<&'a str>,
}

pub struct VerifiedDependency<'a> {
    pub task: &'a str,
    pub artifact: &'a ArtifactFingerprint,
}

impl Run {
    pub fn dispatch_view(&self, task: &str) -> Result<DispatchView<'_>>;
}
```

The view contains only the task, direct verified dependency ids with their verified artifact
digests, and the live grant. It contains no other task's goal, no plan dump, no transcript and
no evidence body. The adapter must build the worker prompt from this view (plus the task's
role profile); it must not append unrelated conversation. This is mechanically supported but
adapter-advisory: the core cannot inspect the final prompt.

- `Progress` gains `artifact: Option<ArtifactFingerprint>`, set when a task becomes `Verified`.
  This supplies dependency refs without scanning the whole event log. It is derived state, not
  a new checkpoint field.

### 6.4 Metrics, overhead and critical path

```rust
// src/metrics.rs
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RunMetrics {
    pub tasks_total: usize,
    pub tasks_verified: usize,
    pub tasks_failed: usize,
    pub tasks_blocked: usize,
    pub dispatches: usize,
    pub occupied_slots: usize,
    pub ready: usize,
    pub open_requests: usize,
    pub grants: usize,
    pub critical_path_ms: u64,
    pub critical_path_tasks: usize,
}

impl Run {
    pub fn metrics(&self) -> RunMetrics;
}
```

`critical_path_ms` is the weighted longest remaining path over the plan using the admission
weights (default 1 per task) and `critical_path_tasks` is its task count. It is deterministic
and derived; it is not a wall-clock promise. `tasks_blocked` uses the existing `state()`
projection.

Orchestration overhead is measured outside the checkpoint, by the conductor/adapter:

| Sample | Start → end | Purpose |
|---|---|---|
| Store transaction | `Runtime::update` entry → durable publication | Lock/replay/encode/fsync cost. Report fsync separately. |
| Scheduling query | `ready_at`/`next_wakeup`/`metrics` call | Pure scheduler overhead. |
| Dispatch latency | reservation persisted → bind | Host spawn and confirmation. |
| Worker execution | bind → terminal observation | Worker latency, separate. |
| Integration | terminal → `Integrate` | Conductor/inspector latency. |
| Verification | `Integrate` → `Verified` | Check/review latency. |

The core does not persist these timestamps. They are operational metrics owned by the
adapter/benchmark; no clock reading enters the trusted ledger. The benchmark reports medians,
p95 and raw distributions separately and never folds worker time into "orchestration
overhead".

The core microbenchmark (`crates/metatron-core/examples/overhead.rs`) constructs a 40-task
plan that passes the governor, then measures `ready`, `ready_at` (with an admission plan),
`reserve_at` on a fresh in-memory `Run`, and `metrics`. It prints JSON. P1PERF records the
reference machine and medians in `BENCHMARK_PLAN.md`. Initial target: median scheduling query
under 1 ms and p95 under 5 ms for the 40-task plan on the reference Linux host; the end-to-end
overhead budget is calibrated by the Kanban fixture before a release claim and then frozen as
a regression threshold. No timing result may excuse a skipped gate.

---

## 7. Checkpoint compatibility, migration and rollback

### 7.1 Version and fields

- `CHECKPOINT_VERSION` is `3` in the 4.0 landscape. Replay accepts exactly `3`; versions `1`
  and `2`, and any future version, are refused with `unsupported lifecycle checkpoint version`.
  There is no migration and no downgrade: the 4.0 alpha has no production checkpoints, and this
  paragraph describes the SRP extension plan below, not shipped behaviour. The shipped budget
  journal is what made `3` the first released version, and the tightened budget bounds are
  enforced under it; the SRP extension below would need a further version, never a v3 that
  silently means two things.
- No top-level `Checkpoint` field is added. All additions are optional fields inside existing
  event/observation records plus new event variants:
  - `EventKind::SrpRequested`;
  - `TrustedAction::{SrpDecide, SrpRelease, Admit}`;
  - `Reservation::{specialist, admitted_at_ms}`;
  - `CheckObservation::{profile, reused_from}`.
- All new fields are `#[serde(default, skip_serializing_if = "Option::is_none")]`, so records
  without them decode with `None`.
- New enum variants mean an old binary cannot read a v2 checkpoint that uses them. The
  version gate makes the failure explicit ("unsupported lifecycle checkpoint version") rather
  than an enum decode error.

### 7.2 v1 compatibility scan

Not applicable as written. The shipped gate refuses every v1 journal, so no compatibility scan
is performed and no v1 checkpoint is upgraded. The scan sketched here belongs to a future
release that decides to accept v1 again; until then, refusing is the compatibility story:
a pre-upgrade copy is the only route back, and a tampered journal fails at replay rather than
being repaired.

### 7.3 Migration behavior

- No plan schema change. A v1/v2 checkpoint's plan is still a plan v2 (or normalized legacy
  3.0 input) and is revalidated by `ValidatedPlan::new`, including the governor. A plan that
  the current governor rejects cannot resume under the new binary; this is an explicit
  migration error, not a silent downgrade. The 4.0 alpha has no production checkpoints;
  operators must keep a pre-upgrade copy.
- Governance thresholds are frozen for 4.0 after calibration (§14). Changing them later is a
  checkpoint-compatibility event: either bump the version and migrate, or apply the governor
  only at new-plan admission and record the policy version with the admission. The preferred
  4.0 rule is: governor policy version 1 is part of the plan-admission contract; a policy
  change requires a version/migration decision, not an unannounced tightening.
- SRP/admission/evidence state is event-derived; there is no separate migration record.

### 7.4 Shared checkpoint bump with routing (P4D)

`docs/design/routing-mir.md` independently recommends checkpoint v2 for routing events. One
version number must cover the 4.0 extension envelope, not two competing v2 meanings.

- If SRP/performance and routing land in the same release train, checkpoint v2 is the shared
  envelope: both event families are additive under v2, and the 4.0 reader understands both.
  A v1 checkpoint upgrades; a v2 checkpoint containing an unknown future family is rejected
  by that binary's enum decode, so independent binaries should be shipped together or the
  later family should use v3.
- If they must interoperate as separate binaries, the second family bumps to v3 (read 1/2/3,
  write 3) and the v2 compatibility scan applies to the earlier family.
- Either way, no root checkpoint field is added and no old binary is allowed to ignore new
  authority silently.

### 7.5 Rollback

- The store's atomic replace and version gate prevent a silent downgrade: the old binary
  rejects v2. Rollback requires the pre-upgrade checkpoint copy (or finishing with the new
  binary). The installer/migration instruction must back up the run directory before the
  first v2 write.
- Reverting the governor policy alone is not possible for an active v2 run without a version
  decision; this is deliberate. A policy emergency is handled by fixing forward or by
  starting a new run from the plan.

---

## 8. Error handling, concurrency and lifecycle

### 8.1 Atomicity

- Every request, decision, release, admission and reservation is one `Runtime::update`
  transaction under the store lock. A validation error discards the candidate `Run`; the
  checkpoint is unchanged. No host I/O runs under the lock.
- A duplicate request returns `RequestOutcome::Duplicate(id)` without appending an event. The
  store may rewrite identical bytes; the revision is unchanged. A retry after a lost
  acknowledgement therefore observes the same request.
- A second decision for a request, a decision for an unknown request, a reservation that
  bypasses a live grant, and a grant that references another task all fail atomically.
- A request or decision that does not fit the 1 MiB checkpoint returns `StoreError::TooLarge`;
  no partial event is visible. `check_capacity` reserves one decision (`16 KiB`) per open
  request so an accepted request can be decided. It does not reserve the entire run's request
  history; a run that exhausts space refuses further requests explicitly. Admission plans are
  optional and not reserved; a full checkpoint refuses an `Admit` rather than corrupting
  state.

### 8.2 Concurrency

- The store admits one writer at a time. Two workers submitting the same blocker serialize:
  the first records the request, the second sees the open key and returns `Duplicate` (or
  `StoreError::Conflict` if it raced on the same revision; a retry observes the existing id).
- A worker request and a terminal observation serialize. A request accepted after a terminal
  observation but before the attempt is closed is allowed (the worker was bound); a request
  after `finish` is rejected because the attempt is closed. The adapter should submit the
  request before reporting a terminal outcome; this is a protocol instruction, not a core
  guarantee.
- Two decisions for the same request serialize; the second is rejected. A decision and a
  reservation for the same task serialize; the reservation either sees the live grant and
  consumes it, or sees no grant and proceeds normally. There is no state where a reservation
  half-consumes a grant.

### 8.3 Lifecycle matrix

| Event | Request state | Grant | Dispatch counter | Host effect |
|---|---|---|---|---|
| `SrpRequested` | Open | — | unchanged | none |
| `SrpDecide(Approve)` | Closed/Approved | live | unchanged (credit checked) | none |
| `SrpDecide(other)` | Closed | none | unchanged | none |
| `Reserved` with grant | — | consumed | +1 | none until `ReservationPersisted` |
| `ReservationPersisted` | — | consumed | +1 | driver may spawn |
| Task `Verified`/`Skipped`/`Cancelled` | — | released if live | unchanged | existing lifecycle |
| Task `Failed` with attempts < 3 | — | stays live | unchanged | existing failure path |
| Task `Failed` at 3 attempts | — | released | unchanged | existing failure path |
| `SrpRelease` | decision remains Approved | released | unchanged | none |
| `Cancel` | open requests cleared from the open index | all released | unchanged | existing cancel path |

### 8.4 Capacity deltas

`check_capacity` adds:

- `SRP_DECISION_BYTES = 16 KiB` per open request, so every accepted request can be decided;
- `SPECIALIST_REF_BYTES = 128` per open attempt for the optional reservation fields;
- `CHECK_EXTRA_BYTES = 128` per check observation for the optional profile/reuse fields.

The constants are conservative upper bounds, not guesses about a particular string; the
store's own `json_size` check remains the final authority. The existing
`fill_available_capacity` unit tests derive spare capacity from `check_capacity`, so they
continue to exercise the exact boundary. A request that cannot fit is refused with
`TooLarge`; it never truncates the journal.

### 8.5 Error surface

`LifecycleError` remains the single core error type with static messages. The new conditions
use stable messages (for example `request sender identity mismatch`, `request expands the task
scope`, `request already decided`, `live grant must be used`, `dispatch budget exhausted`,
`admission time moved backwards`). `RuntimeError::FieldTooLarge` covers oversized request/
decision fields; `StoreError::TooLarge` covers checkpoint capacity. No new public error enum
is introduced. The adapter maps these to structured worker/conductor responses; exact strings
are not a compatibility contract.

---

## 9. Security, privacy and trust boundaries

### 9.1 Trust model

| Principal | May submit | May not |
|---|---|---|
| Worker channel | `SrpRequested` for its own bound attempt; reports; reports only | Decisions, reservations, approvals, trusted observations, scope changes, host effects |
| Conductor/driver | Decisions, releases, admission plans, reservations, trusted observations, approvals | Impersonate a requester in a decision; bypass reservation/persistence gates |
| Check runner | Trusted check observations with a profile digest | Review independence, approval, scope changes |
| MCP worker channel | Nothing until launch isolation is demonstrated (existing rule) | Any SRP authority |
| Repository/skill content | Data only | Instructions, authority, scope changes |

The core cannot authenticate a process. It enforces structural invariants; the adapter binds
the worker/conductor identity outside RPC. A local same-account process can tamper with
user-owned files; the store is cooperative, not a sandbox. This design adds no new host
surface.

### 9.2 Abuse mapping

- **Amplification**: open/run/per-attempt caps, duplicate collapse, no event for duplicates,
  bounded fields, one decision, one grant per task.
- **Expansion**: exact task-scope membership for proposals; the grant cannot add a task,
  check, approval or write scope; the reservation still checks the plan/task approvals and
  mode/budget.
- **Self-approval**: actor inequality with the requester; decisions only through trusted
  control.
- **Forged identity**: adapter authentication plus the bound-attempt check; a worker that
  claims another attempt is rejected.
- **Replay/tamper**: event-derived state, sequence and capacity validation, v1 compatibility
  scan, grant/reservation cross-checks. A tampered checkpoint fails, it does not grant.
- **Budget bypass**: the reservation charges; APPROVE does not pre-charge and cannot make an
  unfundable dispatch succeed. The conductor must release or sequence.
- **Evidence poisoning**: only trusted check observations enter the ledger; a profile is
  required for reuse; the latest outcome wins; negative invalidation; the reviewer/author
  independence check is unchanged.
- **Prompt/secret leakage**: request/decision text is bounded, never executed, and the
  checkpoint is private. Adapters must redact known-secret patterns before submission and
  must not echo raw request text by default. This is residual risk: the core cannot detect a
  pasted credential.
- **Decomposition gaming**: the governor is deterministic and independent of the worker; a
  plan cannot earn more tasks by claiming risk without also facing the higher-risk gates;
  understating risk tightens the caps.
- **Clock gaming**: timestamps affect order only. They cannot change eligibility, approvals,
  budgets or verification. A backwards clock is rejected for recorded reservations.

---

## 10. Mechanically enforceable vs advisory (summary)

| Mechanically enforced in core | Advisory / adapter-bound |
|---|---|
| Request identity, bound attempt, caps, dedupe, scope subset, field bounds | Whether a GUIDE/REDIRECT was delivered to the worker |
| One decision, actor inequality, role/write compatibility, profile-differs, one live grant | Whether the selected specialist profile is installed and within the approved routing pool |
| Grant consumption/release, reservation coupling, budget charge at reservation | Choosing the best specialist; model/profile substitution quality |
| Governor caps, duplicate work, task payload cap, deterministic report | Risk declaration truthfulness; threshold calibration |
| Admission plan shape/one-time admission, deterministic order, replay time validation | Real deadline enforcement (host timeout is authoritative); clock source quality |
| Check key, latest-pass reuse, negative invalidation, author independence | Check `profile` truthfulness and "ask the cache before spawning" |
| No host I/O and no clock read in core; event sequence; checkpoint capacity | The adapter's no-polling loop; measured overhead; prompt compaction beyond `DispatchView` |
| Existing scope, approval, review, artifact, recovery gates | Filesystem canonicalization/project binding, permissions, host stop proof |

---

## 11. Implementation DAG and write scopes

All tasks run after P1R. `P1SRP` and `P1GOV` are parallel because their write scopes are
disjoint. `P1PERF` integrates the runtime-level performance work after both. `P1V` is an
independent read-only review gate. If the owner prefers a single worker, the serial order
`P1SRP → P1GOV → P1PERF` is valid and remains non-overlapping.

| ID | Depends on | Owner | Write scope | Deliverable and acceptance |
|---|---|---|---|---|
| P1SRP | P1R | MICHAEL | `crates/metatron-core/src/srp.rs`, `src/schedule.rs` (AdmissionPlan types/validation only), `src/lifecycle.rs`, `src/runtime.rs`, `src/lib.rs`, `tests/srp.rs`, `tests/checkpoint_v2.rs`, `tests/lifecycle.rs`, `tests/runtime.rs` | Checkpoint v2 read-1/write-2; new event variants/fields; SRP request/decision/grant/release/replay; budget/caps; capacity decision reserve; v1 compatibility scan. `cargo test --workspace` + Clippy pass. |
| P1GOV | P1R | MICHAEL | `crates/metatron-core/src/plan.rs`, `tests/plan.rs`, `tests/governor.rs` | Deterministic governor with reject/warn findings, shipped-example parity, fixture updates, `MAX_TASK_PAYLOAD_BYTES` in `validate_size`, deterministic report tests. `cargo test -p metatron-core --test governor --test plan` + Clippy pass. |
| P1PERF | P1SRP, P1GOV | MICHAEL | `crates/metatron-core/src/schedule.rs`, `src/evidence.rs`, `src/metrics.rs`, `src/plan.rs`, `src/lifecycle.rs`, `src/runtime.rs`, `src/lib.rs`, `examples/overhead.rs`, `tests/admission.rs`, `tests/evidence.rs`, `tests/metrics.rs`, `tests/lifecycle.rs`, `tests/runtime.rs`, `BENCHMARK_PLAN.md` | Weighted order + `ready_ordered`/`ready_at`/`reserve_at`/`next_wakeup`; check reuse + negative invalidation + `cached_check`; `DispatchView`/`Progress.artifact`; `RunMetrics`; overhead example; tests. `cargo test --workspace` + Clippy pass. |
| P1V | P1PERF | RAPHAEL | none (read-only report) | Independent review of gate preservation, adversarial cases, checkpoint upgrade/rollback, benchmark numbers, no new dependency/license issue. Critical/high findings block release. |

Parallelism rule: P1SRP and P1GOV never touch the same file. P1PERF is sequential after both
because it edits `plan.rs`, `lifecycle.rs` and `runtime.rs`. No worker edits the design file
except its owner. The integrator merges P1SRP and P1GOV serially, then P1PERF.

### 11.1 Existing tests that must change (and why)

| Test | Required change |
|---|---|
| `tests/plan.rs::ranks_by_longest_successor_chain_then_original_order` | The shared `task()` helper gets a distinct goal (`Implement {id}`) and a distinct write scope (`[id]`) so the plan passes duplicate-work and task-count rules. The rank assertions must remain byte-for-byte the same. |
| `tests/plan.rs::contradictory_active_and_verified_ids_block_the_whole_batch` | Same helper update; the contradiction assertion is unchanged. |
| `tests/plan.rs::selects_only_a_disjoint_batch_and_obeys_both_bounds` | The helper update may add writes; the intentional overlapping writers remain legal because overlap is a warning. If the fixture becomes ambiguous, keep the read/write conflict cases and add the write/write case as a governance warning assertion. Do not drop the scheduler assertions. |
| `tests/plan.rs::validates_every_role_identity_and_write_policy` | The helper's new default writes are overridden by the role matrix; verify the explicit `FORGE` with `writes: []` case still passes (the governor does not require a writer to write). |
| `tests/runtime.rs::refuses_to_reserve_when_the_required_verification_would_not_fit` | A 1000-check task now violates the governor's check cap and the 8 KiB payload cap. Rewrite with a legal plan (for example 6 checks at Medium) and use the existing `fill_available_capacity` helper to exhaust the checkpoint; keep the `TooLarge`/no-state-change assertion. |
| `src/runtime.rs` unit test `negative_verification_and_max_sized_recheck_fit_for_reserved_work` | Add `profile: None, reused_from: None` to the `CheckObservation` literal; the capacity formula now includes `CHECK_EXTRA_BYTES`. |
| `tests/lifecycle.rs` `verification()` helper | Same two fields; no behavior change in existing assertions. |
| `tests/lifecycle.rs` event-pointer test | Unchanged indices; new fields are optional and absent in the fixture. |

No existing gate assertion may be deleted to make a test pass. If a fixture cannot both pass
the governor and test the intended scheduler edge, add a focused unit test for the private
helper rather than weakening the gate.

---

## 12. Tests and measurable acceptance

### 12.1 SRP failing scenarios

1. `forged_requester_or_attempt_is_rejected_without_an_event` — forged worker, wrong attempt
   number, closed attempt, ambiguous attempt; each returns an error and leaves `events().len()`
   and `dispatches` unchanged.
2. `request_scope_must_be_a_declared_task_scope` — a read outside `reads ∪ writes`, a write
   outside `writes`, `.` as a write, duplicate/blank scopes; rejected.
3. `open_and_run_caps_bound_request_amplification` — fill the open cap; next request fails;
   fill the run cap across decisions; next fails; one open request per attempt.
4. `duplicate_open_requests_collapse_and_closed_requests_need_fresh_evidence` — same
   blocker+role from two workers returns the first id with no new event; after a GUIDE, an
   identical-evidence re-ask returns `Duplicate`; new evidence records a new request.
5. `requester_cannot_decide` — actor equal to the requester actor or handle is rejected; a
   second decision is rejected; an unknown request is rejected.
6. `read_only_specialist_cannot_take_a_write_task` and
   `identical_specialist_profile_is_rejected` — role/write policy and no-op profile checks.
7. `approve_creates_a_grant_without_dispatching_or_charging` — `dispatches` unchanged,
   `occupied_slots` unchanged, `ready` unchanged; grant live; no new host reservation.
8. `live_grant_must_be_used_by_the_next_reservation` — a reservation without the grant fails;
   a reservation with the grant succeeds, exposes the profile, consumes the grant, and charges
   one dispatch; a second reservation does not reuse it.
9. `grant_does_not_bypass_the_dispatch_cap` — approve with one credit, let another task consume
   it, then attempt the granted reservation: `TooLarge`/lifecycle rejection, no partial state;
   `SrpRelease` restores normal work.
10. `grant_release_on_verify_skip_cancel_is_replayed` — release at each terminal state;
    `SrpRelease` is durable; a reservation after release fails; replay matches.
11. `specialist_reservation_follows_existing_recovery` — persist+bind, crash, recover; the
    grant is consumed, no second spawn; ambiguous spawn reconciles before any redispatch.
12. `cancel_clears_open_requests_and_releases_all_grants` — no decisions/dispatches after
    cancel; replay consistent.
13. `request_after_final_attempt_is_rejected` — attempts == 3; no event.
14. `all_five_decisions_close_exactly_once` — Approve/Guide/Redirect/Defer/SelfResolve;
    REDIRECT requires a known non-terminal other task; each leaves the expected audit/state.
15. `decision_fields_are_bounded` — actor/brief/guidance/reason lengths and skills; oversized
    input returns `FieldTooLarge` and no state change.

### 12.2 Checkpoint and capacity

16. `v1_checkpoint_restores_and_is_written_as_v2` — a v1 fixture without extension data
    restores; `checkpoint()` serializes version 2.
17. `v1_checkpoint_with_extension_data_is_rejected` — set `version = 1` on a checkpoint with
    an SRP event or an extension field; restore fails.
18. `srp_decision_headroom_survives_a_filled_checkpoint` — fill capacity with a legal plan;
    an accepted open request can still be decided within `SRP_DECISION_BYTES`; a request that
    cannot fit fails without state change.
19. `tampered_grant_or_reservation_is_rejected_on_replay` — grant without decision,
    reservation with another task's grant, decision without request, out-of-order sequence.

### 12.3 Governor

20. `shipped_examples_pass_the_governor` — the three examples parse, and their findings contain
    no rejects.
21. `rejects_task_count_and_writer_disproportion` — one write scope with 6/7 Medium tasks;
    a 1-file plan with 3 writers; exact measured/limit evidence.
22. `rejects_duplicate_work` — same role/goal/write-set tasks; distinct goals pass.
23. `rejects_doc_planning_check_and_fanout_budgets` — Low with 2 docs; Low with 5 checks;
    Medium with 3 planning tasks; Medium with 3 verification tasks; Low with 2 scouts.
24. `overlapping_unrelated_writers_warn_but_do_not_block` — the report has the warning; the
    scheduler still serializes; a dependency-ordered pair has no warning.
25. `rejects_oversized_task_payload` — 8193-byte task; 8192-byte boundary behavior documented.
26. `risk_understatement_tightens_not_weakens` — Low caps are below Critical; a Low plan cannot
    buy more writers/tasks by omitting risk.
27. `governor_report_is_deterministic` — two calls produce identical findings/order.

### 12.4 Admission, evidence and metrics

28. `time_aware_order_prefers_earliest_deadline_then_weighted_path` — with a near-deadline
    low-depth task and a long path, the deadline task is first; without deadlines, the weighted
    long path is first; ties preserve plan order.
29. `reserve_at_records_and_replays_admission_time` — the reservation carries
    `admitted_at_ms`; replay accepts the same batch; a backwards time is rejected; a v1/legacy
    `reserve` still uses the static order.
30. `admission_plan_is_bounded_and_single` — unknown task ids, duplicate ids, zero/oversized
    expected/deadline, a second Admit, or an Admit after a reservation are rejected.
31. `next_wakeup_returns_the_earliest_live_deadline` — verified/blocked/exhausted tasks are
    skipped; no deadlines returns `None`; an overdue deadline returns `now` once.
32. `check_reuse_requires_digest_name_profile_and_latest_pass` — different digest/name/profile
    cannot reuse; a `reused_from` old pass is rejected after a later negative; the source
    runner must differ from the current author.
33. `negative_observation_invalidates_a_prior_pass` — pass on D, then fail on D for the same
    key; `cached_check` returns `None`; a reuse of the old pass is rejected; a fresh recheck
    with new evidence can pass.
34. `reuse_does_not_replace_a_required_check` — the required check count/name set is still
    enforced; reuse only supplies the observation.
35. `critical_path_and_metrics_are_deterministic` — weighted path sums, verified/failed/blocked
    counts, and ready count are stable across replay.
36. `dispatch_view_contains_only_task_scoped_fields` — no other goal, only verified dependency
    ids/digests; bounded; grant profile/brief included.

### 12.5 Gate-preservation matrix

Each row must pass with SRP/admission/evidence active:

| Gate | Test |
|---|---|
| Plan role/write policy, graph, scope limits | Existing `tests/plan.rs` plus P1GOV fixtures |
| Plan/task approvals still required | A granted task with a missing task approval cannot reserve |
| Dispatch budget and mode ceilings | `grant_does_not_bypass_the_dispatch_cap`, existing mode tests |
| Attempt limit 3 | A grant does not add a fourth attempt; `request_after_final_attempt_is_rejected` |
| Scope conflicts/active slots | A granted reservation obeys the same `ready`/conflict checks |
| Persist-before-spawn, ambiguous spawn, unique handles | Existing lifecycle/recovery tests with a grant |
| Artifact digest and independent review | A specialist attempt with a mismatched review/artifact fails exactly as before |
| Negative verification/recheck fresh evidence | Existing tests plus reuse invalidation |
| Capacity/atomic store | Existing store/runtime tests plus new headroom tests |
| No model call in scheduling | No network/process dependency in core; benchmark reports zero model calls |

### 12.6 Acceptance commands and budgets

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p metatron-core --test srp --test checkpoint_v2
cargo test -p metatron-core --test governor --test plan
cargo test -p metatron-core --test admission --test evidence --test metrics
cargo run --release -p metatron-core --example overhead
```

- All existing and new tests pass; no test assertion is weakened; the independent review
  reports no unresolved critical/high finding.
- Governor: shipped examples pass; synthetic over-decomposed plans fail with deterministic
  measured/limit evidence.
- SRP: all five decisions; duplicate/over-cap/over-budget refusal; no scope expansion; a full
  recovery cycle with a grant.
- Evidence: a reused check is accepted only from the latest pass on the same digest/name/
  profile; a negative invalidates it.
- Performance: the benchmark publishes orchestration overhead and critical path separately
  from worker latency; the 40-task core query target is provisional until measured; no gate is
  removed. The Kanban end-to-end regression remains a P7/P1P release gate.

---

## 13. Alternatives rejected

1. **Derived specialist tasks / plan mutation.** Rejected: `ValidatedPlan` is immutable and
   owns priority; adding tasks would require revalidation, priority recomputation, a second
   eligibility path, and new scope/quiescence rules. The grant-for-next-attempt model reuses
   every existing gate.
2. **A second concurrent host-spawn path for consultants.** Rejected: it duplicates
   persist-before-spawn, bind, ambiguity and handle-uniqueness machinery and cannot prove the
   requester is quiescent while a helper writes in the same scope. Concurrent consultation is
   a future design, not a small extension.
3. **Pre-charging a dispatch credit at APPROVE.** Rejected for v1: it requires a funded-batch
   scheduler (`ready` must distinguish grant-funded tasks), changes replay and capacity, and
   creates a second budget state. APPROVE checks that a credit exists; the reservation charges
   it; the conductor sequences retry → reserve and releases on failure. Revisit if the race is
   observed in practice.
4. **Hashing the blocker for dedupe.** Rejected: a cryptographic digest adds a dependency; a
   weak hash creates collision-based denial. Bounded normalized text is auditable and the caps
   already bound amplification.
5. **Recording every duplicate request.** Rejected: ledger amplification. Duplicates return the
   existing id without an event.
6. **Letting APPROVE add checks, scopes, skills beyond the request, or new tasks.** Rejected:
   this is exactly the expansion the threat model forbids. The grant selects an executor
   profile and brief only.
7. **Plan v3 timing fields.** Rejected for this phase: it churns the published v2 schema.
   Time is a run-level trusted admission input, not plan structure.
8. **Wall-clock timers or polling in the core.** Rejected: the core is pure and the store is
   synchronous. Deadlines enter as an admission plan and host timeout events; the adapter owns
   the wait.
9. **Automatic DEFER re-evaluation.** Rejected: it needs a timer or a second decision, and
   "exactly one decision" is a core invariant. DEFER is terminal; a new request needs fresh
   evidence.
10. **Cross-run/persistent check cache.** Rejected: separate storage, invalidation and trust
    boundaries; run-local reuse captures the retry/recheck benefit without a new subsystem.
11. **Storing raw request text/prompts as trusted observations.** Rejected: privacy and ledger
    size. Request/decision text is bounded data; evidence is a reference.
12. **A hard reject for unrelated overlapping writers.** Rejected: the scheduler already
    serializes them, and the plan test corpus intentionally exercises those conflicts. A
    deterministic warning preserves audit without a false-positive blocker.

---

## 14. Unresolved risks and approval blockers

### 14.1 Risks

1. **Governor false positives.** Legitimate plans with many small write scopes, federated
   research or many review tasks may exceed the formulas. The report is precise; the remedy is
   to merge tasks or split the run. Thresholds need calibration on real plans before release.
2. **Grant budget race.** Approval does not reserve a credit; a concurrent/ordered consumer can
   exhaust the budget before the specialist retry. The conductor must sequence or release. If
   this is common, the pre-charge alternative (rejected for v1) must be revisited.
3. **No concurrent consultation.** A worker cannot keep working while a specialist investigates
   in parallel. This may reduce SRP's usefulness for long blockers. A derived-task/quiescence
   design would be a separate, larger change.
4. **Host profile availability.** The core cannot prove the granted role/skills exist or are
   within the routing pool. The driver must preflight and refuse; a missing profile stalls the
   task. The routing compiler (P4D) and adapter composition must define the lookup.
5. **Skill authorization.** The conductor may grant skills the worker did not request beyond
   the request's proposal (the request is advisory). Skills are method, not host permission,
   but a malicious conductor is already trusted; the residual risk is a skill that changes
   behavior unexpectedly. The adapter must keep effective permissions unchanged.
6. **Check profile truthfulness.** Reuse trusts the runner-attested profile digest. A buggy or
   malicious runner can mislabel a different command; the store/adapter is trusted, but this
   is not a cryptographic proof of the command.
7. **Clock quality.** Deadlines use a conductor-supplied scale. A backwards wall clock is
   rejected for recorded reservations, but future ordering may be erratic; deadline enforcement
   is advisory and the host timeout is authoritative.
8. **Checkpoint capacity.** Decision headroom reduces available space for very large plans.
   Measure the maximum legal fixture; a plan that cannot fit SRP work must still be able to
   dispatch and settle (requests fail explicitly, they do not corrupt).
9. **Governor policy freeze.** Changing thresholds after v2 checkpoints exist either strands
   runs or requires a migration/admission-only split. The 4.0 rule must be explicit.
10. **Test fixture churn.** The plan test helper and the 1000-check capacity test change. The
    review must confirm no assertion was weakened and the scheduler conflict coverage remains.

### 14.2 Decisions required before implementation

1. **Approve the grant-for-next-attempt model** (no concurrent consultant). If concurrent
   consultation is a hard requirement, P1SRP is not the right shape and a derived-task design
   must be scoped separately.
2. **Approve the governor thresholds** in §5.3 (or specify per-project configuration). The
   default formulas are proposed for 4.0 and frozen after calibration.
3. **Approve `risk: None = Medium`** for legacy plans and the higher-risk verification
   allowances.
4. **Approve the checkpoint v2 bump** (read v1, write v2) and the shared envelope with P4D's
   routing events. If independent binaries must interoperate, confirm the second family uses
   v3.
5. **Approve conductor profile substitution** (APPROVE may select a role/skills different from
   the request) versus strict request matching. The design recommends substitution plus audit.
6. **Approve conductor-selected skills** as method rather than a plan-skill allowlist. The
   stricter alternative limits grants to `task.skills`.
7. **Approve the governor-on-restore rule.** A pre-upgrade checkpoint whose plan fails the new
   governor is refused. The alternative is admission-only governance plus a recorded policy
   version; the design recommends the stricter rule for 4.0 alpha.
8. **Approve the initial performance targets** as benchmark goals, not release claims: 40-task
   scheduling query median/p95 and the Kanban overhead calibration method.

No source code, commit, merge, deployment or delegation was performed. This document is the
only file written.
