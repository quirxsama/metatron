//! Pure run transitions. Only the runtime may attest persistence, host state,
//! worktree inspection and evidence. Never route public requests to
//! [`Run::apply_trusted`] by deserializing their payloads as trusted actions.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::plan::{Mode, Plan, Role, Task, ValidatedPlan, scopes_overlap};
use crate::worktree::evidence_path;

const CHECKPOINT_VERSION: u32 = 1;
const MAX_ATTEMPTS: u8 = 3;
const MAX_VERIFICATIONS_PER_ATTEMPT: u8 = 2;
const MAX_VERIFICATION_FIELD_BYTES: usize = 512;
pub(crate) const MAX_SETTLEMENT_PATHS: usize = 32;
pub(crate) const MAX_SETTLEMENT_PATH_BYTES: usize = 256;
pub(crate) const MAX_SETTLEMENT_PATH_BYTES_TOTAL: usize = 2048;
const MAX_RELEASE_EVIDENCE_BYTES: usize = 512;
/// Worst-case encoded size of a settlement path list, reserved for every open
/// attempt so a maximal `Dirty` settlement stays writable at the contractual
/// minimum slack.
///
/// The payload is bounded by the raw-byte total, not by the per-path maximum:
/// 32 paths of 256 bytes (8192 raw) would already exceed
/// [`MAX_SETTLEMENT_PATH_BYTES_TOTAL`] and is refused before it can be
/// recorded. Accepted paths pass the evidence grammar
/// ([`crate::worktree::evidence_path`]), so they may contain non-ASCII text,
/// which JSON emits raw, and `"` or `\`, which escape to two bytes each. The
/// list therefore encodes to at most twice its raw bytes plus a small
/// per-path envelope, and the constant leaves headroom. Reserving the
/// per-path maximum instead (49 KiB per open attempt) would fit only eight of
/// the ten attempts an Orchestra run must be able to reserve.
pub(crate) const MAX_SETTLEMENT_PATH_LIST_BYTES: usize =
    MAX_SETTLEMENT_PATH_BYTES_TOTAL * 2 + MAX_SETTLEMENT_PATHS * 4 + 256;

