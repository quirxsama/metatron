//! One wave from an admitted batch to real host work.
//!
//! [`dispatch_wave`] submits exactly one wave and stops: it does not schedule a second wave, does
//! not follow a turn to its terminal state, does not verify, report, integrate or
//! release anything, and never retries. [`dispatch_routed_wave`] is the same loop
//! under an activated policy: it reserves through [`Runtime::reserve_routed`] and
//! sends the frozen route to the host. [`reconcile`] is the only other effect:
//! it asks the host what it already knows about the attempts the journal leaves
//! fenced or ambiguous, and settles or resumes only what that answer proves.
//!
//! # At most once, never exactly once
//!
//! This module does not claim exactly-once execution, because the host does not
//! offer it: a request can be delivered while its answer is lost, and a session
//! can outlive the driver that created it. What it does offer is narrower and
//! true:
//!
//! 1. A reservation is durable before any host side effect.
//! 2. The host session id is [`SessionId::for_attempt`] of the attempt id, so the
//!    binding between a journal attempt and a host session is recoverable, not
//!    guessed.
//! 3. A spawn the conductor cannot confirm is marked as an unsettled spawn in the
//!    journal ([`TrustedAction::SpawnAmbiguous`]) before the error is returned,
//!    and an attempt that is fenced or ambiguous is refused further dispatch
//!    until [`reconcile`] reads the host's own view or an operator decides.
//!
//! A task whose spawn could not be settled therefore stays fenced. It is not
//! retried, not re-prompted and not abandoned implicitly; only [`reconcile`] or
//! an operator action closes it.
//!
//! # The loop
//!
//! 1. `Runtime::snapshot()` reads the revision, the next ready batch, the
//!    occupied slot count and the run's dispatch count from the live driver's
//!    own fenced view.
//! 2. [`swarm::admit`] partitions that batch into the wave and the tasks it
//!    holds, using the profile's `target_parallel` and the caller's verification
//!    reservation.
//! 3. For each admitted task, in the wave's order: [`Runtime::reserve`] commits
//!    the attempt durably (or [`Runtime::reserve_routed`] commits the attempt
//!    with its frozen route), then the host creates one session and admits one
//!    prompt for it.
//! 4. The report carries the committed reservations, the holds and the revision
//!    of the last committed write.
//!
//! The durable reservation always precedes the host call. [`Runtime::reserve`]
//! documents that a caller must not submit host work when it fails, and a
//! reservation whose session was never created is still a fact the journal and
//! the next reconciliation must see; a session created before the reservation
//! committed would be unbudgeted host work.
//!
//! # Caller contract
//!
//! The profile-based entry points compare the entire normalized `plan` with
//! the journal before admission. [`prepare_checkout`] uses the journal directly
//! and caps the wave at one attempt for the assigned Git checkout.
//!
//! `profile` must have been resolved for that same plan; only
//! [`ResolvedProfile::target_parallel`] is read here. `reserve` is the number of
//! slots held back for verification.
//!
//! # Interpretation notes
//!
//! The design fixes the seam and the failure semantics, not the derivations
//! below. Every one of them is a deliberate, documented choice:
//!
//! 1. **Slots.** [`swarm::admit`] takes the free concurrency headroom, and the
//!    run exposes the occupied count, so the headroom is
//!    `plan.max_parallel - run.occupied_slots()` saturating. The budget is
//!    `plan.max_dispatches - run.dispatches()` saturating, which keeps an
//!    exhausted budget reported as [`swarm::HoldReason::Budget`] instead of a
//!    silent empty wave.
//! 2. **`active`.** A run exposes no id-level set of in-flight tasks, only the
//!    occupied count. In-flight is therefore derived from the task states that
//!    exist only while an attempt is open and bound: `Running`, `Reported` and
//!    `Integrated`. An attempt that is reserved but not yet bound reports
//!    `Ready`, exactly like a task that was never reserved, so it is not counted
//!    here. That is safe: `Run::ready` excludes every candidate whose scopes
//!    conflict with *any* open attempt, and its own filter (`conflicts`, writes
//!    against writes and reads) is strictly wider than the write/write test in
//!    [`swarm::admit`]. No candidate that could overlap a reserved-but-unbound
//!    attempt reaches the wave at all.
//! 3. **`verified`.** Task states equal to `Verified`, in plan order.
//! 4. **Holds.** `Run::ready` already applies the same four rules, so from a
//!    genuine run only [`swarm::HoldReason::Capacity`] is reachable: an
//!    unverified dependency, an overlapping in-flight writer and an exhausted
//!    budget are filtered before the wave is proposed, and a capacity hold is
//!    always a suffix because admission stops once the wave is full. The other
//!    three reasons stay reachable for a caller-supplied ready list and are
//!    reported unchanged; the report never invents one.
//! 5. **Session identity.** The session id is `SessionId::for_attempt` of the
//!    reservation's attempt. Recovery looks up that ID without repeating
//!    create or prompt. An unexpected ID or checkout at create stops the wave.
//! 6. **Session directory.** The run's own worktree from `RunContext`, so a task
//!    can only be prompted inside the checkout the run was bound to.
//! 7. **Model.** `SessionSpec::model` is mandatory. An unrouted wave receives no
//!    route, so it sends [`DEFAULT_MODEL_ID`] with the run's backend as the
//!    provider, except that [`prepare_checkout`] uses `opencode` because the
//!    Git binding identifies a checkout, not a provider. A routed wave
//!    ([`dispatch_routed_wave`]) sends the frozen `provider`/`model` of the
//!    task's [`RouteBinding`] and reserves through
//!    [`Runtime::reserve_routed`], so the journal records the same route in the
//!    same transaction. In both cases the model travels on the create call and
//!    [`Host::set_model`] stays unused.
//! 8. **Permissions.** No rules are sent, so the host's own ruleset applies.
//!    Installing an all-`allow` ruleset would hand an unattended session more
//!    authority than the task declares, and mapping declared scopes onto host
//!    permission rules is a decision the design does not make. The consequence is
//!    explicit: a host that asks for permission will wait, because this one-wave
//!    loop answers no prompt.
//! 9. **Prompt.** The shared compiler includes the role contract, protocol,
//!    run ID, task and approvals. The prepared bytes and their fingerprint
//!    travel together through submission. Declared scopes do not grant access.
//! 10. **Bound.** Every admitted prompt is prepared up front. If any exceeds
//!     [`MAX_PROMPT_BYTES`] (8 KiB of UTF-8), the whole wave is refused before
//!     its first reservation or host call.
//! 11. **Reconciliation identity.** The observed session ID and directory must
//!     match the attempt and checkout. The actor is the run's backend. Only an
//!     unbound attempt uses `ReconcileStopped`; a resumed worker uses `Terminal`
//!     with the same identity, which core checks against its existing binding.
//! 12. **Candidate classification.** `Run` exposes no public accessor for the
//!     ambiguous, bound or terminal flags, so candidates are classified from the
//!     recorded events: a spawn is ambiguous when `SpawnAmbiguous` is recorded,
//!     bound when `Bind` or either reconciliation event is recorded, and terminal
//!     when `Terminal` or `ReconcileStopped` is recorded. Only the journal is
//!     read; no state is re-derived.
//! 13. **Missing ambiguity marker.** When the host reports a live session for an
//!     attempt the journal never marked ambiguous, the spawn provably reached the
//!     host while the journal's account is incomplete. The pass still resumes—
//!     the binding is recoverable from the attempt id—and reports
//!     [`OperatorReason::AmbiguityUnrecorded`] so the gap is visible instead of
//!     silent.
//! 14. **Telemetry.** Both entry points take an optional
//!     [`TelemetryWriter`]. When it is present they append raw observations to
//!     `telemetry.jsonl` beside the checkpoint: wave boundaries, spawn and prompt
//!     requests with the duration measured around each call, the observed session
//!     state, and one conductor-usage record per pass. The writer returns
//!     nothing on failure, so a broken telemetry path cannot change a report, a
//!     reservation or the checkpoint; a test compares the checkpoint bytes with
//!     and without telemetry and with a writer whose writes all fail. No leader
//!     decision reads the sidecar, and the conductor never claims a model or
//!     provider it does not have: conductor usage is recorded as unknown.
//! 15. **Route evidence.** The create answer carries the model the host resolved.
//!     For a routed task the conductor compares it with the frozen route: equal
//!     is [`RouteEvidence::Resolved`], absent is [`RouteEvidence::Unreported`],
//!     and different stops the wave before the prompt and fences the attempt.
//!     None of the three proves the model that serves the turn: the audited host
//!     contract exposes a resolved model, not a requested-versus-served pair
//!     (`docs/probes/opencode-sdk-1.19.3.md`). The report therefore says
//!     "resolved" or "unreported", never "served".
//!
//! # Failure handling
//!
//! A reserve failure stops the wave. The reservations already committed stay
//! committed, and the error carries them, so the caller is never blinded to work
//! that exists in the journal. A host failure after a successful reserve stops
//! the wave the same way: the reservation is *not* undone, and the error carries
//! the committed prefix plus the session of the task that failed.
//!
//! A host failure means the request may have been delivered. The conductor
//! therefore records [`TrustedAction::SpawnAmbiguous`] for that attempt before
//! returning, so the journal states "unsettled spawn" instead of leaving an
//! unmarked open reservation, and the error says whether that record committed.
//! If the record itself is refused — core allows one ambiguous spawn per attempt
//! — the error carries both facts, because an attempt that the journal does not
//! mark is exactly the one an operator must not treat as settled.
//!
//! # Reconciliation
//!
//! [`reconcile`] is the recovery pass. Its candidates are the attempts
//! `Run::unreconciled` reports and the attempts the journal flags ambiguous that
//! are still unbound with no terminal observation, in `AttemptId` order. For each
//! one it asks [`Host::state`] and then does exactly one of three things: settles a
//! confirmed terminal outcome, resumes a live session, or writes nothing and
//! returns an [`OperatorNeed`] because the host cannot be consulted or its answer
//! cannot be told apart from "never started". It never emits `Retry`, `Verify`,
//! `Integrate` or `SettleFailure`: host completion is an observation,
//! not evidence of a result.
//!
//! # Bounds
//!
//! One host session and one prompt request per admitted task in a wave, and one
//! `state` read per reconciliation candidate. No retries, no streams, no message
//! reads. The prompt is bounded by [`MAX_PROMPT_BYTES`], and the wave size is
//! bounded by the plan's `max_parallel`.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    time::Instant,
};

