//! Specialist Request Protocol (SRP) engine.
//!
//! This is a pure, in-memory decision engine for bounded worker specialist
//! requests. It is deliberately not wired into the lifecycle journal: it owns
//! no store, reads no clock, performs no I/O and dispatches nothing. A caller
//! (the conductor) supplies the immutable [`ValidatedPlan`] and a trusted
//! [`SrpEnv`] snapshot of the facts that live in `Run`, and receives either a
//! recorded request or one of the five decisions.
//!
//! # Invariants
//!
//! - Recording a request grants nothing. Only an [`SrpOutcome::Approve`]
//!   decision creates a live [`SpecialistGrant`], and a grant never spawns or
//!   charges a dispatch.
//! - Every request receives at most one decision. A second decision for the
//!   same request is rejected.
//! - Duplicate open requests, and re-asks with unchanged normalized evidence,
//!   collapse to [`RequestOutcome::Duplicate`] without appending an audit step.
//!   Dedupe is evaluated before the open/budget caps so a retry after a lost
//!   acknowledgement still observes the same request id, as the design
//!   requires; the caps only bound genuinely new requests.
//! - Scope proposals are exact members of the task's already-validated scopes.
//!   A proposal can never expand a plan task, check, approval or permission.
//! - State is derived from the bounded [`SrpRecord`] audit. [`SrpEngine::replay`]
//!   reconstructs the engine from a recorded audit and refuses divergence.
//!
//! # Integration boundary (not implemented here)
//!
//! The conductor must, outside this crate: persist these records in the run's
//! journal, append the lifecycle reservation with the granted profile, call
//! [`SrpEngine::consume_grant`] when that reservation commits, and call
//! [`SrpEngine::release_grant`] on terminal task states or explicit release.
//! The reservation path still owns dispatch charging, persist-before-spawn and
//! recovery. Until that wiring exists this module proves the validation and
//! audit rules, not that a specialist was hosted.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::lifecycle::{AttemptId, RunState, TaskState, WorkerIdentity};
use crate::plan::{Mode, Role, Task, ValidatedPlan};

/// Bound for `goal`, `evidence` and `deliverable` request text.
pub const MAX_REQUEST_TEXT_BYTES: usize = 512;
/// Bound for a raw `blocker` string before normalization.
pub const MAX_BLOCKER_RAW_BYTES: usize = 512;
/// Bound for the whitespace-normalized, lowercased blocker dedupe text.
pub const MAX_BLOCKER_BYTES: usize = 256;
/// Maximum proposed read and write scopes combined.
pub const MAX_SRP_SCOPES: usize = 8;
/// Maximum skills in a specialist profile.
pub const MAX_SRP_SKILLS: usize = 8;
/// Maximum bytes per skill name.
pub const MAX_SRP_SKILL_BYTES: usize = 64;
/// Maximum bytes per proposed scope, matching the plan scope bound.
pub const MAX_SRP_SCOPE_BYTES: usize = 1024;
/// Bound for a decision brief, guidance or reason.
pub const MAX_SRP_DECISION_TEXT_BYTES: usize = 512;
/// Bound for a decision or release actor.
pub const MAX_SRP_ACTOR_BYTES: usize = 96;
/// One open request per attempt.
pub const MAX_OPEN_REQUESTS_PER_ATTEMPT: usize = 1;
/// Mirrors `lifecycle::MAX_ATTEMPTS`; a grant never adds an attempt.
pub const MAX_TASK_ATTEMPTS: u8 = 3;
/// Defensive cap on the audited record list.
pub const MAX_AUDIT_STEPS: usize = 256;

/// Stable identity of one recorded request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SrpRequestId(pub u64);

/// The requested executor profile. Skills are method, not permission.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpecialistProfile {
    pub role: Role,
    pub skills: Vec<String>,
}

/// A worker's bounded, structured request for another specialist.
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

/// A reference to a live grant, carried by the next reservation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpecialistGrantRef {
    pub request: SrpRequestId,
}

/// A live entitlement for the task's next attempt. It never spawns by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpecialistGrant {
    pub request: SrpRequestId,
    pub task: String,
    pub profile: SpecialistProfile,
    pub brief: String,
    pub consumed_by: Option<AttemptId>,
    pub released: bool,
}