/// Worst-case encoded size of a release's inspected path list.
///
/// A release is not a settlement credit: it can be requested at any time while
/// a hold exists, including after capacity is filled. The inspected list has
/// the same bounded shape as a settlement list, so the runtime reserves this
/// much for every active hold, and alongside the settlement credit for every
/// open attempt that could leave one.
pub(crate) const MAX_RELEASE_PATH_LIST_BYTES: usize = MAX_SETTLEMENT_PATH_LIST_BYTES;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunContext {
    pub run_id: String,
    pub backend: String,
    pub worktree: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttemptId {
    pub run_id: String,
    pub task: String,
    pub number: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reservation {
    pub attempt: AttemptId,
    pub sequence: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerIdentity {
    pub handle: String,
    pub actor: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Pending,
    Ready,
    Running,
    Reported,
    Integrated,
    Verified,
    Failed,
    Retrying,
    Blocked,
    Cancelled,
    Skipped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Running,
    Paused,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Usage {
    Unknown,
    Reported { tokens: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerReport {
    pub attempt: AttemptId,
    pub worker: WorkerIdentity,
    pub artifact: String,
    pub usage: Usage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerExit {
    Completed,
    Failed,
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum TerminalObservation {
    /// The backend has conclusively ruled out a worker for this reservation.
    NoWorker,
    Worker {
        worker: WorkerIdentity,
        outcome: WorkerExit,
    },
}

/// The worktree state observed after a failed attempt.
///
/// A settlement that is not known baseline-clean retains the task's declared
/// write scopes; only [`Self::BaselineRestored`] and [`Self::Unchanged`] release
/// them. Unknown and dirty outcomes are reported, never repaired here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum FailedWorktree {
    /// The assigned checkout was confirmed reverted to its baseline.
    BaselineRestored,
    /// The assigned checkout was inspected and holds no changes.
    Unchanged,
    /// The inspection found changes. Paths are bounded evidence; they are not
    /// a complete diff and are never applied anywhere.
    Dirty { paths: Vec<String> },
    /// The checkout could not be inspected. The state is unknown, not clean.
    Unknown,
}

impl FailedWorktree {
    /// Whether this observation permits releasing the task's write scopes.
    pub fn releases_scopes(&self) -> bool {
        matches!(self, Self::BaselineRestored | Self::Unchanged)
    }
}

/// The selected checkout's Git object format, attested by the runtime.
///
/// It is mandatory at run creation and belongs to the bound checkout, not to
/// the journal. Every artifact fingerprint is checked against it when an
/// integration or verification is recorded and when a checkpoint is restored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObjectFormat {
    Sha1,
    Sha256,
}

impl ObjectFormat {
    /// Digest length in lowercase hexadecimal characters.
    pub const fn hex_len(self) -> usize {
        match self {
            Self::Sha1 => 40,
            Self::Sha256 => 64,
        }
    }
}

/// A full immutable SHA-1 or SHA-256 digest in lowercase hexadecimal.
/// The runtime must resolve and attest the digest; parsing only validates syntax.
///
/// Deserialization and [`Self::parse`] are the legacy checkpoint-v1
/// compatibility path: v1 checkpoints do not store the checkout's object
/// format, so they accept either length. The restored run re-checks every
/// fingerprint against the [`ObjectFormat`] supplied at creation and refuses a
/// mismatch during replay. Call [`Self::parse_bound`] when constructing a new
/// digest and the format is known.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct ArtifactFingerprint(String);

impl ArtifactFingerprint {
    /// Parses a digest without an object-format expectation.
    ///
    /// This is the compatibility path for legacy checkpoint-v1 artifacts; it
    /// accepts either a 40- or 64-character digest. A run is never created
    /// without an [`ObjectFormat`], and every observation is re-checked against
    /// it, so this leniency cannot admit a mismatch into a live run. Prefer
    /// [`Self::parse_bound`] wherever the format is known.
    pub fn parse(value: &str) -> std::result::Result<Self, LifecycleError> {
        validate_fingerprint(value, None)?;
        Ok(Self(value.into()))
    }

    /// Parses a digest that must match a known Git object format.
    pub fn parse_bound(
        value: &str,
        format: ObjectFormat,
    ) -> std::result::Result<Self, LifecycleError> {
        validate_fingerprint(value, Some(format))?;
        Ok(Self(value.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The object format implied by the digest length.
    pub fn format(&self) -> ObjectFormat {
        if self.0.len() == ObjectFormat::Sha1.hex_len() {
            ObjectFormat::Sha1
        } else {
            ObjectFormat::Sha256
        }
    }

    pub fn matches_format(&self, format: ObjectFormat) -> bool {
        self.0.len() == format.hex_len()
    }
}

impl TryFrom<String> for ArtifactFingerprint {
    type Error = LifecycleError;

    fn try_from(value: String) -> Result<Self> {
        validate_fingerprint(&value, None)?;
        Ok(Self(value))
    }
}

fn validate_fingerprint(value: &str, expected: Option<ObjectFormat>) -> Result<()> {
    require(
        matches!(value.len(), 40 | 64)
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')),
        "expected a full lowercase SHA-1 or SHA-256 fingerprint",
    )?;
    if let Some(format) = expected {
        require(
            value.len() == format.hex_len(),
            "fingerprint does not match the bound Git object format",
        )?;
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Integration {
    pub attempt: AttemptId,
    pub candidate: String,
    pub artifact: ArtifactFingerprint,
    pub integrator: String,
    pub evidence: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckOutcome {
    Passed,
    Failed,
    NotRun,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckObservation {
    pub attempt: AttemptId,
    pub artifact: ArtifactFingerprint,
    pub name: String,
    pub runner: String,
    pub outcome: CheckOutcome,
    pub evidence: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewOutcome {
    Accepted,
    Rejected,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewObservation {
    pub attempt: AttemptId,
    pub artifact: ArtifactFingerprint,
    pub reviewer: String,
    pub role: Role,
    pub outcome: ReviewOutcome,
    pub evidence: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verification {
    pub attempt: AttemptId,
    pub checks: Vec<CheckObservation>,
    pub review: ReviewObservation,
}

/// Attestations from authenticated runtime control, adapters or evidence runners.
/// Serde is for the private ledger, not a public command/authentication protocol.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum TrustedAction {
    Approve {
        task: Option<String>,
        approval: String,
        actor: String,
    },
    /// Acknowledge only after atomically committing the reservation.
    ReservationPersisted(Reservation),
    Bind {
        attempt: AttemptId,
        worker: WorkerIdentity,
    },
    SpawnAmbiguous(AttemptId),
    Timeout(AttemptId),
    Terminal {
        attempt: AttemptId,
        observation: TerminalObservation,
    },
    ReconcileActive {
        attempt: AttemptId,
        worker: WorkerIdentity,
    },
    /// The backend identifies a stopped worker for a previously unbound reservation.
    ReconcileStopped {
        attempt: AttemptId,
        worker: WorkerIdentity,
        outcome: WorkerExit,
    },
    Integrate(Integration),
    /// A complete observation can succeed as a ledger write without verifying the task.
    Verify(Verification),
    /// Supersede the latest negative observation for this task and digest.
    /// `supersedes` is its event sequence. Previously negative gates need fresh
    /// evidence references. At most two observations may be recorded per attempt.
    Recheck {
        supersedes: u64,
        reason: String,
        verification: Verification,
    },
    SettleFailure {
        attempt: AttemptId,
        worktree: FailedWorktree,
        evidence: String,
    },
    /// Confirm that a held worktree and its scopes were inspected and may be
    /// released. This records a decision; it does not clean or revert anything.
    /// `inspected` asserts the roots that a clean post-settlement inspection
    /// covered and must be a bounded, non-empty, unique list of
    /// repository-relative evidence paths. Free text alone is refused.
    ReleaseWorktreeHold {
        task: String,
        inspected: Vec<String>,
        evidence: String,
    },
    Retry(String),
    Skip {
        task: String,
        evidence: String,
    },
    ChangeMode(Mode),
    Pause,
    Resume,
    Cancel,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum EventKind {
    Reserved(Reservation),
    Trusted(TrustedAction),
    WorkerReported(WorkerReport),
    RecoveryStarted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub sequence: u64,
    pub kind: EventKind,
}

/// Private storage DTO. Rebuild a live run with [`Run::restore`]; loading this
/// value alone does not validate the journal or confer dispatch authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    version: u32,
    context: RunContext,
    plan: Plan,
    events: Vec<Event>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LifecycleError(&'static str);

impl fmt::Display for LifecycleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for LifecycleError {}

type Result<T> = std::result::Result<T, LifecycleError>;

#[derive(Debug)]
struct Progress {
    state: TaskState,
    attempts: u8,
}

#[derive(Debug)]
struct OpenAttempt {
    reservation: Reservation,
    persisted: bool,
    ambiguous: bool,
    timed_out: bool,
    worker: Option<WorkerIdentity>,
    terminal: Option<TerminalObservation>,
    reported: Option<String>,
    integration: Option<Integration>,
    verification_count: u8,
}

pub(crate) struct OpenAttemptView<'a> {
    pub reservation: &'a Reservation,
    pub terminal: bool,
    pub bound: bool,
    pub ambiguous: bool,
    pub timed_out: bool,
    pub reported: bool,
    pub integrated: bool,
    pub checks: &'a [String],
    pub verifications_remaining: u8,
}

/// A failed attempt's frozen scope region.
///
/// It retains the task's declared writes, its declared reads and the observed
/// dirty paths, because the failure means none of them can be treated as
/// settled. `Unknown` has no observation to trust at all, so it freezes every
/// write.
#[derive(Debug)]
struct WorktreeHold {
    outcome: FailedWorktree,
    writes: Vec<String>,
    reads: Vec<String>,
    dirty: Vec<String>,
}

impl WorktreeHold {
    /// Paths this hold owns: declared writes plus observed dirty paths.
    fn frozen(&self) -> impl Iterator<Item = &String> {
        self.writes.iter().chain(&self.dirty)
    }

    /// Whether `task` may not be dispatched while this hold is in force.
    ///
    /// A candidate write or read conflicts with any frozen path
    /// ([`Self::frozen`]: declared writes plus observed dirty paths), because
    /// touching untrusted content there could capture or disturb it. A
    /// candidate write also conflicts with any path the failed task only read.
    /// Reads of a held read are admitted: the hold does not own that content.
    /// The whole-root sentence applies unchanged through [`scopes_overlap`], so
    /// a held read of `.` blocks every write.
    fn blocks(&self, task: &Task) -> bool {
        if matches!(self.outcome, FailedWorktree::Unknown) {
            // With no trustworthy tree observation, no declared write can be
            // proven safe. Read-only candidates stay admissible.
            return !task.writes.is_empty();
        }
        let writes_over_frozen = task
            .writes
            .iter()
            .any(|scope| self.frozen().any(|held| scopes_overlap(held, scope)));
        let writes_over_reads = task
            .writes
            .iter()
            .any(|scope| self.reads.iter().any(|held| scopes_overlap(held, scope)));
        let reads_over_frozen = task
            .reads
            .iter()
            .any(|scope| self.frozen().any(|held| scopes_overlap(held, scope)));
        writes_over_frozen || writes_over_reads || reads_over_frozen
    }
}

#[derive(Debug)]
pub struct Run {
    plan: ValidatedPlan,
    context: RunContext,
    mode: Mode,
    state: RunState,
    tasks: BTreeMap<String, Progress>,
    approvals: BTreeSet<(Option<String>, String)>,
    open: BTreeMap<String, OpenAttempt>,
    holds: BTreeMap<String, WorktreeHold>,
    handles: BTreeSet<String>,
    reconcile: BTreeSet<AttemptId>,
    last_negative: BTreeMap<(String, ArtifactFingerprint), u64>,
    object_format: ObjectFormat,
    dispatches: usize,
    events: Vec<Event>,
}

impl Run {
    /// `object_format` is the selected checkout's Git object format. It is
    /// mandatory: a run never silently accepts either digest length.
    pub fn new(
        plan: ValidatedPlan,
        context: RunContext,
        object_format: ObjectFormat,
    ) -> Result<Self> {
        require(
            [&context.run_id, &context.backend, &context.worktree]
                .into_iter()
                .all(|item| nonblank(item))
                && plan
                    .plan()
                    .run_id
                    .as_ref()
                    .is_none_or(|id| id == &context.run_id),
            "invalid run context",
        )?;
        let tasks = plan
            .plan()
            .tasks
            .iter()
            .map(|t| {
                (
                    t.id.clone(),
                    Progress {
                        state: TaskState::Pending,
                        attempts: 0,
                    },
                )
            })
            .collect();
        Ok(Self {
            mode: plan.plan().mode,
            plan,
            context,
            tasks,
            state: RunState::Running,
            approvals: BTreeSet::new(),
            open: BTreeMap::new(),
            holds: BTreeMap::new(),
            handles: BTreeSet::new(),
            reconcile: BTreeSet::new(),
            last_negative: BTreeMap::new(),
            object_format,
            dispatches: 0,
            events: Vec::new(),
        })
    }

    pub fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            version: CHECKPOINT_VERSION,
            context: self.context.clone(),
            plan: self.plan.plan().clone(),
            events: self.events.clone(),
        }
    }

    /// `observed` must come from the runtime after checking backend identity and
    /// worktree state; do not copy it out of the checkpoint. `object_format`
    /// must be the format the runtime attests for the selected checkout; the
    /// journal itself does not carry it. The caller must commit the recovery
    /// fence and reconciliation events before redispatch.
    pub fn restore(
        checkpoint: Checkpoint,
        observed: RunContext,
        object_format: ObjectFormat,
    ) -> Result<Self> {
        let mut run = Self::replay(checkpoint, observed, object_format)?;
        run.start_recovery()?;
        Ok(run)
    }

    pub(crate) fn replay(
        checkpoint: Checkpoint,
        observed: RunContext,
        object_format: ObjectFormat,
    ) -> Result<Self> {
        require(
            checkpoint.version == CHECKPOINT_VERSION,
            "unsupported lifecycle checkpoint version",
        )?;
        require(checkpoint.context == observed, "recovery context mismatch")?;
        let plan = ValidatedPlan::new(checkpoint.plan)
            .map_err(|_| LifecycleError("invalid checkpoint plan"))?;
        let mut run = Self::new(plan, observed, object_format)?;
        for event in checkpoint.events {
            run.record(event)?;
        }
        Ok(run)
    }

    pub(crate) fn start_recovery(&mut self) -> Result<()> {
        let needs_fence = self.open.values().any(|attempt| {
            attempt.terminal.is_none() && !self.reconcile.contains(&attempt.reservation.attempt)
        });
        if needs_fence {
            self.append(EventKind::RecoveryStarted)?;
        }
        Ok(())
    }

    pub(crate) fn open_attempts(&self) -> impl Iterator<Item = OpenAttemptView<'_>> {
        self.plan.plan().tasks.iter().filter_map(|task| {
            let attempt = self.open.get(&task.id)?;
            Some(OpenAttemptView {
                reservation: &attempt.reservation,
                terminal: attempt.terminal.is_some(),
                bound: attempt.worker.is_some(),
                ambiguous: attempt.ambiguous,
                timed_out: attempt.timed_out,
                reported: attempt.reported.is_some(),
                integrated: attempt.integration.is_some(),
                checks: &task.checks,
                verifications_remaining: MAX_VERIFICATIONS_PER_ATTEMPT - attempt.verification_count,
            })
        })
    }

    pub fn events(&self) -> &[Event] {
        &self.events
    }

    pub fn state(&self, task: &str) -> Result<TaskState> {
        let progress = self.progress(task)?;
        if progress.state != TaskState::Pending {
            return Ok(progress.state);
        }
        let specs = &self.plan.plan().tasks;
        let mut pending = vec![self.spec(task)?];
        let mut seen = BTreeSet::new();
        let mut ready = true;
        while let Some(spec) = pending.pop() {
            if !seen.insert(&spec.id) {
                continue;
            }
            for dep in &spec.depends_on {
                match self.tasks[dep].state {
                    TaskState::Verified => {}
                    TaskState::Failed | TaskState::Cancelled | TaskState::Skipped => {
                        return Ok(TaskState::Blocked);
                    }
                    _ => {
                        ready = false;
                        if let Some(prerequisite) = specs.iter().find(|t| &t.id == dep) {
                            pending.push(prerequisite);
                        }
                    }
                }
            }
        }
        Ok(if ready {
            TaskState::Ready
        } else {
            TaskState::Pending
        })
    }

    pub fn run_state(&self) -> RunState {
        self.state
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn dispatches(&self) -> usize {
        self.dispatches
    }

    pub fn occupied_slots(&self) -> usize {
        self.open.len()
    }

    pub fn unreconciled(&self) -> &BTreeSet<AttemptId> {
        &self.reconcile
    }

    /// The failure settlement outcome that retains this task's frozen region.
    /// While a hold exists the task cannot be retried and any candidate that
    /// conflicts with the declared writes, declared reads or observed dirty
    /// paths is excluded from the next ready batch until
    /// [`TrustedAction::ReleaseWorktreeHold`] records a structured clean
    /// inspection. An `Unknown` settlement blocks every candidate that declares
    /// a write.
    pub fn worktree_hold(&self, task: &str) -> Option<&FailedWorktree> {
        self.holds.get(task).map(|hold| &hold.outcome)
    }

    /// Tasks whose scopes are still frozen by a worktree hold.
    pub(crate) fn held_tasks(&self) -> impl Iterator<Item = &str> {
        self.holds.keys().map(String::as_str)
    }

    /// The Git object format bound at creation.
    pub fn object_format(&self) -> ObjectFormat {
        self.object_format
    }

    /// The next batch under the shared plan scheduler and current run policy.
    pub fn ready(&self) -> Vec<&str> {
        if self.can_dispatch().is_err() {
            return Vec::new();
        }
        let plan = self.plan.plan();
        if !self.approved(None, &plan.approvals) {
            return Vec::new();
        }
        let verified: Vec<_> = self
            .tasks
            .iter()
            .filter(|(_, p)| p.state == TaskState::Verified)
            .map(|(id, _)| id.as_str())
            .collect();
        let eligible: Vec<_> = plan
            .tasks
            .iter()
            .filter(|task| {
                let p = &self.tasks[&task.id];
                matches!(p.state, TaskState::Pending | TaskState::Retrying)
                    && p.attempts < MAX_ATTEMPTS
                    && self.approved(Some(&task.id), &task.approvals)
                    && !self.held_scope_conflict(task)
            })
            .map(|t| t.id.as_str())
            .collect();
        let active: Vec<_> = self.open.keys().map(String::as_str).collect();
        let (parallel, budget) = self.limits(self.mode);
        self.plan.ready(
            &verified,
            &active,
            &eligible,
            parallel.saturating_sub(self.open.len()),
            budget.saturating_sub(self.dispatches),
        )
    }

    /// Reserve work from the next batch. The host must not spawn from this result;
    /// it first needs an acknowledgement of the durable checkpoint commit.
    pub fn reserve(&mut self, task: &str) -> Result<Reservation> {
        let reservation = Reservation {
            attempt: AttemptId {
                run_id: self.context.run_id.clone(),
                task: task.into(),
                number: self.progress(task)?.attempts + 1,
            },
            sequence: self.next_sequence(),
        };
        self.append(EventKind::Reserved(reservation.clone()))?;
        Ok(reservation)
    }

    pub fn apply_trusted(&mut self, action: TrustedAction) -> Result<()> {
        self.append(EventKind::Trusted(action))
    }

    /// Record worker claims without giving them authority to settle a host
    /// attempt, integrate its artifact or satisfy the independent checks.
    /// The adapter must independently authenticate `observed`; do not use
    /// identity claims from the worker payload to construct it.
    pub fn report(&mut self, observed: &WorkerIdentity, report: WorkerReport) -> Result<()> {
        require(
            observed == &report.worker,
            "report sender identity mismatch",
        )?;
        self.append(EventKind::WorkerReported(report))
    }

    fn next_sequence(&self) -> u64 {
        self.events.len() as u64 + 1
    }

    fn append(&mut self, kind: EventKind) -> Result<()> {
        self.record(Event {
            sequence: self.next_sequence(),
            kind,
        })
    }

    fn record(&mut self, event: Event) -> Result<()> {
        require(event.sequence == self.next_sequence(), "out-of-order event")?;
        match &event.kind {
            EventKind::Reserved(reservation) => self.record_reservation(reservation)?,
            EventKind::Trusted(action) => self.record_trusted(action)?,
            EventKind::WorkerReported(report) => self.record_report(report)?,
            EventKind::RecoveryStarted => {
                self.reconcile = self
                    .open
                    .values()
                    .filter(|attempt| attempt.terminal.is_none())
                    .map(|attempt| attempt.reservation.attempt.clone())
                    .collect();
            }
        }
        self.events.push(event);
        Ok(())
    }

    fn record_reservation(&mut self, reservation: &Reservation) -> Result<()> {
        let id = &reservation.attempt;
        let progress = self.progress(&id.task)?;
        require(
            id.run_id == self.context.run_id
                && id.number == progress.attempts + 1
                && reservation.sequence == self.next_sequence(),
            "invalid reservation identity",
        )?;
        require(
            self.ready().contains(&id.task.as_str()),
            "task is not in the next ready batch",
        )?;

        let progress = self.progress_mut(&id.task);
        progress.attempts = id.number;
        progress.state = TaskState::Ready;
        self.dispatches += 1;
        self.open.insert(
            id.task.clone(),
            OpenAttempt {
                reservation: reservation.clone(),
                persisted: false,
                ambiguous: false,
                timed_out: false,
                worker: None,
                terminal: None,
                reported: None,
                integration: None,
                verification_count: 0,
            },
        );
        Ok(())
    }

    fn record_trusted(&mut self, action: &TrustedAction) -> Result<()> {
        match action {
            TrustedAction::Approve {
                task,
                approval,
                actor,
            } => {
                let required = match task {
                    Some(task) => &self.spec(task)?.approvals,
                    None => &self.plan.plan().approvals,
                };
                require(
                    self.state != RunState::Cancelled
                        && nonblank(actor)
                        && required.contains(approval),
                    "invalid approval",
                )?;
                require(
                    self.approvals.insert((task.clone(), approval.clone())),
                    "approval already recorded",
                )
            }
            TrustedAction::ReservationPersisted(reservation) => {
                self.can_dispatch()?;
                let attempt = self.attempt_mut(&reservation.attempt)?;
                require(
                    attempt.reservation == *reservation
                        && !attempt.persisted
                        && attempt.terminal.is_none(),
                    "invalid persistence acknowledgement",
                )?;
                attempt.persisted = true;
                Ok(())
            }
            TrustedAction::Bind { attempt, worker } => {
                let open = self.attempt(attempt)?;
                require(
                    open.persisted && !self.reconcile.contains(attempt),
                    "reservation not persisted or not reconciled",
                )?;
                self.bind(attempt, worker)
            }
            TrustedAction::SpawnAmbiguous(id) => {
                let attempt = self.attempt_mut(id)?;
                require(
                    attempt.persisted
                        && attempt.worker.is_none()
                        && attempt.terminal.is_none()
                        && !attempt.ambiguous,
                    "attempt has no unsettled spawn",
                )?;
                attempt.ambiguous = true;
                Ok(())
            }
            TrustedAction::Timeout(id) => {
                let attempt = self.attempt_mut(id)?;
                require(
                    attempt.persisted && attempt.terminal.is_none() && !attempt.timed_out,
                    "attempt cannot time out",
                )?;
                attempt.timed_out = true;
                Ok(())
            }
            TrustedAction::Terminal {
                attempt,
                observation,
            } => self.record_terminal(attempt, observation),
            TrustedAction::ReconcileActive { attempt, worker } => {
                require(
                    self.reconcile.contains(attempt) || self.attempt(attempt)?.ambiguous,
                    "attempt does not need reconciliation",
                )?;
                match &self.attempt(attempt)?.worker {
                    Some(bound) => require(worker == bound, "worker identity mismatch")?,
                    None => self.bind(attempt, worker)?,
                }
                self.reconcile.remove(attempt);
                Ok(())
            }
            TrustedAction::ReconcileStopped {
                attempt,
                worker,
                outcome,
            } => {
                require(
                    self.reconcile.contains(attempt) || self.attempt(attempt)?.ambiguous,
                    "attempt does not need reconciliation",
                )?;
                self.bind(attempt, worker)?;
                self.record_terminal(
                    attempt,
                    &TerminalObservation::Worker {
                        worker: worker.clone(),
                        outcome: *outcome,
                    },
                )
            }
            TrustedAction::Integrate(integration) => self.record_integration(integration),
            TrustedAction::Verify(verification) => self.record_verification(verification, None),
            TrustedAction::Recheck {
                supersedes,
                reason,
                verification,
            } => {
                require(verification_field(reason), "invalid recheck reason")?;
                self.record_verification(verification, Some(*supersedes))
            }
            TrustedAction::SettleFailure {
                attempt,
                worktree,
                evidence,
            } => {
                require(
                    self.attempt(attempt)?.terminal.is_some() && nonblank(evidence),
                    "terminal and worktree observations required",
                )?;
                require(
                    match worktree {
                        FailedWorktree::Dirty { paths } => bounded_paths(paths),
                        FailedWorktree::BaselineRestored
                        | FailedWorktree::Unchanged
                        | FailedWorktree::Unknown => true,
                    },
                    "dirty worktree requires bounded unique relative paths",
                )?;
                let next = if self.state == RunState::Cancelled {
                    TaskState::Cancelled
                } else {
                    TaskState::Failed
                };
                let task = attempt.task.clone();
                let spec = self.spec(&task)?;
                let writes = spec.writes.clone();
                let reads = spec.reads.clone();
                let dirty = match worktree {
                    FailedWorktree::Dirty { paths } => paths.clone(),
                    _ => Vec::new(),
                };
                self.finish(attempt, next);
                if !worktree.releases_scopes() {
                    self.holds.insert(
                        task,
                        WorktreeHold {
                            outcome: worktree.clone(),
                            writes,
                            reads,
                            dirty,
                        },
                    );
                }
                Ok(())
            }
            TrustedAction::ReleaseWorktreeHold {
                task,
                inspected,
                evidence,
            } => {
                require(
                    self.holds.contains_key(task)
                        && bounded_paths(inspected)
                        && nonblank(evidence)
                        && evidence.len() <= MAX_RELEASE_EVIDENCE_BYTES,
                    "invalid or absent worktree hold release",
                )?;
                self.holds.remove(task);
                Ok(())
            }
            TrustedAction::Retry(task) => {
                require(
                    self.state != RunState::Cancelled
                        && self.progress(task)?.state == TaskState::Failed
                        && self.progress(task)?.attempts < MAX_ATTEMPTS
                        && self.dispatches < self.limits(self.mode).1
                        && !self.holds.contains_key(task),
                    "task cannot retry",
                )?;
                self.progress_mut(task).state = TaskState::Retrying;
                Ok(())
            }
            TrustedAction::Skip { task, evidence } => {
                require(
                    nonblank(evidence)
                        && !self.open.contains_key(task)
                        && matches!(
                            self.progress(task)?.state,
                            TaskState::Pending | TaskState::Failed | TaskState::Retrying
                        ),
                    "task cannot be skipped",
                )?;
                self.progress_mut(task).state = TaskState::Skipped;
                Ok(())
            }
            TrustedAction::ChangeMode(mode) => {
                let (parallel, budget) = self.limits(*mode);
                require(
                    self.state != RunState::Cancelled
                        && self.open.len() <= parallel
                        && self.dispatches <= budget,
                    "mode cannot cover outstanding or consumed resources",
                )?;
                self.mode = *mode;
                Ok(())
            }
            TrustedAction::Pause => {
                require(self.state == RunState::Running, "run cannot be paused")?;
                self.state = RunState::Paused;
                Ok(())
            }
            TrustedAction::Resume => {
                require(self.state == RunState::Paused, "run cannot be resumed")?;
                require(self.reconcile.is_empty(), "reconciliation required")?;
                self.state = RunState::Running;
                Ok(())
            }
            TrustedAction::Cancel => {
                require(self.state != RunState::Cancelled, "run already cancelled")?;
                self.state = RunState::Cancelled;
                for (id, task) in &mut self.tasks {
                    if !self.open.contains_key(id)
                        && matches!(task.state, TaskState::Pending | TaskState::Retrying)
                    {
                        task.state = TaskState::Cancelled;
                    }
                }
                Ok(())
            }
        }
    }

    fn can_dispatch(&self) -> Result<()> {
        require(self.state == RunState::Running, "run is not dispatching")?;
        require(self.reconcile.is_empty(), "reconciliation required")?;
        require(
            !self.open.values().any(|a| {
                a.worker.is_none() && a.terminal.is_none() && (a.ambiguous || a.timed_out)
            }),
            "ambiguous spawn requires reconciliation",
        )
    }

    fn limits(&self, mode: Mode) -> (usize, usize) {
        let (parallel, dispatches) = mode.limits();
        let plan = self.plan.plan();
        (
            parallel.min(plan.max_parallel),
            dispatches.min(plan.max_dispatches),
        )
    }

    fn approved(&self, task: Option<&String>, names: &[String]) -> bool {
        names
            .iter()
            .all(|name| self.approvals.contains(&(task.cloned(), name.clone())))
    }

    /// A retained failure region blocks any candidate that would write into it,
    /// write over a path the failed task only read, or read a path in the frozen
    /// set. See [`WorktreeHold::blocks`].
    fn held_scope_conflict(&self, task: &Task) -> bool {
        self.holds.values().any(|hold| hold.blocks(task))
    }

    fn require_object_format(&self, fingerprint: &ArtifactFingerprint) -> Result<()> {
        require(
            fingerprint.matches_format(self.object_format),
            "fingerprint does not match the run's Git object format",
        )
    }

    fn bind(&mut self, id: &AttemptId, worker: &WorkerIdentity) -> Result<()> {
        let attempt = self.attempt(id)?;
        require(
            attempt.worker.is_none()
                && attempt.terminal.is_none()
                && nonblank(&worker.actor)
                && nonblank(&worker.handle)
                && !self.handles.contains(&worker.handle),
            "invalid or reused worker identity",
        )?;
        self.attempt_mut(id)?.worker = Some(worker.clone());
        self.handles.insert(worker.handle.clone());
        self.progress_mut(&id.task).state = TaskState::Running;
        Ok(())
    }

    fn record_terminal(&mut self, id: &AttemptId, observation: &TerminalObservation) -> Result<()> {
        let attempt = self.attempt_mut(id)?;
        let matches_worker = match observation {
            TerminalObservation::NoWorker => attempt.worker.is_none(),
            TerminalObservation::Worker { worker, .. } => attempt.worker.as_ref() == Some(worker),
        };
        require(
            attempt.terminal.is_none() && matches_worker,
            "invalid terminal observation for attempt",
        )?;
        attempt.terminal = Some(observation.clone());
        self.reconcile.remove(id);
        Ok(())
    }

    fn record_report(&mut self, report: &WorkerReport) -> Result<()> {
        require(
            self.state != RunState::Cancelled && !self.reconcile.contains(&report.attempt),
            "run is cancelled or attempt requires reconciliation",
        )?;
        let attempt = self.attempt_mut(&report.attempt)?;
        require(
            attempt.worker.as_ref() == Some(&report.worker)
                && attempt.reported.is_none()
                && valid_artifact_ref(&report.artifact)
                && (attempt.terminal.is_none() || completed(attempt)),
            "invalid worker report for attempt",
        )?;
        attempt.reported = Some(report.artifact.clone());
        self.progress_mut(&report.attempt.task).state = TaskState::Reported;
        Ok(())
    }

    fn record_integration(&mut self, integration: &Integration) -> Result<()> {
        let id = &integration.attempt;
        self.require_object_format(&integration.artifact)?;
        let attempt = self.attempt(id)?;
        require(
            self.state != RunState::Cancelled
                && completed(attempt)
                && attempt.integration.is_none()
                && attempt.reported.as_ref() == Some(&integration.candidate)
                && attempt
                    .worker
                    .as_ref()
                    .is_some_and(|w| w.actor != integration.integrator)
                && [&integration.integrator, &integration.evidence]
                    .into_iter()
                    .all(|item| nonblank(item)),
            "integration requires a completed worker and matching candidate",
        )?;
        self.attempt_mut(id)?.integration = Some(integration.clone());
        self.progress_mut(&id.task).state = TaskState::Integrated;
        Ok(())
    }

    fn record_verification(
        &mut self,
        verification: &Verification,
        supersedes: Option<u64>,
    ) -> Result<()> {
        let id = &verification.attempt;
        self.require_object_format(&verification.review.artifact)?;
        for check in &verification.checks {
            self.require_object_format(&check.artifact)?;
        }
        let spec = self.spec(&id.task)?;
        let attempt = self.attempt(id)?;
        require(
            attempt.verification_count < MAX_VERIFICATIONS_PER_ATTEMPT,
            "verification observation limit reached for attempt",
        )?;
        let integration = attempt
            .integration
            .as_ref()
            .ok_or(LifecycleError("artifact has not been integrated"))?;
        let author = &attempt
            .worker
            .as_ref()
            .ok_or(LifecycleError("artifact has no attested author"))?
            .actor;
        let artifact = &integration.artifact;
        let review = &verification.review;
        let reviewer_role = if spec.role == Role::Oracle {
            Role::Oracle
        } else {
            Role::Sentinel
        };
        require(
            self.state != RunState::Cancelled
                && &review.attempt == id
                && &review.artifact == artifact
                && &review.reviewer != author
                && review.reviewer != integration.integrator
                && review.role == reviewer_role
                && verification_field(&review.reviewer)
                && verification_field(&review.evidence),
            "invalid independent review",
        )?;
        require(
            verification.checks.len() == spec.checks.len(),
            "expected exactly one observation for each required check",
        )?;
        let mut checks = BTreeSet::new();
        for check in &verification.checks {
            require(
                &check.attempt == id
                    && &check.artifact == artifact
                    && &check.runner != author
                    && verification_field(&check.runner)
                    && verification_field(&check.evidence)
                    && spec.checks.contains(&check.name)
                    && checks.insert(&check.name),
                "invalid acceptance check observation",
            )?;
        }
        let key = (id.task.clone(), artifact.clone());
        require(
            self.last_negative.get(&key).copied() == supersedes,
            "recheck must explicitly supersede the latest negative observation",
        )?;
        if let Some(sequence) = supersedes {
            let previous = self
                .events
                .iter()
                .find(|event| event.sequence == sequence)
                .and_then(|event| match &event.kind {
                    EventKind::Trusted(TrustedAction::Verify(previous))
                    | EventKind::Trusted(TrustedAction::Recheck {
                        verification: previous,
                        ..
                    }) => Some(previous),
                    _ => None,
                })
                .ok_or(LifecycleError("missing prior verification observation"))?;
            require(
                fresh_evidence(previous, verification),
                "recheck of a negative gate requires fresh evidence",
            )?;
        }
        if review.outcome == ReviewOutcome::Accepted
            && verification
                .checks
                .iter()
                .all(|c| c.outcome == CheckOutcome::Passed)
        {
            self.last_negative.remove(&key);
            self.finish(id, TaskState::Verified);
        } else {
            self.last_negative.insert(key, self.next_sequence());
            self.attempt_mut(id)?.verification_count += 1;
        }
        Ok(())
    }

    fn finish(&mut self, id: &AttemptId, state: TaskState) {
        self.open.remove(&id.task);
        self.progress_mut(&id.task).state = state;
    }

    fn spec(&self, id: &str) -> Result<&Task> {
        self.plan
            .plan()
            .tasks
            .iter()
            .find(|t| t.id == id)
            .ok_or(LifecycleError("unknown task"))
    }

    fn progress(&self, id: &str) -> Result<&Progress> {
        self.tasks.get(id).ok_or(LifecycleError("unknown task"))
    }

    fn progress_mut(&mut self, id: &str) -> &mut Progress {
        self.tasks.get_mut(id).expect("validated task identity")
    }

    fn attempt(&self, id: &AttemptId) -> Result<&OpenAttempt> {
        self.open
            .get(&id.task)
            .filter(|a| a.reservation.attempt == *id)
            .ok_or(LifecycleError("unknown or closed attempt"))
    }

    fn attempt_mut(&mut self, id: &AttemptId) -> Result<&mut OpenAttempt> {
        self.open
            .get_mut(&id.task)
            .filter(|a| a.reservation.attempt == *id)
            .ok_or(LifecycleError("unknown or closed attempt"))
    }
}

fn completed(attempt: &OpenAttempt) -> bool {
    matches!(
        attempt.terminal,
        Some(TerminalObservation::Worker {
            outcome: WorkerExit::Completed,
            ..
        })
    )
}

fn nonblank(text: &str) -> bool {
    !text.trim().is_empty()
}

fn verification_field(value: &str) -> bool {
    value.len() <= MAX_VERIFICATION_FIELD_BYTES && nonblank(value)
}

/// Settlement and release evidence paths are bounded because they are recorded
/// in the checkpoint and are only a sample of an inspection result, never a
/// complete diff. `evidence_path` applies the evidence grammar, not the
/// declared-plan grammar, so a legal on-disk name is never refused.
fn bounded_paths(paths: &[String]) -> bool {
    !paths.is_empty()
        && paths.len() <= MAX_SETTLEMENT_PATHS
        && paths
            .iter()
            .all(|path| path.len() <= MAX_SETTLEMENT_PATH_BYTES && evidence_path(path))
        && paths.iter().map(String::len).sum::<usize>() <= MAX_SETTLEMENT_PATH_BYTES_TOTAL
        && paths.iter().collect::<BTreeSet<_>>().len() == paths.len()
}

fn fresh_evidence(previous: &Verification, current: &Verification) -> bool {
    (previous.review.outcome != ReviewOutcome::Rejected
        || previous.review.evidence != current.review.evidence)
        && previous
            .checks
            .iter()
            .filter(|check| check.outcome != CheckOutcome::Passed)
            .all(|check| {
                current
                    .checks
                    .iter()
                    .any(|new| new.name == check.name && new.evidence != check.evidence)
            })
}

fn valid_artifact_ref(value: &str) -> bool {
    (1..=512).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_graphic())
}

fn require(condition: bool, message: &'static str) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(LifecycleError(message))
    }
}