use metatron_core::{
    lifecycle::{
        AttemptId, EventKind, RouteBinding, Run, TaskState, TerminalObservation, TrustedAction,
        WorkerExit, WorkerIdentity,
    },
    plan::{Task, ValidatedPlan},
    prompt::PromptMetadata,
    routing::{
        profile::ResolvedProfile,
        swarm::{self, Held},
    },
    runtime::{Attestation, Revision, Runtime, RuntimeError, Snapshot},
};

use crate::{
    client::OpenCodeHost,
    error::HostError,
    telemetry::{
        CostObservation, Event as TelemetryEvent, ExitState, ObservationDraft, PassOutcome,
        Role as TelemetryRole, TelemetryWriter, TokenCounts, UnknownReason, UsageObservation,
    },
    types::{Admission, ExecutionOutcome, ModelRef, Prompt, SessionId, SessionSpec, SessionState},
};

/// Stable wire code for a reservation the wave could not commit.
pub const CODE_RESERVE: &str = "routing.dispatch.reserve";
/// Stable wire code for a host call that failed after its reservation committed.
pub const CODE_HOST: &str = "routing.dispatch.host";
/// Stable wire code for a journal read that failed before any task was chosen.
pub const CODE_SNAPSHOT: &str = "routing.dispatch.snapshot";
/// Stable wire code for a reconciliation write the journal refused.
pub const CODE_RECONCILE: &str = "routing.dispatch.reconcile";
/// The caller's proposed work does not match the journal.
pub const CODE_PLAN_MISMATCH: &str = "routing.dispatch.plan_mismatch";
/// Stable wire code for an absent or malformed route.
pub const CODE_ROUTE: &str = "routing.dispatch.route";
/// The admitted wave contains a required prompt that exceeds the transport cap.
pub const CODE_PROMPT: &str = "prompt.dispatch.too_large";

/// The largest prompt this module will submit, in UTF-8 bytes.
pub use metatron_core::prompt::MAX_PROMPT_BYTES;

/// The model id sent at create time.
///
/// This slice has no resolved route, so it claims no model: the host resolves
/// this id to its own default and no [`Host::set_model`] call follows. A later
/// slice that owns model routing replaces it.
pub const DEFAULT_MODEL_ID: &str = "default";

/// Marker used by older versions that truncated prompts.
pub const TRUNCATED_MARKER: &str =
    "\n[prompt truncated at the 8 KiB bound: the declared lists above are incomplete]";

/// The host seam the conductor drives.
///
/// Four host operations are enough for one wave plus one reconciliation, and
/// separating them from [`OpenCodeHost`] keeps the loop testable without a
/// socket: a test supplies its own `Host` and records the calls. No other
/// component is intercepted.
pub trait Host {
    /// Create the session for one attempt. Retrying the same
    /// [`SessionSpec::id`] must return the same session.
    fn create_session(&self, spec: &SessionSpec) -> Result<SessionState, HostError>;

    /// Switch the session model. Retained on the seam because the routing slice
    /// needs it; this module never calls it.
    fn set_model(&self, session: &SessionId, model: &ModelRef) -> Result<(), HostError>;

    /// Admit one prompt. The answer is an admission, not a result.
    fn prompt(&self, session: &SessionId, prompt: &Prompt) -> Result<Admission, HostError>;

    /// The host's own view of the session. This is the reconciliation source:
    /// outcome, token totals, advisory cost and the clock.
    fn state(&self, session: &SessionId) -> Result<SessionState, HostError>;
}

impl Host for OpenCodeHost {
    fn create_session(&self, spec: &SessionSpec) -> Result<SessionState, HostError> {
        // Fully qualified: the inherent method of the same name is the one that
        // talks to the host.
        OpenCodeHost::create_session(self, spec)
    }

    fn set_model(&self, session: &SessionId, model: &ModelRef) -> Result<(), HostError> {
        OpenCodeHost::set_model(self, session, model)
    }

    fn prompt(&self, session: &SessionId, prompt: &Prompt) -> Result<Admission, HostError> {
        OpenCodeHost::prompt(self, session, prompt)
    }

    fn state(&self, session: &SessionId) -> Result<SessionState, HostError> {
        OpenCodeHost::state(self, session)
    }
}

/// One task whose reservation and host session were both committed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReservedTask {
    /// The task id the reservation names.
    pub task: String,
    /// The session created for the attempt (`SessionId::for_attempt`).
    pub session: SessionId,
    /// The size of the admitted prompt, in UTF-8 bytes.
    pub prompt_bytes: usize,
    /// Version, byte count and fingerprint of the exact submitted prompt.
    pub prompt_metadata: metatron_core::prompt::PromptMetadata,
    /// The route this task was dispatched on. `None` for an unrouted wave.
    pub route: Option<RouteDispatch>,
}