/// The conductor's single authoritative decision for a request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SrpDecision {
    pub request: SrpRequestId,
    pub actor: String,
    pub outcome: SrpOutcome,
}

/// The five decision outcomes. External tagging matches the rest of the journal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SrpOutcome {
    Approve {
        specialist: SpecialistProfile,
        brief: String,
    },
    Guide {
        guidance: String,
    },
    Redirect {
        task: String,
        guidance: String,
    },
    Defer {
        reason: String,
    },
    SelfResolve {
        reason: String,
    },
}

/// Explicit end of a grant. The historical decision remains `Approved`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SrpRelease {
    pub request: SrpRequestId,
    pub actor: String,
    pub reason: String,
}

/// Derived request state, exposed for audit and tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestState {
    Open,
    Approved,
    Guided,
    Redirected,
    Deferred,
    SelfResolved,
}

/// Result of submitting a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestOutcome {
    /// A new request was recorded. Recording grants nothing.
    Recorded(SrpRequestId),
    /// An equivalent open or recently closed request already exists. No audit
    /// step was appended; the returned id is the earlier request.
    Duplicate(SrpRequestId),
}

/// Result of evaluating a decision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecisionEffect {
    /// An executor profile was granted for the task's next attempt.
    Granted(SpecialistGrantRef),
    /// The request was closed without a grant.
    Closed(RequestState),
}

/// Per-mode bounds from the design contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SrpLimits {
    pub open_requests: usize,
    pub open_grants: usize,
    pub requests_per_run: usize,
}

impl SrpLimits {
    pub const fn for_mode(mode: Mode) -> Self {
        match mode {
            Mode::Lite => Self {
                open_requests: 1,
                open_grants: 1,
                requests_per_run: 2,
            },
            Mode::Standard => Self {
                open_requests: 2,
                open_grants: 2,
                requests_per_run: 6,
            },
            Mode::Orchestra => Self {
                open_requests: 4,
                open_grants: 4,
                requests_per_run: 12,
            },
        }
    }
}

/// Trusted snapshot of the facts that live in `Run` but are not owned here.
///
/// The conductor builds this from its committed state. `attempt_open` is the
/// bound-attempt flag: true between a persisted reservation and its close.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskSnapshot {
    pub id: String,
    pub state: TaskState,
    pub attempts: u8,
    pub attempt_open: bool,
    pub bound_worker: Option<WorkerIdentity>,
    pub ambiguous: bool,
    pub in_reconcile: bool,
}

impl TaskSnapshot {
    pub fn new(id: impl Into<String>, state: TaskState, attempts: u8) -> Self {
        Self {
            id: id.into(),
            state,
            attempts,
            attempt_open: true,
            bound_worker: None,
            ambiguous: false,
            in_reconcile: false,
        }
    }

    pub fn with_worker(mut self, worker: WorkerIdentity) -> Self {
        self.bound_worker = Some(worker);
        self
    }

    pub fn with_attempt_open(mut self, open: bool) -> Self {
        self.attempt_open = open;
        self
    }

    pub fn ambiguous(mut self) -> Self {
        self.ambiguous = true;
        self
    }

    pub fn in_reconcile(mut self) -> Self {
        self.in_reconcile = true;
        self
    }
}

/// External facts the conductor must supply for validation. Nothing here is
/// inferred from the audit; a replay must carry the same snapshot per record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SrpEnv {
    pub run_state: RunState,
    /// Snapshot of the request's / decision's task.
    pub task: TaskSnapshot,
    /// Dispatch credits still available to the conductor at this instant.
    pub dispatch_credits: usize,
    /// Resolved snapshot of a redirect target, consulted only by `Redirect`.
    pub redirect_target: Option<TaskSnapshot>,
}

impl SrpEnv {
    pub fn new(task: TaskSnapshot) -> Self {
        Self {
            run_state: RunState::Running,
            task,
            dispatch_credits: 1,
            redirect_target: None,
        }
    }

    pub fn with_run_state(mut self, run_state: RunState) -> Self {
        self.run_state = run_state;
        self
    }