/// The route one task was dispatched on and the evidence the host returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteDispatch {
    /// The binding the reservation recorded and the session was created with.
    pub binding: RouteBinding,
    /// What the host's create answer proved about that binding.
    pub evidence: RouteEvidence,
}

/// What the host's create answer says about a requested route.
///
/// A mismatch is not a variant: it stops the wave before the prompt, so it never
/// reaches a report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RouteEvidence {
    /// The host reported a resolved model equal to the requested route.
    Resolved(ModelRef),
    /// The host reported no model identity, so nothing is known about the model
    /// that will serve the turn.
    Unreported,
}

impl RouteEvidence {
    /// Stable machine-readable name.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Resolved(_) => "resolved",
            Self::Unreported => "unreported",
        }
    }

    /// The model the host reported, when it reported one.
    pub fn model(&self) -> Option<&ModelRef> {
        match self {
            Self::Resolved(model) => Some(model),
            Self::Unreported => None,
        }
    }
}

impl fmt::Display for RouteEvidence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The frozen route for each task a routed wave may admit.
///
/// The caller must derive the bindings from the verified compiled artifact.
/// [`Runtime::reserve_routed`] requires an active policy and validates the
/// binding's shape, but does not verify its membership in the artifact.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RouteTable {
    bindings: BTreeMap<String, RouteBinding>,
}

impl RouteTable {
    /// An empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds or replaces the route for `task`, returning the previous one.
    pub fn insert(
        &mut self,
        task: impl Into<String>,
        binding: RouteBinding,
    ) -> Option<RouteBinding> {
        self.bindings.insert(task.into(), binding)
    }

    /// Builder form of [`Self::insert`].
    #[must_use]
    pub fn with(mut self, task: impl Into<String>, binding: RouteBinding) -> Self {
        self.insert(task, binding);
        self
    }

    /// The route frozen for `task`, if the table has one.
    pub fn binding(&self, task: &str) -> Option<&RouteBinding> {
        self.bindings.get(task)
    }

    /// Number of tasks the table routes.
    pub fn len(&self) -> usize {
        self.bindings.len()
    }

    /// Whether the table routes nothing.
    pub fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }
}

/// The result of one wave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaveReport {
    /// Committed reservations in wave order. Empty when nothing was admitted.
    pub reserved: Vec<ReservedTask>,
    /// Tasks the admission policy held back, in ready order.
    pub held: Vec<Held>,
    /// Revision of the last committed write; the snapshot revision when the
    /// wave was empty.
    pub revision: Revision,
}

impl WaveReport {
    /// Whether the wave committed nothing at all.
    pub fn is_empty(&self) -> bool {
        self.reserved.is_empty()
    }
}

/// The result of one reconciliation pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReconcileReport {
    /// Attempts that were settled or resumed, in candidate order.
    pub reconciled: Vec<ReconciledAttempt>,
    /// Bound sessions reported busy by a checkout poll. Their fences remain.
    pub observed_busy: Vec<AttemptId>,
    /// Decisions the pass deliberately left to the operator, in candidate order.
    pub needs_operator: Vec<OperatorNeed>,
    /// Revision of the journal after the pass; the snapshot revision when
    /// nothing was written.
    pub revision: Revision,
}

/// One attempt the pass acted on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReconciledAttempt {
    /// The attempt that was reconciled.
    pub attempt: AttemptId,
    /// What the pass did with it.
    pub outcome: ReconcileOutcome,
}

/// What reconciliation did with one attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconcileOutcome {
    /// The host reports live work. The worker is bound and the fence cleared;
    /// observation of the existing work resumes and nothing is started.
    Resumed,
    /// The host reports a confirmed terminal outcome. The worker is bound and
    /// the outcome recorded; the task is not verified, integrated or retried.
    Stopped,
}

impl ReconcileOutcome {
    /// Stable machine-readable name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Resumed => "resumed",
            Self::Stopped => "stopped",
        }
    }
}

impl fmt::Display for ReconcileOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A decision the conductor deliberately refuses to make.
///
/// Reconciliation reports one of these instead of guessing. It is not an error:
/// the journal is unchanged and safe, and the decision belongs to an operator
/// who can inspect the host directly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperatorNeed {
    /// The attempt that needs the decision.
    pub attempt: AttemptId,
    /// Why this pass could not decide.
    pub reason: OperatorReason,
}

/// Why reconciliation handed an attempt back to the operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperatorReason {
    /// The host could not be consulted, so nothing about the attempt is known.
    /// The fence stays and no write is attempted.
    HostUnavailable,
    /// The session lookup returned 404. This does not establish whether the
    /// worker ran, so the attempt stays fenced just as for a transport error.
    SessionNotFound,
    /// The observed session ID or checkout does not match this reservation.
    SessionMismatch,
    /// The host's answer cannot be told apart from "never started" and "finished
    /// without a settlement" — for example an idle session with no outcome. The
    /// pass writes nothing rather than settling or resuming on a guess.
    AmbiguousOutcome,
    /// The host proves the session exists, but the journal never marked the
    /// spawn ambiguous. The pass resumes the work and reports the gap, because
    /// the journal's account of an unsettled spawn is incomplete.
    AmbiguityUnrecorded,
}

impl OperatorReason {
    /// Stable machine-readable name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HostUnavailable => "host_unavailable",
            Self::SessionNotFound => "session_not_found",
            Self::SessionMismatch => "session_mismatch",
            Self::AmbiguousOutcome => "ambiguous_outcome",
            Self::AmbiguityUnrecorded => "ambiguity_unrecorded",
        }
    }
}

impl fmt::Display for OperatorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What the journal recorded about a failed host call's possibly-delivered
/// request.
///
/// An `Err` from [`Host::create_session`] or [`Host::prompt`] does not prove the
/// host did nothing: the request may have been delivered and only the answer
/// lost. This value says whether that uncertainty reached the journal.
#[derive(Debug)]
pub enum SpawnRecord {
    /// [`TrustedAction::SpawnAmbiguous`] is committed, so the journal states the
    /// unsettled spawn and reconciliation will see it.
    Recorded,
    /// The journal refused the marker. The request may still have reached the
    /// host, so the attempt must be treated as possibly acted on even though the
    /// journal does not say so.
    ///
    /// Boxed so a failure report stays cheap to return.
    Refused(Box<RuntimeError>),
}

impl SpawnRecord {
    /// Stable machine-readable name.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Recorded => "recorded",
            Self::Refused(_) => "refused",
        }
    }

    /// The runtime's refusal, when the marker did not commit.
    pub fn refusal(&self) -> Option<&RuntimeError> {
        match self {
            Self::Recorded => None,
            Self::Refused(error) => Some(error),
        }
    }
}

impl fmt::Display for SpawnRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Recorded => f.write_str("recorded"),
            Self::Refused(error) => write!(f, "not recorded: {error}"),
        }
    }
}

/// Why a dispatch wave or a reconciliation pass stopped.
#[derive(Debug)]
#[non_exhaustive]
pub enum DispatchError {
    /// The caller's plan differs from the one stored by this run.
    PlanMismatch,
    /// The journal could not be read, so no task was chosen and nothing was
    /// reserved.
    ///
    /// This variant is an addition to the assignment's two: a snapshot failure
    /// happens before any task exists and folding it into [`Self::Reserve`]
    /// would name a task that was never selected.
    Snapshot {
        /// The runtime's own refusal.
        error: RuntimeError,
    },
    /// A reservation could not be committed. Reservations committed earlier in
    /// the same wave stay committed and are listed.
    Reserve {
        /// The task whose reservation failed.
        task: String,
        /// The runtime's own refusal.
        error: RuntimeError,
        /// Reservations committed before the failure, in wave order.
        reserved: Vec<ReservedTask>,
    },
    /// A host call failed after the task's reservation committed. The
    /// reservation is not undone.
    Host {
        /// The task whose host call failed.
        task: String,
        /// The session the failed call addressed, when one was already known.
        session: Option<SessionId>,
        /// The host's own refusal.
        error: HostError,
        /// What the journal recorded about the possibly-delivered request.
        ambiguity: SpawnRecord,
        /// Reservations committed before the failure, in wave order. The failed
        /// task is not part of this prefix.
        reserved: Vec<ReservedTask>,
    },
    /// A reconciliation write was refused. The attempts reconciled earlier in
    /// the same pass stay committed and are carried in the partial report,
    /// together with the operator needs established before the failure.
    Reconcile {
        /// The attempt whose reconciliation write failed.
        attempt: AttemptId,
        /// The runtime's own refusal.
        error: RuntimeError,
        /// What the pass had committed before the failure. Its `revision` is
        /// the last committed revision.
        committed: Box<ReconcileReport>,
    },
    /// A routed wave admitted a task without a valid binding. The wave is
    /// refused before the first reservation, so nothing was written.
    Route {
        /// The first admitted task without a valid route, in wave order.
        task: String,
    },
    /// A required prompt exceeds the byte cap. No task was reserved.
    PromptTooLarge {
        /// The first task whose prompt is oversized.
        task: String,
        /// Complete UTF-8 length, including framing.
        bytes: usize,
    },
}

impl DispatchError {
    /// Stable machine-readable code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::PlanMismatch => CODE_PLAN_MISMATCH,
            Self::Snapshot { .. } => CODE_SNAPSHOT,
            Self::Reserve { .. } => CODE_RESERVE,
            Self::Host { .. } => CODE_HOST,
            Self::Reconcile { .. } => CODE_RECONCILE,
            Self::Route { .. } => CODE_ROUTE,
            Self::PromptTooLarge { .. } => CODE_PROMPT,
        }
    }

    /// Reservations that stayed committed. Empty when the wave stopped before
    /// committing anything.
    pub fn reserved(&self) -> &[ReservedTask] {
        match self {
            Self::PlanMismatch
            | Self::Snapshot { .. }
            | Self::Reconcile { .. }
            | Self::Route { .. }
            | Self::PromptTooLarge { .. } => &[],
            Self::Reserve { reserved, .. } | Self::Host { reserved, .. } => reserved,
        }
    }

    /// The task the wave stopped at, when there was one.
    pub fn task(&self) -> Option<&str> {
        match self {
            Self::PlanMismatch | Self::Snapshot { .. } => None,
            Self::Reserve { task, .. }
            | Self::Host { task, .. }
            | Self::Route { task }
            | Self::PromptTooLarge { task, .. } => Some(task),
            Self::Reconcile { attempt, .. } => Some(attempt.task.as_str()),
        }
    }
}

impl fmt::Display for DispatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PlanMismatch => write!(
                f,
                "{CODE_PLAN_MISMATCH}: plan differs from the run's journal"
            ),
            Self::Snapshot { error } => write!(f, "{}: {error}", CODE_SNAPSHOT),
            Self::Reserve {
                task,
                error,
                reserved,
            } => write!(
                f,
                "{}: task {task:?} could not be reserved after {} committed reservation(s): {error}",
                CODE_RESERVE,
                reserved.len()
            ),
            Self::Host {
                task,
                error,
                ambiguity,
                reserved,
                ..
            } => write!(
                f,
                "{}: task {task:?} failed on the host after {} committed reservation(s): {error}; the ambiguous spawn was {ambiguity}",
                CODE_HOST,
                reserved.len()
            ),
            Self::Reconcile {
                attempt,
                error,
                committed,
            } => write!(
                f,
                "{}: attempt {:?} could not be reconciled after {} reconciled attempt(s): {error}",
                CODE_RECONCILE,
                attempt.task,
                committed.reconciled.len()
            ),
            Self::Route { task } => write!(
                f,
                "{}: task {task:?} has no valid route in the table; nothing was reserved",
                CODE_ROUTE
            ),
            Self::PromptTooLarge { task, bytes } => write!(
                f,
                "{CODE_PROMPT}: task {task:?} requires {bytes} UTF-8 bytes; limit is {MAX_PROMPT_BYTES}"
            ),
        }
    }
}

impl std::error::Error for DispatchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Snapshot { error }
            | Self::Reserve { error, .. }
            | Self::Reconcile { error, .. } => Some(error),
            // The ambiguity refusal, when there is one, is described by
            // `Display`; a single `source` cannot carry both.
            Self::Host { error, .. } => Some(error),
            Self::PlanMismatch | Self::Route { .. } | Self::PromptTooLarge { .. } => None,
        }
    }
}

/// Reserves and starts at most one admitted wave.
///
/// See the module documentation for the loop, the caller contract, every
/// derived value and the failure semantics. The function is deterministic for a
/// given run state, plan, profile and `reserve`: its decisions read no clock,
/// performs no retry and derives every string from its inputs. The optional
/// telemetry writer stamps wall-clock and monotonic time into the sidecar only;
/// nothing it records feeds back into admission, prompting or the ledger.
///
/// # Errors
///
/// [`DispatchError::Snapshot`] when the journal cannot be read.
/// [`DispatchError::PlanMismatch`] and [`DispatchError::PromptTooLarge`]
/// reject the whole wave before the first reservation.
/// [`DispatchError::Reserve`] when a reservation is refused, and
/// [`DispatchError::Host`] when a session or prompt call fails after its
/// reservation committed. Every variant carries the committed prefix.
pub fn dispatch_wave(
    runtime: &mut Runtime,
    plan: &ValidatedPlan,
    profile: &ResolvedProfile,
    host: &dyn Host,
    reserve: usize,
    telemetry: Option<&mut TelemetryWriter>,
) -> Result<WaveReport, DispatchError> {
    dispatch_selected_wave(
        runtime,
        plan,
        profile,
        host,
        reserve,
        WaveSelection::default(),
        telemetry,
    )
}

/// Reserves and starts at most one admitted wave, each task on its frozen route.
///
/// The loop and the failure semantics are those of [`dispatch_wave`], with two
/// differences. Every admitted task must have a binding in `routes`; a missing or malformed
/// one refuses the whole wave before the first reservation commits
/// ([`DispatchError::Route`]). Each reservation is [`Runtime::reserve_routed`],
/// so the journal records the route in the same transaction, and the session is
/// created with that route's provider and model instead of [`DEFAULT_MODEL_ID`].
///
/// # Evidence, not proof
///
/// The host's create answer carries the model it resolved. For a routed task the
/// conductor compares that answer with the requested route: equal is recorded as
/// [`RouteEvidence::Resolved`], absent as [`RouteEvidence::Unreported`], and
/// different stops the wave before the prompt, because prompting would run the
/// task on a model the policy did not freeze. None of the three proves the model
/// that serves the turn — the audited host contract exposes a resolved model, not
/// a requested-versus-served pair — so the report never says "served".
///
/// # Errors
///
/// As [`dispatch_wave`], plus [`DispatchError::Route`] when an admitted task has
/// no valid binding.
pub fn dispatch_routed_wave(
    runtime: &mut Runtime,
    plan: &ValidatedPlan,
    profile: &ResolvedProfile,
    host: &dyn Host,
    reserve: usize,
    routes: &RouteTable,
    telemetry: Option<&mut TelemetryWriter>,
) -> Result<WaveReport, DispatchError> {
    dispatch_selected_wave(
        runtime,
        plan,
        profile,
        host,
        reserve,
        WaveSelection {
            routes: Some(routes),
            exclude_task: None,
        },
        telemetry,
    )
}