    pub fn with_dispatch_credits(mut self, credits: usize) -> Self {
        self.dispatch_credits = credits;
        self
    }

    pub fn with_redirect_target(mut self, target: TaskSnapshot) -> Self {
        self.redirect_target = Some(target);
        self
    }
}

/// One accepted, audited step. Rejected inputs produce an [`SrpError`] and no
/// step. `Requested`/`Decided` carry the trusted env that validated them, so a
/// replay is deterministic without re-reading a clock or a host.
///
/// This is the engine's audit envelope, not a journal record: only the
/// `request`/`decision`/`release` payloads are wire data. A journal integration
/// must persist those payloads and the reservation coupling as its own events;
/// `SrpEnv` is rebuilt from committed run state, never stored here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SrpRecord {
    Requested {
        request: SpecialistRequest,
        env: SrpEnv,
    },
    Decided {
        decision: SrpDecision,
        env: SrpEnv,
    },
    Released {
        release: SrpRelease,
    },
    /// Projection of a reservation that consumed a grant.
    Consumed {
        reference: SpecialistGrantRef,
        attempt: AttemptId,
    },
    /// Projection of a run cancellation.
    Cancelled,
}

/// Stable, static-message SRP errors. No new public error enum is added to the
/// lifecycle; the adapter maps these to structured responses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SrpError {
    RunCancelled,
    SenderMismatch,
    UnknownAttempt,
    UnboundWorker,
    TaskCannotAttempt,
    InvalidAttemptsMade,
    InvalidField,
    InvalidProfile,
    ScopeExpansion,
    RequestBudgetExhausted,
    OpenRequestLimit,
    AuditFull,
    UnknownRequest,
    RequestAlreadyDecided,
    RequesterCannotDecide,
    InvalidDecisionField,
    IncompatibleRole,
    IdenticalProfile,
    LiveGrantExists,
    DispatchBudgetEmpty,
    GrantLimit,
    InvalidRedirect,
    SnapshotMismatch,
    NoLiveGrant,
    GrantConsumed,
    GrantTaskMismatch,
    GrantReleased,
    ReplayMismatch,
}

impl SrpError {
    pub const fn message(self) -> &'static str {
        match self {
            Self::RunCancelled => "run is cancelled",
            Self::SenderMismatch => "request sender identity mismatch",
            Self::UnknownAttempt => "unknown or closed attempt",
            Self::UnboundWorker => "request requires a bound reconciled worker",
            Self::TaskCannotAttempt => "task cannot request a specialist",
            Self::InvalidAttemptsMade => "invalid attempts_made",
            Self::InvalidField => "invalid request field",
            Self::InvalidProfile => "invalid specialist profile",
            Self::ScopeExpansion => "request expands the task scope",
            Self::RequestBudgetExhausted => "request budget exhausted",
            Self::OpenRequestLimit => "open request limit reached",
            Self::AuditFull => "request audit limit reached",
            Self::UnknownRequest => "unknown request",
            Self::RequestAlreadyDecided => "request already decided",
            Self::RequesterCannotDecide => "requester cannot decide",
            Self::InvalidDecisionField => "invalid decision field",
            Self::IncompatibleRole => "specialist role cannot execute the task write policy",
            Self::IdenticalProfile => "specialist profile is identical to the task profile",
            Self::LiveGrantExists => "a live grant already exists for the task",
            Self::DispatchBudgetEmpty => "dispatch budget exhausted",
            Self::GrantLimit => "open grant limit reached",
            Self::InvalidRedirect => "invalid redirect target",
            Self::SnapshotMismatch => "task snapshot does not match the request target",
            Self::NoLiveGrant => "no live grant for the request",
            Self::GrantConsumed => "grant already consumed",
            Self::GrantTaskMismatch => "grant belongs to another task",
            Self::GrantReleased => "grant already released",
            Self::ReplayMismatch => "replay diverged from the recorded audit",
        }
    }
}

impl fmt::Display for SrpError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.message())
    }
}

impl std::error::Error for SrpError {}