/// Constraints on a fresh wave; these do not alter the run or grant dispatch authority.
#[derive(Clone, Copy, Debug, Default)]
pub struct WaveSelection<'a> {
    pub routes: Option<&'a RouteTable>,
    /// After a task-local refusal, this task and all its dependents are ineligible
    /// for the replacement wave. Only the run's current ready batch is considered.
    pub exclude_task: Option<&'a str>,
}

/// Re-run admission and prompt preflight from a fresh snapshot with the supplied
/// selection. An exclusion does not retry, skip, or otherwise change task state.
pub fn dispatch_selected_wave(
    runtime: &mut Runtime,
    plan: &ValidatedPlan,
    profile: &ResolvedProfile,
    host: &dyn Host,
    reserve: usize,
    selection: WaveSelection<'_>,
    telemetry: Option<&mut TelemetryWriter>,
) -> Result<WaveReport, DispatchError> {
    let mut telemetry = telemetry;
    let result = dispatch_wave_inner(
        runtime,
        plan,
        profile,
        host,
        reserve,
        selection,
        telemetry.as_deref_mut(),
    );
    finish_wave(runtime, telemetry, result)
}

/// Records the pass-level observations and returns the wave result unchanged.
fn finish_wave(
    runtime: &Runtime,
    telemetry: Option<&mut TelemetryWriter>,
    result: Result<WaveReport, DispatchError>,
) -> Result<WaveReport, DispatchError> {
    let run_id = match &telemetry {
        // A snapshot that fails here cannot change the wave result: the event is
        // skipped, and the caller still sees the same report or error.
        Some(_) => runtime
            .snapshot()
            .ok()
            .map(|snapshot| snapshot.run().context().run_id.clone()),
        None => None,
    };
    if let (Some(writer), Some(run_id)) = (telemetry, run_id) {
        let (outcome, reserved, held) = match &result {
            Ok(report) => (
                PassOutcome::Ok,
                Some(report.reserved.len()),
                Some(report.held.len()),
            ),
            Err(_) => (PassOutcome::Failed, None, None),
        };
        writer.record(ObservationDraft::new(
            run_id.clone(),
            TelemetryRole::Conductor,
            conductor_usage(),
        ));
        writer.record(ObservationDraft::new(
            run_id,
            TelemetryRole::Conductor,
            TelemetryEvent::DispatchWaveFinished {
                outcome,
                reserved,
                held,
            },
        ));
    }
    result
}

fn dispatch_wave_inner(
    runtime: &mut Runtime,
    plan: &ValidatedPlan,
    profile: &ResolvedProfile,
    host: &dyn Host,
    reserve: usize,
    selection: WaveSelection<'_>,
    telemetry: Option<&mut TelemetryWriter>,
) -> Result<WaveReport, DispatchError> {
    let snapshot = runtime
        .snapshot()
        .map_err(|error| DispatchError::Snapshot { error })?;
    let run = snapshot.run();
    if plan.plan() != run.validated_plan().plan() {
        return Err(DispatchError::PlanMismatch);
    }
    let wave = admit(
        run,
        profile.target_parallel(),
        reserve,
        selection.exclude_task,
    );
    let prepared = prepare(&snapshot, wave, selection.routes, &run.context().backend)?;
    prepared.submit(runtime, host, telemetry)
}

fn admit(run: &Run, target: usize, reserve: usize, exclude_task: Option<&str>) -> swarm::Wave {
    let plan = run.validated_plan();
    let mut ready = run.ready();
    if let Some(task) = exclude_task {
        let mut excluded = BTreeSet::from([task]);
        loop {
            let count = excluded.len();
            for task in &plan.plan().tasks {
                if task
                    .depends_on
                    .iter()
                    .any(|id| excluded.contains(id.as_str()))
                {
                    excluded.insert(task.id.as_str());
                }
            }
            if count == excluded.len() {
                break;
            }
        }
        ready.retain(|id| !excluded.contains(id));
    }
    let active = tasks_where(plan, run, |state| {
        matches!(
            state,
            TaskState::Running | TaskState::Reported | TaskState::Integrated
        )
    });
    let verified = tasks_where(plan, run, |state| state == TaskState::Verified);
    let slots = plan
        .plan()
        .max_parallel
        .saturating_sub(run.occupied_slots());
    let budget_left = plan.plan().max_dispatches.saturating_sub(run.dispatches());
    swarm::admit(
        plan,
        &ready,
        &active,
        &verified,
        slots,
        target,
        budget_left,
        reserve,
    )
}

struct PreparedTask<'a> {
    task: &'a Task,
    spec: SessionSpec,
    prompt: Prompt,
    metadata: PromptMetadata,
    route: Option<RouteBinding>,
}

/// A checkout-bound submission. The host driver can inspect, but cannot
/// substitute, the envelopes and prompt fingerprints before committing.
pub struct PreparedWave<'a> {
    snapshot: &'a Snapshot,
    tasks: Vec<PreparedTask<'a>>,
    held: Vec<Held>,
}

/// One assigned checkout has one writer/observer slot, even for disjoint tasks.
/// A Git binding is the journal actor, never an OpenCode provider ID.
pub fn prepare_checkout<'a>(
    snapshot: &'a Snapshot,
    routes: Option<&RouteTable>,
) -> Result<PreparedWave<'a>, DispatchError> {
    let run = snapshot.run();
    let wave = if run.occupied_slots() == 0 {
        admit(run, 1, 0, None)
    } else {
        swarm::Wave::default()
    };
    prepare(snapshot, wave, routes, "opencode")
}

fn prepare<'a>(
    snapshot: &'a Snapshot,
    wave: swarm::Wave,
    routes: Option<&RouteTable>,
    default_provider: &str,
) -> Result<PreparedWave<'a>, DispatchError> {
    let run = snapshot.run();
    let plan = run.validated_plan();

    // A routed wave must cover every task it is about to admit. Checked before
    // the first write so a missing route leaves the journal untouched instead of
    // stranding a reservation the caller cannot dispatch.
    if let Some(missing) = routes.and_then(|routes| {
        wave.admitted()
            .iter()
            .find(|task| !routes.binding(task).is_some_and(RouteBinding::is_valid))
    }) {
        return Err(DispatchError::Route {
            task: missing.clone(),
        });
    }
    let prepared = wave
        .admitted()
        .iter()
        .map(|task_id| {
            // Admission only returns IDs found in the plan.
            let task = plan
                .plan()
                .tasks
                .iter()
                .find(|task| task.id == *task_id)
                .expect("admission only returns ids it found in the plan");
            let route = routes.and_then(|table| table.binding(task_id)).cloned();
            let model = match &route {
                Some(binding) => ModelRef::new(binding.provider.clone(), binding.model.clone()),
                None => ModelRef::new(default_provider, DEFAULT_MODEL_ID),
            };
            let attempt = run
                .next_attempt(task_id)
                .expect("admitted task has an attempt left");
            let session = SessionId::for_attempt(&attempt);
            let spec = session_spec(&session, &run.context().worktree, model, task_id);
            metatron_core::prompt::compile(&run.context().run_id, task, &plan.plan().approvals)
                .map(|(text, metadata)| PreparedTask {
                    task,
                    spec,
                    prompt: Prompt::text(text),
                    metadata,
                    route,
                })
                .map_err(|error| DispatchError::PromptTooLarge {
                    task: task_id.clone(),
                    bytes: error.bytes,
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(PreparedWave {
        snapshot,
        tasks: prepared,
        held: wave.held().to_vec(),
    })
}

impl PreparedWave<'_> {
    pub fn tasks(&self) -> impl Iterator<Item = (&Task, &SessionSpec, &PromptMetadata)> {
        self.tasks
            .iter()
            .map(|entry| (entry.task, &entry.spec, &entry.metadata))
    }

    /// Submit exactly the inspected envelope. Check the binding as well as
    /// revision: unrelated journals can have the same event count.
    pub fn dispatch(
        self,
        runtime: &mut Runtime,
        host: &dyn Host,
    ) -> Result<WaveReport, DispatchError> {
        self.dispatch_observed(runtime, host, None)
    }

    /// Check for drift during a multi-checkout preflight without reserving.
    /// Submission repeats this check and uses the captured revision for CAS.
    pub fn check_current(&self, runtime: &Runtime) -> Result<(), DispatchError> {
        let current = runtime
            .snapshot()
            .map_err(|error| DispatchError::Snapshot { error })?;
        let run = current.run();
        let expected = self.snapshot.run();
        if run.context() != expected.context()
            || run.validated_plan().plan() != expected.validated_plan().plan()
            || run.events() != expected.events()
            || current.revision() != self.snapshot.revision()
        {
            return Err(DispatchError::PlanMismatch);
        }
        Ok(())
    }

    /// Dispatch the prepared checkout with optional observation-only telemetry.
    pub fn dispatch_observed(
        self,
        runtime: &mut Runtime,
        host: &dyn Host,
        mut telemetry: Option<&mut TelemetryWriter>,
    ) -> Result<WaveReport, DispatchError> {
        self.check_current(runtime)?;
        let result = self.submit(runtime, host, telemetry.as_deref_mut());
        finish_wave(runtime, telemetry, result)
    }

    fn submit(
        self,
        runtime: &mut Runtime,
        host: &dyn Host,
        telemetry: Option<&mut TelemetryWriter>,
    ) -> Result<WaveReport, DispatchError> {
        let run_id = &self.snapshot.run().context().run_id;
        let mut revision = self.snapshot.revision();
        let mut reserved = Vec::with_capacity(self.tasks.len());
        let mut telemetry = telemetry;

        emit(
            &mut telemetry,
            run_id,
            TelemetryEvent::DispatchWaveStarted {
                admitted: self.tasks.len(),
            },
        );

        for entry in self.tasks {
            let task_id = &entry.task.id;
            let spec = entry.spec;
            let prompt = entry.prompt;
            let route = entry.route.as_ref();

            let committed = match route {
                Some(binding) => runtime.reserve_routed(revision, task_id, binding.clone()),
                None => runtime.reserve(revision, task_id),
            }
            .map_err(|error| DispatchError::Reserve {
                task: task_id.clone(),
                error,
                reserved: reserved.clone(),
            })?;
            revision = committed.revision;

            let session = SessionId::for_attempt(&committed.value.attempt);
            let attempt = committed.value.attempt.clone();

            emit_attempt(
                &mut telemetry,
                &attempt,
                TelemetryEvent::SpawnRequested {
                    session: session.to_string(),
                },
                route.map(|binding| (binding.provider.as_str(), binding.model.as_str())),
            );
            let started = Instant::now();
            let created = match host.create_session(&spec).and_then(|state| {
                if state.id != session.as_str()
                    || state.directory.as_deref().map(std::path::Path::new)
                        != Some(std::path::Path::new(&spec.directory))
                {
                    return Err(HostError::protocol(
                        "unexpected session identity or checkout",
                    ));
                }
                Ok(state)
            }) {
                Ok(state) => state,
                Err(error) => {
                    emit_attempt(
                        &mut telemetry,
                        &attempt,
                        TelemetryEvent::SpawnAmbiguous {
                            session: session.to_string(),
                            elapsed_ns: elapsed(started),
                        },
                        route.map(|binding| (binding.provider.as_str(), binding.model.as_str())),
                    );
                    let ambiguity = record_spawn_ambiguity(runtime, revision, &attempt);
                    return Err(DispatchError::Host {
                        task: task_id.clone(),
                        session: Some(session),
                        error,
                        ambiguity,
                        reserved,
                    });
                }
            };

            // The create answer is the only model identity the host exposes. For a
            // routed task it is checked before the prompt: a different model would
            // run the task on a route the policy did not freeze.
            let route_dispatch = match route {
                Some(binding) => Some(RouteDispatch {
                    binding: binding.clone(),
                    evidence: match created.model.as_ref() {
                        Some(resolved)
                            if resolved.provider_id == binding.provider
                                && resolved.id == binding.model =>
                        {
                            RouteEvidence::Resolved(resolved.clone())
                        }
                        Some(resolved) => {
                            let error = HostError::protocol(format!(
                                "the host resolved model {}/{} for a route that requested {}/{}",
                                resolved.provider_id, resolved.id, binding.provider, binding.model
                            ));
                            // The session exists, so this is not an unsettled
                            // spawn; it is an attempt that must not be prompted.
                            // `SpawnAmbiguous` is the only fence core offers, and
                            // the error carries the real cause.
                            emit_attempt(
                                &mut telemetry,
                                &attempt,
                                TelemetryEvent::SpawnAmbiguous {
                                    session: session.to_string(),
                                    elapsed_ns: elapsed(started),
                                },
                                Some((binding.provider.as_str(), binding.model.as_str())),
                            );
                            let ambiguity = record_spawn_ambiguity(runtime, revision, &attempt);
                            return Err(DispatchError::Host {
                                task: task_id.clone(),
                                session: Some(session),
                                error,
                                ambiguity,
                                reserved,
                            });
                        }
                        None => RouteEvidence::Unreported,
                    },
                }),
                None => None,
            };
            let observed = route_dispatch
                .as_ref()
                .and_then(|dispatch| dispatch.evidence.model())
                .map(|model| (model.provider_id.as_str(), model.id.as_str()));

            emit_attempt(
                &mut telemetry,
                &attempt,
                TelemetryEvent::SpawnConfirmed {
                    session: session.to_string(),
                    elapsed_ns: elapsed(started),
                },
                observed,
            );

            emit_attempt(
                &mut telemetry,
                &attempt,
                TelemetryEvent::PromptRequested {
                    session: session.to_string(),
                },
                observed,
            );
            let started = Instant::now();
            let admission = host.prompt(&session, &prompt).and_then(|ack| {
                if ack.id.trim().is_empty()
                    || ack
                        .session_id
                        .as_deref()
                        .is_some_and(|id| id != session.as_str())
                {
                    return Err(HostError::protocol("invalid prompt admission identity"));
                }
                Ok(ack)
            });
            if let Err(error) = admission {
                emit_attempt(
                    &mut telemetry,
                    &attempt,
                    TelemetryEvent::PromptAmbiguous {
                        session: session.to_string(),
                        elapsed_ns: elapsed(started),
                    },
                    observed,
                );
                let ambiguity = record_spawn_ambiguity(runtime, revision, &attempt);
                return Err(DispatchError::Host {
                    task: task_id.clone(),
                    session: Some(session),
                    error,
                    ambiguity,
                    reserved,
                });
            }
            emit_attempt(
                &mut telemetry,
                &attempt,
                TelemetryEvent::PromptAccepted {
                    session: session.to_string(),
                    elapsed_ns: elapsed(started),
                },
                observed,
            );

            reserved.push(ReservedTask {
                task: task_id.clone(),
                session,
                prompt_bytes: prompt.text.len(),
                prompt_metadata: entry.metadata,
                route: route_dispatch,
            });
        }

        Ok(WaveReport {
            reserved,
            held: self.held,
            revision,
        })
    }
}

/// A conductor observation that is not attempt-scoped.
fn emit(telemetry: &mut Option<&mut TelemetryWriter>, run_id: &str, event: TelemetryEvent) {
    let Some(writer) = telemetry.as_deref_mut() else {
        return;
    };
    writer.record(ObservationDraft::new(
        run_id,
        TelemetryRole::Conductor,
        event,
    ));
}

/// A session observation or worker accounting record about one attempt.
///
/// `model` carries the provider and model id the observation is about: the
/// requested route on a spawn request, the host's resolved model on a confirmed
/// spawn or an accepted prompt. `None` leaves both fields null.
fn emit_attempt(
    telemetry: &mut Option<&mut TelemetryWriter>,
    attempt: &AttemptId,
    event: TelemetryEvent,
    model: Option<(&str, &str)>,
) {
    let Some(writer) = telemetry.as_deref_mut() else {
        return;
    };
    let role = match event {
        TelemetryEvent::WorkerUsage { .. } | TelemetryEvent::WorkerExit { .. } => {
            TelemetryRole::Worker
        }
        _ => TelemetryRole::Conductor,
    };
    let mut draft =
        ObservationDraft::new(attempt.run_id.clone(), role, event).with_attempt(attempt.clone());
    if let Some((provider, id)) = model {
        draft = draft.with_model(provider, id);
    }
    writer.record(draft);
}

/// The conductor has no host session, so its own usage is not observable.
fn conductor_usage() -> TelemetryEvent {
    TelemetryEvent::ConductorUsage {
        usage: crate::telemetry::UsageObservation::unknown(
            crate::telemetry::UnknownReason::ConductorNotHosted,
        ),
    }
}

fn elapsed(started: Instant) -> u64 {
    started.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64
}

/// Record that a host call failed without proving the host did nothing.
///
/// The refusal is returned instead of swallowed: the caller has to report an
/// attempt the journal does not mark, and core refuses a second ambiguous spawn
/// for the same attempt.
fn record_spawn_ambiguity(
    runtime: &mut Runtime,
    revision: Revision,
    attempt: &AttemptId,
) -> SpawnRecord {
    let action = TrustedAction::SpawnAmbiguous(attempt.clone());
    match runtime.attest(revision, Attestation::from_trusted_driver(action)) {
        Ok(_) => SpawnRecord::Recorded,
        Err(error) => SpawnRecord::Refused(Box::new(error)),
    }
}

/// What the journal records about one attempt's spawn and terminal state.
#[derive(Clone, Copy, Debug, Default)]
struct AttemptFacts<'a> {
    ambiguous: bool,
    terminal: bool,
    bound: Option<&'a WorkerIdentity>,
}

/// One attempt reconciliation may act on.
struct Candidate {
    attempt: AttemptId,
    ambiguous: bool,
    bound: Option<WorkerIdentity>,
}

/// The attempts this pass may act on, in `AttemptId` order.
///
/// A candidate is either fenced (`Run::unreconciled`) or an ambiguous spawn that
/// is still unbound and has no terminal observation — the exact state that makes
/// core's `can_dispatch` refuse the run. A bound attempt is no longer an
/// unsettled spawn even though its ambiguity marker stays in the journal
/// forever, so it is only a candidate while a fence covers it. Both sources are
/// journal facts; the flags are read back from the recorded events because `Run`
/// exposes no public accessor for them, and this pass classifies recorded facts
/// instead of re-deriving the state machine.
fn candidates(run: &Run) -> Vec<Candidate> {
    let mut facts: BTreeMap<AttemptId, AttemptFacts> = BTreeMap::new();
    for event in run.events() {
        match &event.kind {
            EventKind::Reserved(reservation) => {
                facts.entry(reservation.attempt.clone()).or_default();
            }
            EventKind::Trusted(TrustedAction::SpawnAmbiguous(attempt)) => {
                facts.entry(attempt.clone()).or_default().ambiguous = true;
            }
            EventKind::Trusted(TrustedAction::Bind { attempt, worker })
            | EventKind::Trusted(TrustedAction::ReconcileActive { attempt, worker }) => {
                facts.entry(attempt.clone()).or_default().bound = Some(worker);
            }
            EventKind::Trusted(TrustedAction::ReconcileStopped {
                attempt, worker, ..
            }) => {
                let fact = facts.entry(attempt.clone()).or_default();
                fact.bound = Some(worker);
                fact.terminal = true;
            }
            EventKind::Trusted(TrustedAction::Terminal { attempt, .. }) => {
                facts.entry(attempt.clone()).or_default().terminal = true;
            }
            _ => {}
        }
    }

    let mut found: BTreeMap<AttemptId, Candidate> = BTreeMap::new();
    for attempt in run.unreconciled() {
        let fact = facts.get(attempt).copied().unwrap_or_default();
        found.insert(
            attempt.clone(),
            Candidate {
                attempt: attempt.clone(),
                ambiguous: fact.ambiguous,
                bound: fact.bound.cloned(),
            },
        );
    }
    for (attempt, fact) in facts {
        if fact.ambiguous && !fact.terminal && fact.bound.is_none() {
            found.entry(attempt.clone()).or_insert(Candidate {
                attempt,
                ambiguous: true,
                bound: None,
            });
        }
    }
    found.into_values().collect()
}

/// The worker exit the host's terminal outcome maps to.
///
/// An outcome this client does not model is reported as a stop, never as a
/// completion: an unknown end is not evidence that the worker succeeded.
fn exit_for(outcome: &ExecutionOutcome) -> WorkerExit {
    match outcome {
        ExecutionOutcome::Succeeded => WorkerExit::Completed,
        ExecutionOutcome::Failed => WorkerExit::Failed,
        ExecutionOutcome::Interrupted | ExecutionOutcome::Unknown(_) => WorkerExit::Stopped,
    }
}

/// Settles, resumes or hands back every attempt the journal cannot account for.
///
/// See the module documentation. The pass is deterministic: candidates are read
/// in `AttemptId` order, each one costs exactly one [`Host::state`] call, and the
/// writes are constants of the observed state. It never retries, verifies,
/// integrates or settles a failure: host completion is
/// an observation, not evidence of a result.
///
/// # Errors
///
/// [`DispatchError::Snapshot`] when the journal cannot be read, and
/// [`DispatchError::Reconcile`] when a reconciliation write is refused; the
/// latter carries every attempt already reconciled and every need already
/// established.
pub fn reconcile<H: Host + ?Sized>(
    runtime: &mut Runtime,
    host: &H,
    telemetry: Option<&mut TelemetryWriter>,
) -> Result<ReconcileReport, DispatchError> {
    reconcile_pass(runtime, host, telemetry, false)
}

/// A short-lived checkout controller does not need to clear the recovery
/// fence of an already bound busy session: each reopen projects it again.
/// Use [`reconcile`] to resume supervision in a long-lived runtime.
pub fn poll_checkout<H: Host + ?Sized>(
    runtime: &mut Runtime,
    host: &H,
    telemetry: Option<&mut TelemetryWriter>,
) -> Result<ReconcileReport, DispatchError> {
    reconcile_pass(runtime, host, telemetry, true)
}

fn reconcile_pass<H: Host + ?Sized>(
    runtime: &mut Runtime,
    host: &H,
    mut telemetry: Option<&mut TelemetryWriter>,
    poll: bool,
) -> Result<ReconcileReport, DispatchError> {
    let result = reconcile_inner(runtime, host, telemetry.as_deref_mut(), poll);
    let run_id = match &telemetry {
        Some(_) => runtime
            .snapshot()
            .ok()
            .map(|snapshot| snapshot.run().context().run_id.clone()),
        None => None,
    };
    if let (Some(writer), Some(run_id)) = (telemetry, run_id) {
        let (outcome, reconciled, needs) = match &result {
            Ok(report) => (
                PassOutcome::Ok,
                Some(report.reconciled.len()),
                Some(report.needs_operator.len()),
            ),
            Err(_) => (PassOutcome::Failed, None, None),
        };
        writer.record(ObservationDraft::new(
            run_id,
            TelemetryRole::Conductor,
            TelemetryEvent::ReconcileFinished {
                outcome,
                reconciled,
                needs,
            },
        ));
    }
    result
}

fn reconcile_inner<H: Host + ?Sized>(
    runtime: &mut Runtime,
    host: &H,
    telemetry: Option<&mut TelemetryWriter>,
    poll: bool,
) -> Result<ReconcileReport, DispatchError> {
    let mut telemetry = telemetry;
    let (candidates, mut revision, backend, worktree) = {
        let snapshot = runtime
            .snapshot()
            .map_err(|error| DispatchError::Snapshot { error })?;
        let run = snapshot.run();
        (
            candidates(run),
            snapshot.revision(),
            run.context().backend.clone(),
            run.context().worktree.clone(),
        )
    };

    let mut report = ReconcileReport {
        reconciled: Vec::new(),
        observed_busy: Vec::new(),
        needs_operator: Vec::new(),
        revision,
    };

    for candidate in candidates {
        let attempt = candidate.attempt;
        let session = SessionId::for_attempt(&attempt);

        let state = match host.state(&session) {
            Ok(state)
                if state.id != session.as_str()
                    || state.directory.as_deref().map(std::path::Path::new)
                        != Some(std::path::Path::new(&worktree)) =>
            {
                report.needs_operator.push(OperatorNeed {
                    attempt,
                    reason: OperatorReason::SessionMismatch,
                });
                continue;
            }
            Ok(state) => state,
            // Nothing is known, so nothing is written: the fence and the
            // ambiguity marker stay exactly as they are.
            Err(error) => {
                report.needs_operator.push(OperatorNeed {
                    attempt,
                    reason: match error {
                        HostError::Status { status: 404 } => OperatorReason::SessionNotFound,
                        _ => OperatorReason::HostUnavailable,
                    },
                });
                continue;
            }
        };

        let undecidable = state.is_idle() || state.time.busy.is_none();
        emit_attempt(
            &mut telemetry,
            &attempt,
            TelemetryEvent::SessionObserved {
                state: if state.terminal_outcome().is_some() {
                    crate::telemetry::ObservedState::Terminal
                } else if undecidable {
                    crate::telemetry::ObservedState::Undecidable
                } else {
                    crate::telemetry::ObservedState::Live
                },
            },
            state
                .model
                .as_ref()
                .map(|model| (model.provider_id.as_str(), model.id.as_str())),
        );

        let worker = WorkerIdentity {
            handle: state.id.clone(),
            actor: backend.clone(),
        };
        let decision = match state.terminal_outcome() {
            // The host is definitively done. Settle the observation; the task is
            // still not verified, integrated or retried.
            Some(outcome) => Some((
                if candidate.bound.is_some() {
                    TrustedAction::Terminal {
                        attempt: attempt.clone(),
                        observation: TerminalObservation::Worker {
                            worker,
                            outcome: exit_for(outcome),
                        },
                    }
                } else {
                    TrustedAction::ReconcileStopped {
                        attempt: attempt.clone(),
                        worker,
                        outcome: exit_for(outcome),
                    }
                },
                ReconcileOutcome::Stopped,
                None,
            )),
            // Known but not decidable: "never started" and "finished without a
            // settlement" look the same here.
            None if undecidable => None,
            None if poll && candidate.bound.is_some() => {
                if candidate.bound.as_ref() == Some(&worker) {
                    report.observed_busy.push(attempt);
                } else {
                    report.needs_operator.push(OperatorNeed {
                        attempt,
                        reason: OperatorReason::SessionMismatch,
                    });
                }
                continue;
            }
            // The work exists and is still running. Bind it and clear the fence;
            // this resumes observation and starts nothing.
            None => Some((
                TrustedAction::ReconcileActive {
                    attempt: attempt.clone(),
                    worker,
                },
                ReconcileOutcome::Resumed,
                (!candidate.ambiguous && candidate.bound.is_none())
                    .then_some(OperatorReason::AmbiguityUnrecorded),
            )),
        };

        let Some((action, outcome, need)) = decision else {
            report.needs_operator.push(OperatorNeed {
                attempt,
                reason: OperatorReason::AmbiguousOutcome,
            });
            continue;
        };

        match runtime.attest(revision, Attestation::from_trusted_driver(action)) {
            Ok(committed) => revision = committed.revision,
            Err(error) => {
                // The partial report is the committed prefix: what was written
                // before this refusal, and every need established so far.
                report.revision = revision;
                return Err(DispatchError::Reconcile {
                    attempt,
                    error,
                    committed: Box::new(report),
                });
            }
        }
        // Emit session totals once, after winning the terminal journal write.
        if let Some(terminal) = state.terminal_outcome() {
            let model = state
                .model
                .as_ref()
                .map(|m| (m.provider_id.as_str(), m.id.as_str()));
            let usage = match state.tokens.as_ref() {
                Some(t) => UsageObservation::host_reported(
                    TokenCounts {
                        input: t.input,
                        output: t.output,
                        reasoning: t.reasoning,
                        cache_read: t.cache_read,
                        cache_write: t.cache_write,
                    },
                    CostObservation::unknown(),
                ),
                None => UsageObservation::unknown(UnknownReason::HostOmitted),
            };
            let exit = match exit_for(terminal) {
                WorkerExit::Completed => ExitState::Completed,
                WorkerExit::Failed => ExitState::Failed,
                WorkerExit::Stopped => ExitState::Stopped,
            };
            emit_attempt(
                &mut telemetry,
                &attempt,
                TelemetryEvent::WorkerUsage { usage },
                model,
            );
            emit_attempt(
                &mut telemetry,
                &attempt,
                TelemetryEvent::WorkerExit { exit },
                model,
            );
        }
        report.reconciled.push(ReconciledAttempt {
            attempt: attempt.clone(),
            outcome,
        });
        if let Some(reason) = need {
            report.needs_operator.push(OperatorNeed { attempt, reason });
        }
    }

    report.revision = runtime
        .snapshot()
        .map_err(|error| DispatchError::Snapshot { error })?
        .revision();
    Ok(report)
}

/// Plan tasks whose current run state satisfies `wanted`, in plan order.
///
/// An id the run does not know is not in any state: `Run::state` refuses it, and
/// a task the run cannot describe cannot be in flight either.
fn tasks_where<'a>(
    plan: &'a ValidatedPlan,
    run: &Run,
    wanted: impl Fn(TaskState) -> bool,
) -> Vec<&'a str> {
    plan.plan()
        .tasks
        .iter()
        .filter(|task| run.state(&task.id).is_ok_and(&wanted))
        .map(|task| task.id.as_str())
        .collect()
}

/// The session created for one attempt.
fn session_spec(session: &SessionId, worktree: &str, model: ModelRef, task: &str) -> SessionSpec {
    let mut spec = SessionSpec::new(
        session.clone(),
        worktree.to_owned(),
        model,
        // No rules: see interpretation note 8.
        Vec::new(),
    );
    spec.title = Some(format!("metatron: {task}"));
    spec
}