type DedupeKey = (String, &'static str);

#[derive(Clone, Debug)]
struct ClosedSlot {
    request: SrpRequestId,
    evidence: String,
}

#[derive(Debug)]
struct DecisionRecord {
    actor: String,
    outcome: SrpOutcome,
}

#[derive(Debug)]
struct RequestSlot {
    request: SpecialistRequest,
    key: DedupeKey,
    decision: Option<DecisionRecord>,
}

impl RequestSlot {
    fn state(&self) -> RequestState {
        match &self.decision {
            None => RequestState::Open,
            Some(record) => state_for_outcome(&record.outcome),
        }
    }
}

/// Pure SRP engine. Clone-free construction, bounded audit, no host effects.
#[derive(Debug)]
pub struct SrpEngine {
    run_id: String,
    limits: SrpLimits,
    requests: BTreeMap<SrpRequestId, RequestSlot>,
    open: BTreeMap<DedupeKey, SrpRequestId>,
    open_by_attempt: BTreeMap<AttemptId, SrpRequestId>,
    closed: BTreeMap<DedupeKey, ClosedSlot>,
    grants: BTreeMap<SrpRequestId, SpecialistGrant>,
    recorded: usize,
    next_id: u64,
    cancelled: bool,
    audit: Vec<SrpRecord>,
}

impl SrpEngine {
    /// Creates an engine for a run. Limits follow the plan's mode when built
    /// with [`SrpEngine::for_plan`].
    pub fn new(run_id: impl Into<String>, mode: Mode) -> Self {
        Self {
            run_id: run_id.into(),
            limits: SrpLimits::for_mode(mode),
            requests: BTreeMap::new(),
            open: BTreeMap::new(),
            open_by_attempt: BTreeMap::new(),
            closed: BTreeMap::new(),
            grants: BTreeMap::new(),
            recorded: 0,
            next_id: 1,
            cancelled: false,
            audit: Vec::new(),
        }
    }

    pub fn for_plan(run_id: impl Into<String>, plan: &ValidatedPlan) -> Self {
        Self::new(run_id, plan.plan().mode)
    }

    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    pub fn limits(&self) -> SrpLimits {
        self.limits
    }

    pub fn recorded(&self) -> usize {
        self.recorded
    }

    pub fn open_requests(&self) -> usize {
        self.open.len()
    }

    pub fn open_grants(&self) -> usize {
        self.live_grant_count()
    }

    pub fn audit(&self) -> &[SrpRecord] {
        &self.audit
    }

    pub fn request(&self, id: SrpRequestId) -> Option<&SpecialistRequest> {
        self.requests.get(&id).map(|slot| &slot.request)
    }

    pub fn request_state(&self, id: SrpRequestId) -> Option<RequestState> {
        self.requests.get(&id).map(RequestSlot::state)
    }

    /// Actor that recorded the single decision for a request, if any.
    pub fn decided_by(&self, id: SrpRequestId) -> Option<&str> {
        self.requests
            .get(&id)
            .and_then(|slot| slot.decision.as_ref())
            .map(|record| record.actor.as_str())
    }

    pub fn open_request_for_attempt(&self, attempt: &AttemptId) -> Option<SrpRequestId> {
        self.open_by_attempt.get(attempt).copied()
    }

    /// Latest grant for a task, live or historical.
    pub fn grant_for_task(&self, task: &str) -> Option<&SpecialistGrant> {
        self.grants.values().rev().find(|grant| grant.task == task)
    }

    pub fn specialist_grant(&self, reference: &SpecialistGrantRef) -> Option<&SpecialistGrant> {
        self.grants.get(&reference.request)
    }

    /// The single unconsumed, unreleased grant for a task, if any.
    pub fn live_grant(&self, task: &str) -> Option<&SpecialistGrant> {
        self.live_grant_for(task)
    }

    /// The grant reference the next reservation for `task` must carry.
    pub fn reservation_ref(&self, task: &str) -> Option<SpecialistGrantRef> {
        self.live_grant_for(task).map(|grant| SpecialistGrantRef {
            request: grant.request,
        })
    }

    /// Validates and records a worker request. Recording grants no authority.
    pub fn submit_request(
        &mut self,
        plan: &ValidatedPlan,
        env: &SrpEnv,
        observed: &WorkerIdentity,
        request: SpecialistRequest,
    ) -> Result<RequestOutcome, SrpError> {
        self.ensure_audit_capacity()?;
        if self.cancelled || env.run_state == RunState::Cancelled {
            return Err(SrpError::RunCancelled);
        }
        if observed != &request.requester {
            return Err(SrpError::SenderMismatch);
        }
        if request.attempt.run_id != self.run_id || request.attempt.task != env.task.id {
            return Err(SrpError::UnknownAttempt);
        }
        let task = plan
            .plan()
            .tasks
            .iter()
            .find(|task| task.id == request.attempt.task)
            .ok_or(SrpError::UnknownAttempt)?;
        if request.attempt.number == 0
            || request.attempt.number != env.task.attempts
            || !env.task.attempt_open
        {
            return Err(SrpError::UnknownAttempt);
        }
        match env.task.bound_worker.as_ref() {
            Some(bound) if bound == observed && !env.task.ambiguous && !env.task.in_reconcile => {}
            _ => return Err(SrpError::UnboundWorker),
        }
        if !task_can_attempt(&env.task) {
            return Err(SrpError::TaskCannotAttempt);
        }
        if request.attempts_made >= request.attempt.number
            || request.attempts_made > MAX_TASK_ATTEMPTS
        {
            return Err(SrpError::InvalidAttemptsMade);
        }
        validate_request_fields(&request)?;
        validate_profile(&request.requested)?;
        validate_scopes(task, &request)?;

        let key = dedupe_key(&request);
        if let Some(existing) = self.open.get(&key) {
            return Ok(RequestOutcome::Duplicate(*existing));
        }
        if let Some(closed) = self.closed.get(&key)
            && closed.evidence == normalize(&request.evidence)
        {
            return Ok(RequestOutcome::Duplicate(closed.request));
        }
        if self.recorded >= self.limits.requests_per_run {
            return Err(SrpError::RequestBudgetExhausted);
        }
        if self.open.len() >= self.limits.open_requests {
            return Err(SrpError::OpenRequestLimit);
        }
        // One open request per attempt: the map admits a single entry per
        // `AttemptId`, so presence is the whole limit
        // ([`MAX_OPEN_REQUESTS_PER_ATTEMPT`] is 1).
        if self.open_by_attempt.contains_key(&request.attempt) {
            return Err(SrpError::OpenRequestLimit);
        }

        let id = SrpRequestId(self.next_id);
        self.next_id += 1;
        self.recorded += 1;
        self.open.insert(key.clone(), id);
        self.open_by_attempt.insert(request.attempt.clone(), id);
        self.requests.insert(
            id,
            RequestSlot {
                key,
                request: request.clone(),
                decision: None,
            },
        );
        self.audit.push(SrpRecord::Requested {
            request,
            env: env.clone(),
        });
        Ok(RequestOutcome::Recorded(id))
    }

    /// Validates and records exactly one decision for a request.
    pub fn decide(
        &mut self,
        plan: &ValidatedPlan,
        env: &SrpEnv,
        decision: SrpDecision,
    ) -> Result<DecisionEffect, SrpError> {
        self.ensure_audit_capacity()?;
        if self.cancelled || env.run_state == RunState::Cancelled {
            return Err(SrpError::RunCancelled);
        }
        let request = match self.requests.get(&decision.request) {
            Some(slot) if slot.decision.is_some() => return Err(SrpError::RequestAlreadyDecided),
            Some(slot) => slot.request.clone(),
            None => return Err(SrpError::UnknownRequest),
        };
        if !valid_actor(&decision.actor) {
            return Err(SrpError::InvalidDecisionField);
        }
        if decision.actor == request.requester.actor || decision.actor == request.requester.handle {
            return Err(SrpError::RequesterCannotDecide);
        }

        let task_id = request.attempt.task.clone();
        if env.task.id != task_id {
            return Err(SrpError::SnapshotMismatch);
        }
        let effect = match &decision.outcome {
            SrpOutcome::Approve { specialist, brief } => {
                if env.task.attempts != request.attempt.number {
                    return Err(SrpError::SnapshotMismatch);
                }
                if !valid_text(brief, MAX_SRP_DECISION_TEXT_BYTES) {
                    return Err(SrpError::InvalidDecisionField);
                }
                validate_profile(specialist)?;
                let plan_task = plan
                    .plan()
                    .tasks
                    .iter()
                    .find(|task| task.id == task_id)
                    .ok_or(SrpError::UnknownRequest)?;
                if !role_can_execute(specialist.role, &plan_task.writes) {
                    return Err(SrpError::IncompatibleRole);
                }
                if !profile_differs(plan_task, specialist) {
                    return Err(SrpError::IdenticalProfile);
                }
                if self.live_grant_for(&task_id).is_some() {
                    return Err(SrpError::LiveGrantExists);
                }
                if !task_can_attempt(&env.task) {
                    return Err(SrpError::TaskCannotAttempt);
                }
                if env.dispatch_credits == 0 {
                    return Err(SrpError::DispatchBudgetEmpty);
                }
                if self.live_grant_count() >= self.limits.open_grants {
                    return Err(SrpError::GrantLimit);
                }
                self.grants.insert(
                    decision.request,
                    SpecialistGrant {
                        request: decision.request,
                        task: task_id,
                        profile: specialist.clone(),
                        brief: brief.clone(),
                        consumed_by: None,
                        released: false,
                    },
                );
                DecisionEffect::Granted(SpecialistGrantRef {
                    request: decision.request,
                })
            }
            SrpOutcome::Guide { guidance } => {
                if !valid_text(guidance, MAX_SRP_DECISION_TEXT_BYTES) {
                    return Err(SrpError::InvalidDecisionField);
                }
                DecisionEffect::Closed(RequestState::Guided)
            }
            SrpOutcome::Redirect { task, guidance } => {
                if !valid_text(guidance, MAX_SRP_DECISION_TEXT_BYTES) {
                    return Err(SrpError::InvalidDecisionField);
                }
                if task.trim().is_empty() || task == &task_id {
                    return Err(SrpError::InvalidRedirect);
                }
                let target = env
                    .redirect_target
                    .as_ref()
                    .ok_or(SrpError::InvalidRedirect)?;
                if target.id != *task {
                    return Err(SrpError::InvalidRedirect);
                }
                if !plan
                    .plan()
                    .tasks
                    .iter()
                    .any(|plan_task| plan_task.id == *task)
                {
                    return Err(SrpError::InvalidRedirect);
                }
                if is_terminal(target.state) {
                    return Err(SrpError::InvalidRedirect);
                }
                DecisionEffect::Closed(RequestState::Redirected)
            }
            SrpOutcome::Defer { reason } | SrpOutcome::SelfResolve { reason } => {
                if !valid_text(reason, MAX_SRP_DECISION_TEXT_BYTES) {
                    return Err(SrpError::InvalidDecisionField);
                }
                DecisionEffect::Closed(state_for_outcome(&decision.outcome))
            }
        };

        let outcome = decision.outcome.clone();
        self.close(decision.request, &decision.actor, outcome);
        self.audit.push(SrpRecord::Decided {
            decision,
            env: env.clone(),
        });
        Ok(effect)
    }

    /// Ends a live grant explicitly. The historical decision stays `Approved`.
    pub fn release_grant(&mut self, release: SrpRelease) -> Result<(), SrpError> {
        self.ensure_audit_capacity()?;
        if !valid_actor(&release.actor) || !valid_text(&release.reason, MAX_SRP_DECISION_TEXT_BYTES)
        {
            return Err(SrpError::InvalidDecisionField);
        }
        {
            let grant = self
                .grants
                .get_mut(&release.request)
                .ok_or(SrpError::NoLiveGrant)?;
            if grant.consumed_by.is_some() {
                return Err(SrpError::GrantConsumed);
            }
            if grant.released {
                return Err(SrpError::GrantReleased);
            }
            grant.released = true;
        }
        self.audit.push(SrpRecord::Released { release });
        Ok(())
    }

    /// Marks a grant consumed by the reservation for the task's next attempt.
    pub fn consume_grant(
        &mut self,
        reference: &SpecialistGrantRef,
        attempt: &AttemptId,
    ) -> Result<(), SrpError> {
        self.ensure_audit_capacity()?;
        {
            let grant = self
                .grants
                .get_mut(&reference.request)
                .ok_or(SrpError::NoLiveGrant)?;
            if grant.task != attempt.task {
                return Err(SrpError::GrantTaskMismatch);
            }
            if grant.released {
                return Err(SrpError::GrantReleased);
            }
            if grant.consumed_by.is_some() {
                return Err(SrpError::GrantConsumed);
            }
            let requester = &self.requests[&reference.request].request.attempt;
            if attempt.run_id != self.run_id || attempt.number != requester.number + 1 {
                return Err(SrpError::UnknownAttempt);
            }
            grant.consumed_by = Some(attempt.clone());
        }
        self.audit.push(SrpRecord::Consumed {
            reference: *reference,
            attempt: attempt.clone(),
        });
        Ok(())
    }

    /// Cancels the run's SRP state: open requests are cleared and every live
    /// grant is released. Historical requests and decisions remain auditable.
    pub fn cancel(&mut self) -> Result<(), SrpError> {
        if self.cancelled {
            return Ok(());
        }
        self.ensure_audit_capacity()?;
        self.cancelled = true;
        self.open.clear();
        self.open_by_attempt.clear();
        for grant in self.grants.values_mut() {
            if grant.consumed_by.is_none() && !grant.released {
                grant.released = true;
            }
        }
        self.audit.push(SrpRecord::Cancelled);
        Ok(())
    }

    /// Rebuilds an engine from an accepted audit and refuses any divergence.
    pub fn replay(
        plan: &ValidatedPlan,
        run_id: &str,
        records: &[SrpRecord],
    ) -> Result<Self, SrpError> {
        let mut engine = Self::for_plan(run_id, plan);
        for record in records {
            match record {
                SrpRecord::Requested { request, env } => {
                    let observed = request.requester.clone();
                    match engine.submit_request(plan, env, &observed, request.clone())? {
                        RequestOutcome::Recorded(_) => {}
                        RequestOutcome::Duplicate(_) => return Err(SrpError::ReplayMismatch),
                    }
                }
                SrpRecord::Decided { decision, env } => {
                    engine.decide(plan, env, decision.clone())?;
                }
                SrpRecord::Released { release } => engine.release_grant(release.clone())?,
                SrpRecord::Consumed { reference, attempt } => {
                    engine.consume_grant(reference, attempt)?;
                }
                SrpRecord::Cancelled => engine.cancel()?,
            }
        }
        if engine.audit() != records {
            return Err(SrpError::ReplayMismatch);
        }
        Ok(engine)
    }

    fn ensure_audit_capacity(&self) -> Result<(), SrpError> {
        if self.audit.len() >= MAX_AUDIT_STEPS {
            return Err(SrpError::AuditFull);
        }
        Ok(())
    }

    fn live_grant_for(&self, task: &str) -> Option<&SpecialistGrant> {
        self.grants
            .values()
            .find(|grant| grant.task == task && !grant.released && grant.consumed_by.is_none())
    }

    fn live_grant_count(&self) -> usize {
        self.grants
            .values()
            .filter(|grant| !grant.released && grant.consumed_by.is_none())
            .count()
    }

    fn close(&mut self, id: SrpRequestId, actor: &str, outcome: SrpOutcome) {
        let (key, attempt, evidence) = match self.requests.get(&id) {
            Some(slot) => (
                slot.key.clone(),
                slot.request.attempt.clone(),
                normalize(&slot.request.evidence),
            ),
            None => return,
        };
        self.open.remove(&key);
        self.open_by_attempt.remove(&attempt);
        self.closed.insert(
            key,
            ClosedSlot {
                request: id,
                evidence,
            },
        );
        if let Some(slot) = self.requests.get_mut(&id) {
            slot.decision = Some(DecisionRecord {
                actor: actor.to_owned(),
                outcome,
            });
        }
    }
}

fn state_for_outcome(outcome: &SrpOutcome) -> RequestState {
    match outcome {
        SrpOutcome::Approve { .. } => RequestState::Approved,
        SrpOutcome::Guide { .. } => RequestState::Guided,
        SrpOutcome::Redirect { .. } => RequestState::Redirected,
        SrpOutcome::Defer { .. } => RequestState::Deferred,
        SrpOutcome::SelfResolve { .. } => RequestState::SelfResolved,
    }
}

fn normalize(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn dedupe_key(request: &SpecialistRequest) -> DedupeKey {
    (
        normalize(&request.blocker),
        role_key(request.requested.role),
    )
}

fn role_key(role: Role) -> &'static str {
    match role {
        Role::Scout => "scout",
        Role::Visionary => "visionary",
        Role::Architect => "architect",
        Role::Forge => "forge",
        Role::Oracle => "oracle",
        Role::Sentinel => "sentinel",
    }
}

fn valid_text(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.len() <= max
}

fn nonblank_bounded(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.len() <= max
}

fn valid_actor(actor: &str) -> bool {
    nonblank_bounded(actor, MAX_SRP_ACTOR_BYTES)
}

fn validate_request_fields(request: &SpecialistRequest) -> Result<(), SrpError> {
    if !valid_text(&request.goal, MAX_REQUEST_TEXT_BYTES)
        || !valid_text(&request.evidence, MAX_REQUEST_TEXT_BYTES)
        || !valid_text(&request.deliverable, MAX_REQUEST_TEXT_BYTES)
    {
        return Err(SrpError::InvalidField);
    }
    if !valid_text(&request.blocker, MAX_BLOCKER_RAW_BYTES) {
        return Err(SrpError::InvalidField);
    }
    if !valid_text(&normalize(&request.blocker), MAX_BLOCKER_BYTES) {
        return Err(SrpError::InvalidField);
    }
    Ok(())
}

fn validate_profile(profile: &SpecialistProfile) -> Result<(), SrpError> {
    if profile.skills.len() > MAX_SRP_SKILLS {
        return Err(SrpError::InvalidProfile);
    }
    let mut seen = BTreeSet::new();
    for skill in &profile.skills {
        if !nonblank_bounded(skill, MAX_SRP_SKILL_BYTES) || !seen.insert(skill.as_str()) {
            return Err(SrpError::InvalidProfile);
        }
    }
    Ok(())
}

fn validate_scopes(task: &Task, request: &SpecialistRequest) -> Result<(), SrpError> {
    if request.proposed_reads.len() + request.proposed_writes.len() > MAX_SRP_SCOPES {
        return Err(SrpError::ScopeExpansion);
    }
    let reads: BTreeSet<&str> = task.reads.iter().map(String::as_str).collect();
    let writes: BTreeSet<&str> = task.writes.iter().map(String::as_str).collect();
    let mut seen = BTreeSet::new();
    for scope in &request.proposed_reads {
        if !nonblank_bounded(scope, MAX_SRP_SCOPE_BYTES) || !seen.insert(scope.as_str()) {
            return Err(SrpError::ScopeExpansion);
        }
        if scope == "." {
            if !reads.contains(".") {
                return Err(SrpError::ScopeExpansion);
            }
        } else if !reads.contains(scope.as_str()) && !writes.contains(scope.as_str()) {
            return Err(SrpError::ScopeExpansion);
        }
    }
    for scope in &request.proposed_writes {
        if !nonblank_bounded(scope, MAX_SRP_SCOPE_BYTES) || !seen.insert(scope.as_str()) {
            return Err(SrpError::ScopeExpansion);
        }
        if scope == "." || !writes.contains(scope.as_str()) {
            return Err(SrpError::ScopeExpansion);
        }
    }
    Ok(())
}

fn task_can_attempt(task: &TaskSnapshot) -> bool {
    !is_terminal(task.state) && task.attempts < MAX_TASK_ATTEMPTS
}

fn is_terminal(state: TaskState) -> bool {
    matches!(
        state,
        TaskState::Verified | TaskState::Skipped | TaskState::Cancelled | TaskState::Blocked
    )
}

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
    if profile.role != task.role {
        return true;
    }
    let mut wanted = profile.skills.clone();
    wanted.sort();
    let mut planned = task.skills.clone();
    planned.sort();
    wanted != planned
}
