//! Durable run transactions.

use std::{fmt, io};

use crate::{
    lifecycle::{
        BudgetApproval, BudgetRecord, Checkpoint, Event, EventKind, LifecycleError,
        MAX_BUDGET_APPROVALS, MAX_BUDGET_RECORDS_PER_ATTEMPT, MAX_RELEASE_PATH_LIST_BYTES,
        MAX_SETTLEMENT_PATH_LIST_BYTES, ObjectFormat, Reservation, RouteBinding, RoutingActivation,
        RoutingEvent, Run, RunContext, RunState, TerminalObservation, TrustedAction, Verification,
        WorkerIdentity, WorkerReport,
    },
    plan::ValidatedPlan,
    store::{CheckpointStore, StoreError},
};

pub type Revision = u64;

#[derive(Debug)]
pub struct Committed<T> {
    pub revision: Revision,
    pub value: T,
}

#[derive(Debug)]
pub struct Snapshot {
    revision: Revision,
    run: Run,
}

impl Snapshot {
    /// Revision of the persisted journal, excluding any projected recovery fence.
    pub fn revision(&self) -> Revision {
        self.revision
    }

    pub fn run(&self) -> &Run {
        &self.run
    }

    pub fn events(&self) -> &[crate::lifecycle::Event] {
        &self.run.events()[..self.revision as usize]
    }
}

#[derive(Debug)]
#[non_exhaustive]
pub enum RuntimeError {
    Store(StoreError),
    Lifecycle(LifecycleError),
    FieldTooLarge,
    ReservedAction,
    /// The call needs dispatch, attestation or reporting authority this
    /// journal-only session does not hold.
    JournalOnly,
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(err) => err.fmt(f),
            Self::Lifecycle(err) => err.fmt(f),
            Self::FieldTooLarge => {
                f.write_str("run identity or observation exceeds the field limit")
            }
            Self::ReservedAction => f.write_str("persistence acknowledgements are internal"),
            Self::JournalOnly => f.write_str("journal_only_session"),
        }
    }
}

impl std::error::Error for RuntimeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(err) => Some(err),
            Self::Lifecycle(err) => Some(err),
            Self::FieldTooLarge | Self::ReservedAction | Self::JournalOnly => None,
        }
    }
}

impl From<StoreError> for RuntimeError {
    fn from(err: StoreError) -> Self {
        Self::Store(err)
    }
}

impl From<LifecycleError> for RuntimeError {
    fn from(err: LifecycleError) -> Self {
        Self::Lifecycle(err)
    }
}

type Result<T> = std::result::Result<T, RuntimeError>;

/// Ledger controls an authorized caller can request without supplying evidence.
pub enum ControlIntent {
    Pause,
    Resume,
    Cancel,
    Retry(String),
}

/// Private host or check-runner observation. Deserialized values and worker
/// claims must not be promoted into this type by a transport.
pub struct Attestation(pub(crate) TrustedAction);

impl Attestation {
    /// Wrap an observation that the trusted driver has independently
    /// authenticated. The driver is the only component allowed to call this:
    /// transports, MCP handlers and worker payloads must never reach it.
    /// [`Runtime::attest`] still rejects reserved persistence actions.
    pub fn from_trusted_driver(action: TrustedAction) -> Self {
        Self(action)
    }
}

/// A worker claim paired with the adapter's independently authenticated sender.
pub struct AuthenticatedReport {
    pub(crate) observed: WorkerIdentity,
    pub(crate) report: WorkerReport,
}

impl AuthenticatedReport {
    /// Pair a worker report with the sender identity the host adapter observed.
    /// Use the adapter's observation, never the identity the worker claims.
    pub fn new(observed: WorkerIdentity, report: WorkerReport) -> Self {
        Self { observed, report }
    }
}

/// One run session. This is not the host driver lock: only one driver per run
/// may supervise external effects. This layer neither calls nor authenticates
/// a host, and `context` is supplied by the trusted caller after binding it.
/// Before using reservations for host effects, the driver must ensure its
/// identities and evidence references fit the runtime's 512-byte field cap.
pub struct Runtime {
    store: CheckpointStore,
    context: RunContext,
    object_format: ObjectFormat,
    acknowledged: Option<Checkpoint>,
    session: Session,
}

/// What a session may do. Only a live session may supervise host effects; a
/// journal-only session may append budget facts and nothing else.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Session {
    Live,
    JournalOnly,
}

impl Runtime {
    /// The directory must already be privately and durably provisioned as
    /// required by [`CheckpointStore`]. `object_format` is attested from the
    /// selected checkout and is mandatory for the run's lifetime.
    pub fn create(
        store: CheckpointStore,
        plan: ValidatedPlan,
        context: RunContext,
        object_format: ObjectFormat,
    ) -> Result<Self> {
        bounded(&[&context.run_id])?;
        let run = Run::new(plan, context.clone(), object_format)?;
        let checkpoint = run.checkpoint();
        check_capacity(&checkpoint, &run)?;
        store.create(&checkpoint)?;
        Ok(Self::open(store, context, object_format))
    }

    /// Open a fresh session; it has no authority inherited from a prior session.
    /// `object_format` must match the checkout the caller revalidated.
    pub fn open(store: CheckpointStore, context: RunContext, object_format: ObjectFormat) -> Self {
        Self {
            store,
            context,
            object_format,
            acknowledged: None,
            session: Session::Live,
        }
    }

    /// Open a session that may append budget facts to the journal and nothing
    /// else. This is the session a Pro CLI uses to approve or record budget
    /// while another driver supervises the run.
    ///
    /// The session holds no authority of its own: [`Runtime::reserve`],
    /// [`Runtime::attest`], [`Runtime::report`] and [`Runtime::control`] are
    /// refused with `journal_only_session`, so it can never dispatch, attest a
    /// trusted observation or report for a worker. [`Runtime::snapshot`] and the
    /// budget writes stay available, and the snapshot reports the revision that
    /// is actually persisted: no recovery fence is projected on this path.
    ///
    /// Because that snapshot is fence-free, its `ready()` and `unreconciled()`
    /// describe the journal as written, not the liveness of whoever is driving
    /// the run. They must never be used to decide dispatch: only the live
    /// driver's fenced snapshot carries that authority.
    ///
    /// This is safe beside a live driver even though both write the same
    /// journal. Every write, here and there, is a compare-and-set on the
    /// persisted revision, so a budget record can only be appended to the state
    /// it read and can never overwrite a fact it did not see. A journal-only
    /// write appends no `RecoveryStarted` fence, so it does not revoke the live
    /// driver's dispatch authority; the live driver keeps supervising, and if
    /// this session's write moved the revision underneath it, it receives the
    /// ordinary [`StoreError::Conflict`] and re-replays. The fence stays the
    /// live driver's alone, and no recorded event is lost either way.
    pub fn open_journal_only(
        store: CheckpointStore,
        context: RunContext,
        object_format: ObjectFormat,
    ) -> Self {
        Self {
            store,
            context,
            object_format,
            acknowledged: None,
            session: Session::JournalOnly,
        }
    }

    pub fn snapshot(&self) -> Result<Snapshot> {
        self.replay(self.store.read()?)
    }

    /// Atomically charge dispatch and acknowledge persistence. Do not submit
    /// host work if this returns an error, including uncertain publication.
    pub fn reserve(&mut self, expected: Revision, task: &str) -> Result<Committed<Reservation>> {
        self.require_live()?;
        self.update(expected, |run| {
            let reservation = run.reserve(task)?;
            run.apply_trusted(TrustedAction::ReservationPersisted(reservation.clone()))?;
            Ok(reservation)
        })
    }

    /// Opt this run into checkpoint version 4 routing and freeze one compiled
    /// policy digest. Live-only: activation is a durable decision, not a
    /// journal-only budget write.
    pub fn activate_routing(
        &mut self,
        expected: Revision,
        activation: RoutingActivation,
    ) -> Result<Committed<()>> {
        self.require_live()?;
        self.update(expected, move |run| {
            run.activate_routing(activation)?;
            Ok(())
        })
    }

    /// Reserve under the active routing policy. The reservation, its route
    /// marker and the persistence acknowledgement publish in one checkpoint
    /// transaction, so an observer never sees a routed reservation without its
    /// route.
    pub fn reserve_routed(
        &mut self,
        expected: Revision,
        task: &str,
        binding: RouteBinding,
    ) -> Result<Committed<Reservation>> {
        self.require_live()?;
        self.update(expected, move |run| {
            let reservation = run.reserve_routed(task, binding)?;
            run.apply_trusted(TrustedAction::ReservationPersisted(reservation.clone()))?;
            Ok(reservation)
        })
    }

    /// Publish a ledger-only control at the expected revision. The caller must
    /// authorize the request; this method does not dispatch or stop workers.
    pub fn control(&mut self, expected: Revision, intent: ControlIntent) -> Result<Committed<()>> {
        self.require_live()?;
        let action = match intent {
            ControlIntent::Pause => TrustedAction::Pause,
            ControlIntent::Resume => TrustedAction::Resume,
            ControlIntent::Cancel => TrustedAction::Cancel,
            ControlIntent::Retry(task) => TrustedAction::Retry(task),
        };
        self.update(expected, |run| {
            check_action(&action)?;
            Ok(run.apply_trusted(action)?)
        })
    }

    pub fn attest(
        &mut self,
        expected: Revision,
        observation: Attestation,
    ) -> Result<Committed<()>> {
        self.require_live()?;
        self.update(expected, |run| {
            let action = observation.0;
            if matches!(action, TrustedAction::ReservationPersisted(_)) {
                return Err(RuntimeError::ReservedAction);
            }
            check_action(&action)?;
            Ok(run.apply_trusted(action)?)
        })
    }

    /// Persist a worker claim without promoting it to trusted evidence.
    pub fn report(
        &mut self,
        expected: Revision,
        input: AuthenticatedReport,
    ) -> Result<Committed<()>> {
        self.require_live()?;
        self.update(expected, |run| {
            check_worker(&input.report.worker)?;
            Ok(run.report(&input.observed, input.report)?)
        })
    }

    /// Freeze or repeat the run ceiling for one open attempt. The write commits
    /// only when it leaves the additive budget reserve intact, exactly as
    /// [`Runtime::report`] does: a freeze that cannot afford the record and
    /// approval credits of the attempts it covers is refused with
    /// [`StoreError::TooLarge`] and leaves the checkpoint unchanged.
    pub fn approve_budget(
        &mut self,
        expected: Revision,
        approval: BudgetApproval,
    ) -> Result<Committed<()>> {
        self.update(expected, |run| Ok(run.approve_budget(approval)?))
    }

    /// Record one attempt's cumulative spend. Like [`Runtime::approve_budget`],
    /// it is an additive write, so the record credit the runtime reserved for it
    /// is the only capacity it may consume.
    pub fn record_budget(
        &mut self,
        expected: Revision,
        record: BudgetRecord,
    ) -> Result<Committed<()>> {
        self.update(expected, |run| Ok(run.record_budget(record)?))
    }

    fn replay(&self, checkpoint: Checkpoint) -> Result<Snapshot> {
        bounded(&[&self.context.run_id])?;
        let mut run = Run::replay(checkpoint.clone(), self.context.clone(), self.object_format)?;
        let revision = revision(&run);
        for event in run.events() {
            if let EventKind::Trusted(action) = &event.kind {
                check_action(action)?;
            }
        }
        // A replayed journal must fit the hard limit; the control reserve is
        // enforced when new records are admitted.
        hard_capacity(&checkpoint, &run)?;
        match self.session {
            // A live session that is not publishing the checkpoint it just
            // re-read fences every attempt the journal left open: that fence is
            // what revokes the authority of a crashed session.
            Session::Live => {
                if self.acknowledged.as_ref() != Some(&checkpoint) {
                    run.start_recovery()?;
                }
            }
            // A journal-only session appends budget facts only, so it projects
            // no fence and never persists one. Faking liveness through
            // `acknowledged` would be the other way to suppress the fence, but
            // that field records a live session's own publication and a
            // journal-only session must not hold it; branching on the mode keeps
            // the refusal explicit instead of granting dispatch authority.
            Session::JournalOnly => {}
        }
        Ok(Snapshot { revision, run })
    }

    fn require_live(&self) -> Result<()> {
        match self.session {
            Session::Live => Ok(()),
            Session::JournalOnly => Err(RuntimeError::JournalOnly),
        }
    }

    fn update<T>(
        &mut self,
        expected: Revision,
        apply: impl FnOnce(&mut Run) -> Result<T>,
    ) -> Result<Committed<T>> {
        let mut rejected = None;
        let published = self.store.update(|checkpoint: &mut Checkpoint| {
            let candidate = (|| {
                let Snapshot {
                    revision: current,
                    mut run,
                } = self.replay(checkpoint.clone())?;
                if current != expected {
                    return Err(StoreError::Conflict.into());
                }
                let occupied = run.occupied_slots();
                let first = run.events().len();
                let value = apply(&mut run)?;
                let next = run.checkpoint();
                let floor = if run.occupied_slots() > occupied {
                    // Admitting work must leave the control and budget reserves.
                    Floor::Check
                } else {
                    run.events()[first..]
                        .iter()
                        .fold(Floor::Hard, |floor, event| {
                            floor.max(write_floor(&event.kind))
                        })
                };
                match floor {
                    Floor::Check => check_capacity(&next, &run)?,
                    Floor::Additive => additive_capacity(&next, &run)?,
                    Floor::Hard => hard_capacity(&next, &run)?,
                };
                let committed = Committed {
                    revision: revision(&run),
                    value,
                };
                *checkpoint = next.clone();
                Ok((committed, next))
            })();
            candidate.map_err(|err| {
                rejected = Some(err);
                StoreError::Conflict
            })
        });
        self.finish_update(published, rejected)
    }

    fn finish_update<T>(
        &mut self,
        published: std::result::Result<(Committed<T>, Checkpoint), StoreError>,
        rejected: Option<RuntimeError>,
    ) -> Result<Committed<T>> {
        match published {
            Ok((outcome, checkpoint)) => {
                // Only a live session records the checkpoint it published. The
                // marker means "this live session's last write is on disk", and
                // a journal-only session never earns it.
                if self.session == Session::Live {
                    self.acknowledged = Some(checkpoint);
                }
                Ok(outcome)
            }
            Err(err @ StoreError::DurabilityUncertain(_)) => {
                self.acknowledged = None;
                Err(err.into())
            }
            Err(err) => Err(rejected.unwrap_or_else(|| err.into())),
        }
    }
}

fn revision(run: &Run) -> Revision {
    run.events().last().map_or(0, |event| event.sequence)
}

const FIELD_BYTES: usize = 512;
const JSON_FIELD_BYTES: usize = FIELD_BYTES * 6 + 2;
// Envelope, sequence and delimiters per event or nested observation.
const FIXED_BYTES: usize = 512;
const RECOVERY_BYTES: usize = 64;
// Pause, resume, cancel, mode change, approval and skip/retry stay writable
// even when every reserved slot is occupied; the control plane must never
// starve behind an exhausted data budget.
const CONTROL_BYTES: usize = 4 * (FIXED_BYTES + JSON_FIELD_BYTES);
// The store serializes the same Checkpoint as compact JSON.
const CHECKPOINT_BYTES: usize = 1024 * 1024;
// Measured maxima for one `BudgetRecorded` event: a maximal legal record is a
// 64-byte ASCII task id, a 31-byte currency, three `u64::MAX` figures and
// 95-byte escaped actor and evidence fields, so the event encodes to under
// 1_664 JSON bytes. Rounded up to the next 64. Reserve one credit per remaining
// record so writing a record can never consume capacity another record needs.
const MAX_BUDGET_RECORD_BYTES: usize = 1_664;
// The same measurement for one `BudgetApproved` event, which repeats the frozen
// ceiling, the estimate and the approval identity: it encodes to under 1_792
// JSON bytes, rounded up to the next 64. Reserve one credit for every open
// attempt that has no approval yet while the global approval bound is open.
const MAX_BUDGET_APPROVAL_BYTES: usize = 1_792;
// Measured maximum for one `ReconcileActive`: it repeats the attempt identity
// and a full worker identity. The run identifier is bounded at 512 raw bytes,
// a task identifier at 64 ASCII bytes and each worker field at 512 raw bytes;
// a control byte escapes to six JSON bytes, so the event encodes to 9_436 JSON
// bytes. `ReconcileActive` is a `Hard` write because it closes a recovery
// fence, so it is not paid out of a record credit: this is the reserve that
// keeps it writable at the additive floor.
//
// The fixed part of a `ReconcileActive` payload that no stored attempt entry
// carries: the envelope and the full worker identity the reconciliation must
// repeat, plus the recovery fence the crash writes beside it. The maximal
// event measures 9_436 JSON bytes and the stored entry for the same attempt
// (its `Reserved` event) measures 3_270, so the payload difference is 6_166.
// The reserve must also cover the `RecoveryStarted` event that the same write
// persists, which `RECOVERY_BYTES` bounds at 64, so the difference is 6_230
// and rounds up to 6_272. Measured: a 6_208 reserve, the payload difference
// rounded on its own, leaves the additive headroom at -9 bytes after a
// reconciliation that was driven to a zero floor, so the fence bytes are not
// optional.
const MAX_RECONCILE_OVERHEAD: usize = 6_272;

fn bounded(fields: &[&str]) -> Result<()> {
    if fields.iter().any(|field| field.len() > FIELD_BYTES) {
        Err(RuntimeError::FieldTooLarge)
    } else {
        Ok(())
    }
}

fn check_worker(worker: &WorkerIdentity) -> Result<()> {
    bounded(&[&worker.actor, &worker.handle])
}

fn check_action(action: &TrustedAction) -> Result<()> {
    match action {
        TrustedAction::Bind { worker, .. }
        | TrustedAction::ReconcileActive { worker, .. }
        | TrustedAction::ReconcileStopped { worker, .. }
        | TrustedAction::Terminal {
            observation: TerminalObservation::Worker { worker, .. },
            ..
        } => check_worker(worker),
        TrustedAction::Integrate(item) => bounded(&[&item.integrator, &item.evidence]),
        TrustedAction::Verify(item) => check_verification(item),
        TrustedAction::Recheck {
            reason,
            verification,
            ..
        } => {
            bounded(&[reason])?;
            check_verification(verification)
        }
        TrustedAction::SettleFailure { evidence, .. } => bounded(&[evidence]),
        TrustedAction::ReleaseWorktreeHold { evidence, .. } => bounded(&[evidence]),
        _ => Ok(()),
    }
}

fn check_verification(item: &Verification) -> Result<()> {
    bounded(&[&item.review.reviewer, &item.review.evidence])?;
    for check in &item.checks {
        bounded(&[&check.runner, &check.evidence])?;
    }
    Ok(())
}

fn check_capacity(checkpoint: &Checkpoint, run: &Run) -> Result<usize> {
    additive_capacity(checkpoint, run)?
        .checked_sub(CONTROL_BYTES)
        .ok_or_else(|| StoreError::TooLarge.into())
}

/// The headroom an ordinary ledger write must leave: the hard limit less the
/// budget and reconciliation reserves, so neither a recorded figure nor an
/// approval can spend capacity that a legal record or a pending reconciliation
/// still needs.
fn additive_capacity(checkpoint: &Checkpoint, run: &Run) -> Result<usize> {
    let room = hard_capacity(checkpoint, run)?
        .checked_sub(budget_reserve(run))
        .ok_or(StoreError::TooLarge)?;
    room.checked_sub(reconcile_reserve(run)?)
        .ok_or_else(|| StoreError::TooLarge.into())
}

/// Capacity held back for the budget journal of every open attempt.
///
/// Nothing can be recorded before the first approval freezes a ceiling, so a
/// run without one reserves nothing. After a freeze, every open attempt keeps a
/// credit for each record it may still write, and an attempt with no approval
/// keeps a credit for the approval itself while the run has approvals left.
/// This is what makes a legal budget write reachable at every later state: the
/// credits are part of the hard limit, so they survive any other write.
fn budget_reserve(run: &Run) -> usize {
    if !run.budget_frozen() {
        return 0;
    }
    let approvals_left = run.budget_approval_count() < MAX_BUDGET_APPROVALS;
    let mut reserve = 0usize;
    for attempt in run.open_attempts() {
        let (records, approved) = run.budget_credits(&attempt.reservation.attempt);
        let remaining = MAX_BUDGET_RECORDS_PER_ATTEMPT.saturating_sub(records);
        reserve =
            reserve.saturating_add(usize::from(remaining).saturating_mul(MAX_BUDGET_RECORD_BYTES));
        if !approved && approvals_left {
            reserve = reserve.saturating_add(MAX_BUDGET_APPROVAL_BYTES);
        }
    }
    reserve
}

/// The serialized size of the attempt entry as the checkpoint stores it: the
/// `Reserved` event that records the reservation, measured with the checkpoint
/// serializer.
fn attempt_entry_size(reservation: &Reservation) -> Result<usize> {
    json_size(&Event {
        sequence: reservation.sequence,
        kind: EventKind::Reserved(reservation.clone()),
    })
}

/// Capacity held back for clearing a pending reconciliation.
///
/// A session that replays a journal leaving an attempt open projects a recovery
/// fence for it, and an unconfirmed spawn marks it ambiguous; both are cleared
/// by `ReconcileActive`. That write is `Hard` and closes nothing, so it releases
/// no credit of its own: without this reserve it would be paid out of a budget
/// record credit and the next financed record would be refused.
///
/// The reserve covers every open attempt a crash could require reconciling, not
/// only one that is already fenced or ambiguous. A bound but un-fenced attempt
/// is exactly the case a crash turns into a pending reconciliation: leaving it
/// out lets ordinary writes spend the bytes the recovery needs, and then both
/// the reconciliation and the record behind it are unaffordable. The credit is
/// spent by the `ReconcileActive` that clears it and is charged again when a
/// later crash projects a new fence or a second spawn is ambiguous, so the
/// count matches the writes the journal still owes.
///
/// Each attempt is measured rather than charged a flat payload: its stored
/// entry plus `MAX_RECONCILE_OVERHEAD` covers a `ReconcileActive` for that
/// attempt, so a run of many short ids does not over-book itself into
/// permanent refusal.
fn reconcile_reserve(run: &Run) -> Result<usize> {
    let mut reserve = 0usize;
    for attempt in run
        .open_attempts()
        .filter(|attempt| !attempt.terminal && !attempt.reconciled)
    {
        let credit =
            attempt_entry_size(attempt.reservation)?.saturating_add(MAX_RECONCILE_OVERHEAD);
        reserve = reserve.saturating_add(credit);
    }
    Ok(reserve)
}

/// The checkpoint budget a write must leave behind. Every class also satisfies
/// the looser ones, so a write is committed against the strictest class it
/// contains.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Floor {
    /// Recovery, reconciliation and budget-closing writes: the checkpoint must
    /// merely fit.
    Hard,
    /// Ordinary ledger writes: the additive budget reserve must stay intact.
    Additive,
    /// Admission: the additive reserve and the control reserve stay intact.
    Check,
}

/// Capacity class of one appended event.
///
/// Admission is decided by the post-write slot count, not here: a write that
/// grows `occupied_slots` must leave both reserves. A recovery event is one the
/// capacity model books inside `hard_capacity` so it stays writable at the
/// floor; everything else is additive. The budget writers are additive, so no
/// caller can record spend past the reserve the model keeps for it.
/// `ReconcileActive` is hard rather than self-financing, so its own reserve is
/// subtracted in `additive_capacity` instead.
fn write_floor(kind: &EventKind) -> Floor {
    match kind {
        EventKind::Reserved(_) => Floor::Check,
        EventKind::Trusted(action) => match action {
            TrustedAction::Terminal { .. }
            | TrustedAction::SettleFailure { .. }
            | TrustedAction::ReleaseWorktreeHold { .. }
            | TrustedAction::ReconcileActive { .. }
            | TrustedAction::ReconcileStopped { .. }
            | TrustedAction::Cancel => Floor::Hard,
            _ => Floor::Additive,
        },
        EventKind::WorkerReported(_)
        | EventKind::BudgetApproved(_)
        | EventKind::BudgetRecorded(_) => Floor::Additive,
        // The activation settles run-wide routing state and is written before
        // any dispatch, so it must remain writable at the recovery floor. A
        // routed marker never stands alone: its `Reserved` event is `Check` and
        // already dominates the pair.
        EventKind::Routing(event) => match event {
            RoutingEvent::Activated(_) => Floor::Hard,
            RoutingEvent::Reserved(_) => Floor::Additive,
        },
        // The recovery fence is booked by `hard_capacity`'s recovery credit and
        // is appended only while a session is opened or replayed.
        EventKind::RecoveryStarted => Floor::Hard,
    }
}

/// The hard checkpoint limit. Control records may consume the control reserve;
/// every other write must leave that reserve intact.
fn hard_capacity(checkpoint: &Checkpoint, run: &Run) -> Result<usize> {
    let mut remaining = CHECKPOINT_BYTES;
    if run.occupied_slots() > 0 && run.run_state() != RunState::Cancelled {
        debit(&mut remaining, RECOVERY_BYTES)?;
    }
    let mut fence_needed = false;
    for attempt in run.open_attempts() {
        let id_bytes = json_size(&attempt.reservation.attempt)?;
        let base = FIXED_BYTES + id_bytes;
        let worker_event = base + 2 * JSON_FIELD_BYTES;
        // These credits are released only when the corresponding record is
        // present. ReconcileStopped consumes an unbound and a terminal credit.
        if !attempt.terminal {
            fence_needed |= !run.unreconciled().contains(&attempt.reservation.attempt);
            // Terminal observation and the recovery reconciliation of this
            // attempt both carry a full worker identity. A bound attempt can
            // still need `ReconcileActive` after a crash, so this credit does
            // not depend on `bound`.
            debit(&mut remaining, worker_event)?;
            debit(&mut remaining, worker_event)?;
            if !attempt.bound {
                debit(&mut remaining, worker_event)?;
                if !attempt.ambiguous {
                    debit(&mut remaining, base)?;
                }
            }
            if !attempt.timed_out {
                debit(&mut remaining, base)?;
            }
        }
        // Failure settlement remains possible even if completion evidence
        // does not arrive or fails its checks. A `Dirty` settlement carries a
        // bounded path list whose worst-case encoded size is reserved here, so
        // the settlement stays writable at the contractual minimum slack.
        debit(
            &mut remaining,
            base + JSON_FIELD_BYTES + MAX_SETTLEMENT_PATH_LIST_BYTES,
        )?;
        // A `Dirty` settlement leaves a hold, and every hold must be releasable
        // at any later time, including after capacity is filled. Reserve the
        // bounded release payload for that possible hold alongside the
        // settlement credit.
        debit(
            &mut remaining,
            FIXED_BYTES
                + json_size(attempt.reservation.attempt.task.as_str())?
                + JSON_FIELD_BYTES
                + MAX_RELEASE_PATH_LIST_BYTES,
        )?;
        if !attempt.reported {
            debit(&mut remaining, worker_event + FIELD_BYTES * 2 + 2)?;
        }
        if !attempt.integrated {
            debit(
                &mut remaining,
                base + 2 * JSON_FIELD_BYTES + 66 + FIELD_BYTES * 2 + 2,
            )?;
        }
        // Each check and the review repeat both the attempt and artifact.
        let observation = base + 2 * JSON_FIELD_BYTES + 66;
        let mut verification = base + observation + JSON_FIELD_BYTES; // includes a recheck reason
        for name in attempt.checks {
            verification += observation + json_size(name)?;
        }
        for _ in 0..attempt.verifications_remaining {
            debit(&mut remaining, verification)?;
        }
    }
    // Every active hold can be released at any time, carrying the same bounded
    // inspected path list as a settlement. Release is not a settlement credit,
    // so it is reserved separately or a hold would be unclearable at the floor.
    for task in run.held_tasks() {
        debit(
            &mut remaining,
            FIXED_BYTES + json_size(task)? + JSON_FIELD_BYTES + MAX_RELEASE_PATH_LIST_BYTES,
        )?;
    }
    if fence_needed {
        debit(&mut remaining, RECOVERY_BYTES)?;
    }
    debit(&mut remaining, json_size(checkpoint)?)?;
    Ok(remaining)
}

fn debit(remaining: &mut usize, bytes: usize) -> Result<()> {
    *remaining = remaining.checked_sub(bytes).ok_or(StoreError::TooLarge)?;
    Ok(())
}

fn json_size(value: &(impl serde::Serialize + ?Sized)) -> Result<usize> {
    struct Counter(usize);

    impl io::Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 = self
                .0
                .checked_add(bytes.len())
                .ok_or(io::ErrorKind::FileTooLarge)?;
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let mut counter = Counter(0);
    serde_json::to_writer(&mut counter, value).map_err(|_| StoreError::Encode)?;
    Ok(counter.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        lifecycle::{
            ArtifactFingerprint, AttemptId, BudgetCeiling, BudgetEstimate, BudgetStatus,
            BudgetTotals, CheckObservation, CheckOutcome, Event, FailedWorktree, Integration,
            MAX_SETTLEMENT_PATHS, ObjectFormat, ROUTING_CHECKPOINT_VERSION, ReviewObservation,
            ReviewOutcome, RouteIntent, TaskState, Usage, WorkerExit,
        },
        plan::Role,
    };

    fn fixture() -> (tempfile::TempDir, Runtime) {
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::{fs::Permissions, os::unix::fs::PermissionsExt};
            builder.permissions(Permissions::from_mode(0o700));
        }
        let directory = builder.tempdir().unwrap();
        let store = CheckpointStore::new(directory.path()).unwrap();
        let context = RunContext {
            run_id: "run".into(),
            backend: "backend".into(),
            worktree: "worktree".into(),
        };
        let plan = ValidatedPlan::parse(
            r#"{
              "mode":"Standard","max_parallel":2,"max_dispatches":2,
              "tasks":[
                {"id":"a","role":"FORGE","archangel":"MICHAEL","goal":"a","depends_on":[],
                 "reads":[],"writes":["a"],"checks":["tests"],"skills":[]},
                {"id":"b","role":"FORGE","archangel":"MICHAEL","goal":"b","depends_on":[],
                 "reads":[],"writes":["b"],"checks":["tests"],"skills":[],"approvals":["start"]}
              ]
            }"#,
        )
        .unwrap();
        let runtime = Runtime::create(store, plan, context, ObjectFormat::Sha1).unwrap();
        (directory, runtime)
    }

    fn reopen(directory: &tempfile::TempDir, runtime: &Runtime) -> Runtime {
        Runtime::open(
            CheckpointStore::new(directory.path()).unwrap(),
            runtime.context.clone(),
            runtime.object_format,
        )
    }

    fn journal_only(directory: &tempfile::TempDir, runtime: &Runtime) -> Runtime {
        Runtime::open_journal_only(
            CheckpointStore::new(directory.path()).unwrap(),
            runtime.context.clone(),
            runtime.object_format,
        )
    }

    fn checkpoint_bytes(directory: &tempfile::TempDir) -> Vec<u8> {
        std::fs::read(directory.path().join("checkpoint.json")).unwrap()
    }

    fn recovery_events(run: &Run) -> usize {
        run.events()
            .iter()
            .filter(|event| event.kind == EventKind::RecoveryStarted)
            .count()
    }

    fn assert_journal_only(result: Result<()>, directory: &tempfile::TempDir, before: &[u8]) {
        let err = result.unwrap_err();
        assert!(matches!(err, RuntimeError::JournalOnly));
        assert_eq!(err.to_string(), "journal_only_session");
        assert_eq!(
            checkpoint_bytes(directory),
            before,
            "a refused call must not touch the checkpoint"
        );
    }

    fn worker(label: char) -> WorkerIdentity {
        let max_escaped = "\u{1}".repeat(FIELD_BYTES - 1);
        WorkerIdentity {
            actor: format!("{label}{max_escaped}"),
            handle: format!("{max_escaped}{label}"),
        }
    }

    fn fill_available_capacity(live: &mut Runtime, revision: Revision) -> Revision {
        let approval = |actor| TrustedAction::Approve {
            task: Some("b".into()),
            approval: "start".into(),
            actor,
        };
        let mut trial = live.snapshot().unwrap().run;
        trial.apply_trusted(approval("x".into())).unwrap();
        let spare = check_capacity(&trial.checkpoint(), &trial).unwrap();
        live.attest(revision, Attestation(approval("x".repeat(spare + 1))))
            .unwrap()
            .revision
    }

    /// A trusted control record may spend the control reserve. This consumes it
    /// down to roughly 256 bytes, a state the runtime permits but does not
    /// budget future non-control work for.
    fn exhaust_control_reserve(live: &mut Runtime, revision: Revision) -> Revision {
        let skip = |evidence| TrustedAction::Skip {
            task: "b".into(),
            evidence,
        };
        let mut trial = live.snapshot().unwrap().run;
        trial.apply_trusted(skip("x".into())).unwrap();
        let spare = hard_capacity(&trial.checkpoint(), &trial).unwrap();
        live.attest(
            revision,
            Attestation(skip("x".repeat(spare.saturating_sub(256) + 1))),
        )
        .unwrap()
        .revision
    }

    /// Drives the single `a` attempt through bind, terminal, report, integrate
    /// and two negative verifications, so only its settlement credit remains.
    fn spend_attempt_credits(live: &mut Runtime) -> (AttemptId, WorkerIdentity, Revision) {
        let a = live.reserve(0, "a").unwrap();
        let worker = worker('a');
        let attempt = a.value.attempt.clone();
        let bound = live
            .attest(
                a.revision,
                Attestation(TrustedAction::Bind {
                    attempt: attempt.clone(),
                    worker: worker.clone(),
                }),
            )
            .unwrap()
            .revision;
        let terminal = live
            .attest(
                bound,
                Attestation(TrustedAction::Terminal {
                    attempt: attempt.clone(),
                    observation: TerminalObservation::Worker {
                        worker: worker.clone(),
                        outcome: WorkerExit::Completed,
                    },
                }),
            )
            .unwrap()
            .revision;
        let reported = live
            .report(
                terminal,
                AuthenticatedReport {
                    observed: worker.clone(),
                    report: WorkerReport {
                        attempt: attempt.clone(),
                        worker: worker.clone(),
                        artifact: "candidate".into(),
                        usage: Usage::Unknown,
                    },
                },
            )
            .unwrap()
            .revision;
        let artifact = ArtifactFingerprint::parse(&"a".repeat(40)).unwrap();
        let integrated = live
            .attest(
                reported,
                Attestation(TrustedAction::Integrate(Integration {
                    attempt: attempt.clone(),
                    candidate: "candidate".into(),
                    artifact: artifact.clone(),
                    integrator: "integrator".into(),
                    evidence: "scope-inspection".into(),
                })),
            )
            .unwrap()
            .revision;
        let observation = |evidence: &str| Verification {
            attempt: attempt.clone(),
            checks: vec![CheckObservation {
                attempt: attempt.clone(),
                artifact: artifact.clone(),
                name: "tests".into(),
                runner: "check-runner".into(),
                outcome: CheckOutcome::Failed,
                evidence: evidence.into(),
            }],
            review: ReviewObservation {
                attempt: attempt.clone(),
                artifact: artifact.clone(),
                reviewer: "reviewer".into(),
                role: Role::Sentinel,
                outcome: ReviewOutcome::Rejected,
                evidence: evidence.into(),
            },
        };
        let negative = live
            .attest(
                integrated,
                Attestation(TrustedAction::Verify(observation("first"))),
            )
            .unwrap()
            .revision;
        let exhausted_credits = live
            .attest(
                negative,
                Attestation(TrustedAction::Recheck {
                    supersedes: negative,
                    reason: "second negative".into(),
                    verification: observation("second"),
                }),
            )
            .unwrap()
            .revision;
        (attempt, worker, exhausted_credits)
    }

    /// Thirty-two unique 64-byte paths made entirely of `"` and `\`: the
    /// largest accepted list (both the 32-entry and 2048-byte bounds are
    /// reached), with every byte doubling when JSON-escaped.
    fn maximal_paths() -> Vec<String> {
        let paths: Vec<String> = (0..MAX_SETTLEMENT_PATHS)
            .map(|index| {
                let mut path = format!("{index:02}");
                let mut backslash = true;
                while path.len() < 64 {
                    path.push(if backslash { '\\' } else { '"' });
                    backslash = !backslash;
                }
                path
            })
            .collect();
        assert_eq!(paths.iter().map(String::len).sum::<usize>(), 2048);
        paths
    }

    fn run_context() -> RunContext {
        RunContext {
            run_id: "run".into(),
            backend: "backend".into(),
            worktree: "worktree".into(),
        }
    }

    fn plan_of(parallel: usize, dispatches: usize, tasks: &[(&str, bool)]) -> ValidatedPlan {
        let tasks: Vec<String> = tasks
            .iter()
            .map(|(id, gated)| {
                let approvals = if *gated { r#","approvals":["start"]"# } else { "" };
                format!(
                    r#"{{"id":"{id}","role":"FORGE","archangel":"MICHAEL","goal":"g","depends_on":[],"reads":[],"writes":["w-{id}"],"checks":["c"],"skills":[]{approvals}}}"#
                )
            })
            .collect();
        ValidatedPlan::parse(&format!(
            r#"{{"mode":"Orchestra","run_id":"run","max_parallel":{parallel},"max_dispatches":{dispatches},"tasks":[{}]}}"#,
            tasks.join(",")
        ))
        .unwrap()
    }

    fn runtime_with(
        parallel: usize,
        dispatches: usize,
        tasks: &[(&str, bool)],
    ) -> (tempfile::TempDir, Runtime) {
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::{fs::Permissions, os::unix::fs::PermissionsExt};
            builder.permissions(Permissions::from_mode(0o700));
        }
        let directory = builder.tempdir().unwrap();
        let store = CheckpointStore::new(directory.path()).unwrap();
        let runtime = Runtime::create(
            store,
            plan_of(parallel, dispatches, tasks),
            run_context(),
            ObjectFormat::Sha1,
        )
        .unwrap();
        (directory, runtime)
    }

    /// A run whose task id is at its 64-byte bound plus a gated `b` for control
    /// approvals, so a size-maximal record fits the legal bounds. `run_id` is
    /// the run identity stored in every attempt id.
    fn identity_fixture(run_id: &str) -> (tempfile::TempDir, Runtime) {
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::{fs::Permissions, os::unix::fs::PermissionsExt};
            builder.permissions(Permissions::from_mode(0o700));
        }
        let directory = builder.tempdir().unwrap();
        let store = CheckpointStore::new(directory.path()).unwrap();
        let task = "t".repeat(64);
        let plan = ValidatedPlan::parse(&format!(
            r#"{{"mode":"Standard","run_id":{},"max_parallel":1,"max_dispatches":2,
              "tasks":[
                {{"id":"{task}","role":"FORGE","archangel":"MICHAEL","goal":"g","depends_on":[],
                 "reads":[],"writes":["w"],"checks":["c"],"skills":[]}},
                {{"id":"b","role":"FORGE","archangel":"MICHAEL","goal":"g","depends_on":[],
                 "reads":[],"writes":["b"],"checks":["c"],"skills":[],"approvals":["start"]}}
              ]}}"#,
            serde_json::to_string(run_id).unwrap(),
        ))
        .unwrap();
        let context = RunContext {
            run_id: run_id.into(),
            backend: "backend".into(),
            worktree: "worktree".into(),
        };
        let runtime = Runtime::create(store, plan, context, ObjectFormat::Sha1).unwrap();
        (directory, runtime)
    }

    /// A budget field at its bound: 95 bytes, each a control character that JSON
    /// escapes to six bytes, so the encoded event is as large as the bound allows.
    fn maximal_field() -> String {
        "\u{1}".repeat(95)
    }

    /// A currency at its bound: 31 bytes, each escaping to six.
    fn maximal_currency() -> String {
        "\u{2}".repeat(31)
    }

    fn budget_ceiling(
        currency: &str,
        cost: u64,
        input: u64,
        output: u64,
        unknown: u32,
    ) -> BudgetCeiling {
        BudgetCeiling {
            currency: currency.into(),
            cost_micros: cost,
            input_tokens: input,
            output_tokens: output,
            unknown_attempts: unknown,
        }
    }

    fn budget_estimate(cost: u64, input: u64, output: u64) -> BudgetEstimate {
        BudgetEstimate {
            cost_micros: cost,
            input_tokens: input,
            output_tokens: output,
        }
    }

    fn budget_approval(
        attempt: &str,
        ceiling: BudgetCeiling,
        estimate: BudgetEstimate,
    ) -> BudgetApproval {
        BudgetApproval {
            ceiling,
            attempt: attempt.into(),
            estimate,
            actor: "operator".into(),
            evidence: "budget-grant".into(),
        }
    }

    fn maximal_approval(attempt: &str, ceiling: BudgetCeiling) -> BudgetApproval {
        BudgetApproval {
            ceiling,
            attempt: attempt.into(),
            estimate: budget_estimate(u64::MAX, u64::MAX, u64::MAX),
            actor: maximal_field(),
            evidence: maximal_field(),
        }
    }

    fn maximal_record(attempt: &str, currency: &str) -> BudgetRecord {
        BudgetRecord {
            attempt: attempt.into(),
            currency: currency.into(),
            cost_micros: Some(u64::MAX),
            input_tokens: Some(u64::MAX),
            output_tokens: Some(u64::MAX),
            actor: maximal_field(),
            evidence: maximal_field(),
        }
    }

    fn zero_record(attempt: &str, currency: &str) -> BudgetRecord {
        BudgetRecord {
            attempt: attempt.into(),
            currency: currency.into(),
            cost_micros: Some(0),
            input_tokens: Some(0),
            output_tokens: Some(0),
            actor: maximal_field(),
            evidence: maximal_field(),
        }
    }

    /// Spend the admission headroom with one task approval on a gated task. The
    /// post-write state keeps the control reserve minus one byte, so no further
    /// attempt is admissible while additive writes still fit.
    fn fill_check_floor(live: &mut Runtime, revision: Revision, task: &str) -> Revision {
        let approval = |actor| TrustedAction::Approve {
            task: Some(task.into()),
            approval: "start".into(),
            actor,
        };
        let mut trial = live.snapshot().unwrap().run;
        trial.apply_trusted(approval("x".into())).unwrap();
        let spare = check_capacity(&trial.checkpoint(), &trial).unwrap();
        live.attest(revision, Attestation(approval("x".repeat(spare + 1))))
            .unwrap()
            .revision
    }

    /// Spend the rest of the additive headroom down to one byte, leaving only
    /// the budget reserve and the recovery credits the capacity model books.
    fn fill_additive_floor(live: &mut Runtime, revision: Revision, task: &str) -> Revision {
        let approval = |actor| TrustedAction::Approve {
            task: Some(task.into()),
            approval: "start".into(),
            actor,
        };
        let mut trial = live.snapshot().unwrap().run;
        trial.apply_trusted(approval("x".into())).unwrap();
        let spare = additive_capacity(&trial.checkpoint(), &trial).unwrap();
        live.attest(revision, Attestation(approval("x".repeat(spare.max(1)))))
            .unwrap()
            .revision
    }

    /// Spend the additive headroom down to exactly zero, leaving only the
    /// budget and reconciliation reserves.
    fn fill_additive_to_zero(live: &mut Runtime, revision: Revision, task: &str) -> Revision {
        let approval = |actor| TrustedAction::Approve {
            task: Some(task.into()),
            approval: "start".into(),
            actor,
        };
        let mut trial = live.snapshot().unwrap().run;
        trial.apply_trusted(approval("x".into())).unwrap();
        let spare = additive_capacity(&trial.checkpoint(), &trial).unwrap();
        // The trial actor was one byte; a longer actor adds one byte per
        // character, so this spends exactly `spare`.
        live.attest(revision, Attestation(approval("x".repeat(spare + 1))))
            .unwrap()
            .revision
    }

    fn named_tasks(count: usize) -> Vec<String> {
        (0..count).map(|index| format!("t{index}")).collect()
    }

    #[test]
    fn new_session_refences_attempts_reconciled_by_a_previous_session() {
        let (dir, mut live) = fixture();
        let rv = live
            .attest(
                0,
                Attestation(TrustedAction::Approve {
                    task: Some("b".into()),
                    approval: "start".into(),
                    actor: "operator".into(),
                }),
            )
            .unwrap()
            .revision;
        let a = live.reserve(rv, "a").unwrap();
        let b = live.reserve(a.revision, "b").unwrap();
        let mut recovery = reopen(&dir, &live);
        let action = TrustedAction::ReconcileActive {
            attempt: a.value.attempt.clone(),
            worker: worker('a'),
        };
        let changed = recovery.attest(b.revision, Attestation(action)).unwrap();
        let snapshot = recovery.snapshot().unwrap();
        assert_eq!(changed.revision, b.revision + 2); // fence and reconciliation
        assert_eq!(snapshot.events().len(), changed.revision as usize);
        assert_eq!(
            snapshot.run().unreconciled(),
            &[b.value.attempt.clone()].into()
        );
        let fresh = reopen(&dir, &recovery).snapshot().unwrap();
        assert_eq!(fresh.revision(), changed.revision);
        assert_eq!(fresh.events().len(), changed.revision as usize);
        assert_eq!(
            fresh.run().unreconciled(),
            &[a.value.attempt, b.value.attempt].into()
        );

        // A stale read/operation is not authority to write or clear recovery.
        assert!(matches!(
            live.reserve(changed.revision, "a"),
            Err(RuntimeError::Lifecycle(_))
        ));
    }

    #[test]
    fn uncertain_store_result_discards_live_authority_even_if_old_checkpoint_is_visible() {
        let (_dir, mut live) = fixture();
        let a = live.reserve(0, "a").unwrap();

        // Model re-reading the previously acknowledged checkpoint after an
        // uncertain publication. The store's own tests inject the sync fault.
        let result = live.finish_update::<()>(
            Err(StoreError::DurabilityUncertain(io::Error::other(
                "sync fault",
            ))),
            None,
        );
        assert!(matches!(
            result,
            Err(RuntimeError::Store(StoreError::DurabilityUncertain(_)))
        ));
        let snapshot = live.snapshot().unwrap();
        assert_eq!(snapshot.revision(), a.revision);
        assert_eq!(snapshot.run().unreconciled(), &[a.value.attempt].into());
    }

    #[test]
    fn failure_settlement_stays_writable_when_a_second_reservation_cannot_fit() {
        let (dir, mut live) = fixture();
        let a = live.reserve(0, "a").unwrap();
        let filled = fill_available_capacity(&mut live, a.revision);
        assert!(matches!(
            live.reserve(filled, "b"),
            Err(RuntimeError::Store(StoreError::TooLarge))
        ));
        assert_eq!(live.snapshot().unwrap().revision(), filled);
        assert!(live.snapshot().unwrap().run().unreconciled().is_empty());

        let mut fresh = reopen(&dir, &live);
        let terminal = fresh
            .attest(
                filled,
                Attestation(TrustedAction::ReconcileStopped {
                    attempt: a.value.attempt.clone(),
                    worker: worker('a'),
                    outcome: WorkerExit::Stopped,
                }),
            )
            .unwrap();
        let settled = fresh
            .attest(
                terminal.revision,
                Attestation(TrustedAction::SettleFailure {
                    attempt: a.value.attempt,
                    worktree: FailedWorktree::Unchanged,
                    evidence: "\u{1}".repeat(FIELD_BYTES),
                }),
            )
            .unwrap();
        let snapshot = fresh.snapshot().unwrap();
        assert_eq!(snapshot.revision(), settled.revision);
        assert_eq!(snapshot.run().state("a").unwrap(), TaskState::Failed);
        assert_eq!(snapshot.run().occupied_slots(), 0);
        assert_eq!(snapshot.run().ready(), vec!["b"]);
    }

    #[test]
    fn a_full_orchestra_batch_still_reserves_within_the_checkpoint_budget() {
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::{fs::Permissions, os::unix::fs::PermissionsExt};
            builder.permissions(Permissions::from_mode(0o700));
        }
        let directory = builder.tempdir().unwrap();
        let store = CheckpointStore::new(directory.path()).unwrap();
        let tasks: Vec<String> = (0..10)
            .map(|index| {
                format!(
                    r#"{{"id":"t{index}","role":"FORGE","archangel":"MICHAEL","goal":"g","depends_on":[],"reads":[],"writes":["w{index}"],"checks":["c"],"skills":[]}}"#
                )
            })
            .collect();
        let plan = ValidatedPlan::parse(&format!(
            r#"{{"mode":"Orchestra","max_parallel":10,"max_dispatches":10,"tasks":[{}]}}"#,
            tasks.join(",")
        ))
        .unwrap();
        let context = RunContext {
            run_id: "run".into(),
            backend: "backend".into(),
            worktree: "worktree".into(),
        };
        let mut live = Runtime::create(store, plan, context, ObjectFormat::Sha1).unwrap();
        let mut revision = 0;
        for index in 0..10 {
            revision = live
                .reserve(revision, &format!("t{index}"))
                .unwrap()
                .revision;
        }
        assert_eq!(live.snapshot().unwrap().run().occupied_slots(), 10);
    }

    #[test]
    fn maximal_dirty_settlement_stays_writable_after_the_control_reserve_is_spent() {
        let (_directory, mut live) = fixture();
        let (attempt, _worker, credits) = spend_attempt_credits(&mut live);
        // The attempt is terminal, reported, integrated and out of verification
        // attempts, so only the settlement credit is left to absorb the payload.
        let filled = fill_available_capacity(&mut live, credits);
        let exhausted = exhaust_control_reserve(&mut live, filled);

        let settled = live
            .attest(
                exhausted,
                Attestation(TrustedAction::SettleFailure {
                    attempt,
                    worktree: FailedWorktree::Dirty {
                        paths: maximal_paths(),
                    },
                    evidence: "\u{1}".repeat(FIELD_BYTES),
                }),
            )
            .unwrap();
        let snapshot = live.snapshot().unwrap();
        assert_eq!(snapshot.revision(), settled.revision);
        assert_eq!(snapshot.run().state("a").unwrap(), TaskState::Failed);
        assert!(matches!(
            snapshot.run().worktree_hold("a"),
            Some(FailedWorktree::Dirty { .. })
        ));
        assert_eq!(snapshot.run().occupied_slots(), 0);
    }

    #[test]
    fn maximal_release_fits_after_a_settlement_at_the_floor() {
        let (_directory, mut live) = fixture();
        let (attempt, _worker, credits) = spend_attempt_credits(&mut live);
        let filled = fill_available_capacity(&mut live, credits);
        let exhausted = exhaust_control_reserve(&mut live, filled);
        let settled = live
            .attest(
                exhausted,
                Attestation(TrustedAction::SettleFailure {
                    attempt,
                    worktree: FailedWorktree::Dirty {
                        paths: maximal_paths(),
                    },
                    evidence: "\u{1}".repeat(FIELD_BYTES),
                }),
            )
            .unwrap();
        assert!(
            live.snapshot().unwrap().run().worktree_hold("a").is_some(),
            "settlement must leave a hold to release"
        );

        // The release carries the largest inspected list the ledger accepts,
        // made entirely of `"` and `\`, so every list byte doubles when JSON
        // escaped, plus a control-heavy evidence field.
        let released = live
            .attest(
                settled.revision,
                Attestation(TrustedAction::ReleaseWorktreeHold {
                    task: "a".into(),
                    inspected: maximal_paths(),
                    evidence: "\u{1}".repeat(FIELD_BYTES),
                }),
            )
            .unwrap();
        let snapshot = live.snapshot().unwrap();
        assert_eq!(snapshot.revision(), released.revision);
        assert_eq!(snapshot.run().worktree_hold("a"), None);
    }

    #[test]
    fn recovery_reconciliation_and_control_events_fit_at_full_capacity() {
        let (dir, mut live) = fixture();
        let reserved = live.reserve(0, "a").unwrap();
        let attempt = reserved.value.attempt.clone();
        let worker = worker('a');
        let bound = live
            .attest(
                reserved.revision,
                Attestation::from_trusted_driver(TrustedAction::Bind {
                    attempt: attempt.clone(),
                    worker: worker.clone(),
                }),
            )
            .unwrap()
            .revision;
        let filled = fill_available_capacity(&mut live, bound);

        // The control plane stays writable while every reserved slot is used.
        let paused = live.control(filled, ControlIntent::Pause).unwrap().revision;
        let resumed = live
            .control(paused, ControlIntent::Resume)
            .unwrap()
            .revision;

        // A new session fences the bound attempt at full capacity; clearing the
        // fence must still fit through `ReconcileActive`.
        let mut fresh = reopen(&dir, &live);
        let snapshot = fresh.snapshot().unwrap();
        assert_eq!(snapshot.revision(), resumed);
        assert_eq!(snapshot.run().unreconciled(), &[attempt.clone()].into());
        let reconciled = fresh
            .attest(
                resumed,
                Attestation::from_trusted_driver(TrustedAction::ReconcileActive {
                    attempt: attempt.clone(),
                    worker: worker.clone(),
                }),
            )
            .unwrap();
        let snapshot = fresh.snapshot().unwrap();
        assert_eq!(snapshot.revision(), reconciled.revision);
        assert!(snapshot.run().unreconciled().is_empty());

        // Dispatches were still refused for lack of data budget, so the run
        // cannot silently grow past its reservation.
        assert!(matches!(
            fresh.reserve(reconciled.revision, "b"),
            Err(RuntimeError::Store(StoreError::TooLarge))
        ));
    }

    #[test]
    fn negative_verification_and_max_sized_recheck_fit_for_reserved_work() {
        let (_dir, mut live) = fixture();
        let reserved = live.reserve(0, "a").unwrap();
        let filled = fill_available_capacity(&mut live, reserved.revision);
        let attempt = reserved.value.attempt;
        let worker = worker('a');
        let apply = |live: &mut Runtime, revision, action| {
            live.attest(revision, Attestation(action)).unwrap().revision
        };
        let bound = apply(
            &mut live,
            filled,
            TrustedAction::Bind {
                attempt: attempt.clone(),
                worker: worker.clone(),
            },
        );
        let candidate = "\\".repeat(FIELD_BYTES);
        let reported = live
            .report(
                bound,
                AuthenticatedReport {
                    observed: worker.clone(),
                    report: WorkerReport {
                        attempt: attempt.clone(),
                        worker: worker.clone(),
                        artifact: candidate.clone(),
                        usage: Usage::Reported { tokens: u64::MAX },
                    },
                },
            )
            .unwrap()
            .revision;
        let terminal = apply(
            &mut live,
            reported,
            TrustedAction::Terminal {
                attempt: attempt.clone(),
                observation: TerminalObservation::Worker {
                    worker,
                    outcome: WorkerExit::Completed,
                },
            },
        );
        // The fixture binds SHA-1; the capacity model sizes the larger 64-char
        // form, so a 40-char digest stays within the credit.
        let artifact = ArtifactFingerprint::parse(&"a".repeat(40)).unwrap();
        let blob = "\u{1}".repeat(FIELD_BYTES);
        let integrated = apply(
            &mut live,
            terminal,
            TrustedAction::Integrate(Integration {
                attempt: attempt.clone(),
                candidate,
                artifact: artifact.clone(),
                integrator: blob.clone(),
                evidence: blob.clone(),
            }),
        );
        let mut verification = Verification {
            attempt: attempt.clone(),
            review: ReviewObservation {
                attempt: attempt.clone(),
                artifact: artifact.clone(),
                reviewer: "\u{4}".repeat(FIELD_BYTES),
                role: Role::Sentinel,
                outcome: ReviewOutcome::Accepted,
                evidence: blob.clone(),
            },
            checks: vec![CheckObservation {
                attempt,
                artifact,
                name: "tests".into(),
                runner: blob.clone(),
                outcome: CheckOutcome::Failed,
                evidence: blob.clone(),
            }],
        };
        let negative = apply(
            &mut live,
            integrated,
            TrustedAction::Verify(verification.clone()),
        );
        assert_eq!(
            live.snapshot().unwrap().run().state("a").unwrap(),
            TaskState::Integrated
        );
        verification.checks[0].outcome = CheckOutcome::Passed;
        verification.checks[0].evidence = "\u{2}".repeat(FIELD_BYTES);
        let rechecked = apply(
            &mut live,
            negative,
            TrustedAction::Recheck {
                supersedes: negative,
                reason: blob,
                verification,
            },
        );
        let final_state = live.snapshot().unwrap();
        assert_eq!(final_state.revision(), rechecked);
        assert_eq!(final_state.run().state("a").unwrap(), TaskState::Verified);
        assert_eq!(final_state.run().occupied_slots(), 0);
    }

    #[test]
    fn maximal_budget_events_fit_their_reserves() {
        // The measured maxima the two constants are rounded up from: a 64-byte
        // ASCII task id, a 31-byte currency, three `u64::MAX` figures and
        // 95-byte escaped actor and evidence fields.
        let task = "t".repeat(64);
        let currency = maximal_currency();
        let record = Event {
            sequence: u64::MAX,
            kind: EventKind::BudgetRecorded(maximal_record(&task, &currency)),
        };
        let approval = Event {
            sequence: u64::MAX,
            kind: EventKind::BudgetApproved(maximal_approval(
                &task,
                budget_ceiling(&currency, u64::MAX, u64::MAX, u64::MAX, u32::MAX),
            )),
        };
        let record = json_size(&record).unwrap();
        let approval = json_size(&approval).unwrap();
        assert!(
            record <= MAX_BUDGET_RECORD_BYTES,
            "record event is {record} bytes"
        );
        assert!(
            approval <= MAX_BUDGET_APPROVAL_BYTES,
            "approval event is {approval} bytes"
        );
        assert_eq!(record.next_multiple_of(64), MAX_BUDGET_RECORD_BYTES);
        assert_eq!(approval.next_multiple_of(64), MAX_BUDGET_APPROVAL_BYTES);
    }

    #[test]
    fn maximal_record_and_approval_commit_after_the_control_reserve_is_spent() {
        let (directory, mut live) = runtime_with(
            2,
            4,
            &[("a", false), ("b", false), ("c", true), ("d", true)],
        );
        let a = live.reserve(0, "a").unwrap().revision;
        let b = live.reserve(a, "b").unwrap().revision;
        let ceiling = budget_ceiling("USD", u64::MAX, u64::MAX, u64::MAX, u32::MAX);
        let frozen = live
            .approve_budget(
                b,
                budget_approval("a", ceiling.clone(), budget_estimate(0, 0, 0)),
            )
            .unwrap()
            .revision;

        // Spend the control reserve, then everything that is not a budget
        // credit, so both remaining writes must be paid for by the freeze.
        let filled = fill_check_floor(&mut live, frozen, "c");
        let at_floor = fill_additive_floor(&mut live, filled, "d");
        let snapshot = live.snapshot().unwrap();
        let admission = check_capacity(&snapshot.run().checkpoint(), snapshot.run());
        assert!(
            match admission {
                Ok(room) => room <= 1,
                Err(_) => true,
            },
            "the admission reserve is spent"
        );
        let spare = additive_capacity(&snapshot.run().checkpoint(), snapshot.run()).unwrap();
        assert!(spare <= 64, "only budget credits remain, found {spare}");

        let recorded = live
            .record_budget(at_floor, maximal_record("a", "USD"))
            .unwrap()
            .revision;
        let approved = live
            .approve_budget(recorded, maximal_approval("b", ceiling.clone()))
            .unwrap()
            .revision;

        let expected = BudgetStatus {
            ceiling: Some(ceiling),
            recorded: BudgetTotals {
                cost_micros: u64::MAX,
                input_tokens: u64::MAX,
                output_tokens: u64::MAX,
            },
            estimated: BudgetTotals {
                cost_micros: u64::MAX,
                input_tokens: u64::MAX,
                output_tokens: u64::MAX,
            },
            unknown_attempts: 0,
        };
        let status = live.snapshot().unwrap().run().budget_status();
        assert_eq!(status, expected);

        // Nothing was lost in the journal: a reopened session replays the same
        // revision and the same budget state.
        let reopened = reopen(&directory, &live).snapshot().unwrap();
        assert_eq!(reopened.revision(), approved);
        assert_eq!(reopened.run().budget_status(), status);
    }

    #[test]
    fn reconciliation_is_paid_by_its_own_reserve_and_keeps_the_record_credit() {
        // The measured maximum is a maximal run identifier, a maximal task
        // identifier and two maximal worker fields, every byte a control
        // character that escapes to six JSON bytes.
        let measured = Event {
            sequence: u64::MAX,
            kind: EventKind::Trusted(TrustedAction::ReconcileActive {
                attempt: AttemptId {
                    run_id: "\u{1}".repeat(FIELD_BYTES),
                    task: "t".repeat(64),
                    number: u8::MAX,
                },
                worker: WorkerIdentity {
                    handle: "\u{1}".repeat(FIELD_BYTES),
                    actor: "\u{1}".repeat(FIELD_BYTES),
                },
            }),
        };
        let measured = json_size(&measured).unwrap();
        assert_eq!(measured, 9_436, "reconcile payload is {measured} bytes");

        // The reservation an attempt stores is what the reserve measures; the
        // overhead must make up the rest of the maximal reconciliation.
        let maximal = Reservation {
            attempt: AttemptId {
                run_id: "\u{1}".repeat(FIELD_BYTES),
                task: "t".repeat(64),
                number: u8::MAX,
            },
            sequence: u64::MAX,
        };
        let entry = attempt_entry_size(&maximal).unwrap();
        assert_eq!(entry, 3_270, "stored attempt entry is {entry} bytes");
        assert!(
            entry + MAX_RECONCILE_OVERHEAD >= measured,
            "{entry} + {MAX_RECONCILE_OVERHEAD} must cover {measured}"
        );

        // The maximal entry is not the binding case. The smallest reachable
        // entry against the largest reconciliation that attempt can ever
        // present is: a one-byte task id in the fixture's three-byte run,
        // attempt one, while the event carries a maximal sequence and two
        // maximal worker fields. Measured: the 98-byte entry plus the 6_272-byte
        // overhead is 6_370 against a 6_302-byte event, a 68-byte surplus, which
        // is the tightest coverage the reserve has to provide.
        let minimal = Reservation {
            attempt: AttemptId {
                run_id: "run".into(),
                task: "a".into(),
                number: 1,
            },
            sequence: 1,
        };
        let entry = attempt_entry_size(&minimal).unwrap();
        assert_eq!(entry, 98, "smallest stored attempt entry is {entry} bytes");
        let minimal_reconciliation = Event {
            sequence: u64::MAX,
            kind: EventKind::Trusted(TrustedAction::ReconcileActive {
                attempt: minimal.attempt.clone(),
                worker: WorkerIdentity {
                    handle: "\u{1}".repeat(FIELD_BYTES),
                    actor: "\u{1}".repeat(FIELD_BYTES),
                },
            }),
        };
        let reconciliation = json_size(&minimal_reconciliation).unwrap();
        assert_eq!(
            reconciliation, 6_302,
            "maximal reconciliation for the smallest entry is {reconciliation} bytes"
        );
        assert_eq!(
            entry + MAX_RECONCILE_OVERHEAD,
            6_370,
            "reserve for the smallest entry"
        );
        assert!(
            entry + MAX_RECONCILE_OVERHEAD >= reconciliation,
            "{entry} + {MAX_RECONCILE_OVERHEAD} must cover {reconciliation}"
        );
        assert_eq!(
            entry + MAX_RECONCILE_OVERHEAD - reconciliation,
            68,
            "measured surplus for the binding minimal entry"
        );

        let (dir, mut live) = fixture();
        let ceiling = budget_ceiling("USD", u64::MAX, u64::MAX, u64::MAX, u32::MAX);
        let a = live.reserve(0, "a").unwrap();
        let frozen = live
            .approve_budget(
                a.revision,
                budget_approval("a", ceiling, budget_estimate(0, 0, 0)),
            )
            .unwrap()
            .revision;

        // A new session fences the open attempt. The fence is projected before
        // any write of the session, so the reconciliation reserve is booked
        // first, then the remaining additive headroom is spent to exactly zero.
        let mut fresh = reopen(&dir, &live);
        let snapshot = fresh.snapshot().unwrap();
        assert_eq!(snapshot.revision(), frozen);
        assert_eq!(
            snapshot.run().unreconciled(),
            &[a.value.attempt.clone()].into()
        );
        assert_eq!(reconcile_reserve(snapshot.run()).unwrap(), 6_370);
        let filled = fill_additive_to_zero(&mut fresh, frozen, "b");
        let snapshot = fresh.snapshot().unwrap();
        assert_eq!(
            additive_capacity(&snapshot.run().checkpoint(), snapshot.run()).unwrap(),
            0,
            "the additive headroom is exactly spent"
        );

        // `ReconcileActive` is `Hard`, so the fence clears without any additive
        // headroom, and clearing it releases the reserve it was paid from.
        let reconciled = fresh
            .attest(
                filled,
                Attestation(TrustedAction::ReconcileActive {
                    attempt: a.value.attempt.clone(),
                    worker: worker('a'),
                }),
            )
            .unwrap();
        let snapshot = fresh.snapshot().unwrap();
        assert!(snapshot.run().unreconciled().is_empty());
        assert_eq!(reconcile_reserve(snapshot.run()).unwrap(), 0);
        assert!(
            additive_capacity(&snapshot.run().checkpoint(), snapshot.run()).unwrap() > 0,
            "the reconciliation reserve was released"
        );

        // The record credit was never consumed, so a maximal record still
        // commits at the same floor.
        let recorded = fresh
            .record_budget(reconciled.revision, maximal_record("a", "USD"))
            .unwrap()
            .revision;
        let status = fresh.snapshot().unwrap().run().budget_status();
        assert_eq!(
            status.recorded,
            BudgetTotals {
                cost_micros: u64::MAX,
                input_tokens: u64::MAX,
                output_tokens: u64::MAX,
            }
        );
        assert_eq!(recorded, reconciled.revision + 1);
    }

    /// The V5 pre-crash probe: a bound attempt is exactly the one a crash turns
    /// into a pending reconciliation, so its credit must be held before the
    /// crash. With the correct reserve, driving additive capacity to zero cannot
    /// spend the bytes the recovery needs, and the record the budget credit
    /// holds stays writable afterwards.
    #[test]
    fn a_bound_attempt_keeps_its_reconciliation_credit_across_a_crash() {
        let (directory, mut live) = identity_fixture("run");
        let task = "t".repeat(64);
        let currency = maximal_currency();
        let ceiling = budget_ceiling(&currency, u64::MAX, u64::MAX, u64::MAX, u32::MAX);
        let a = live.reserve(0, &task).unwrap();
        let attempt = a.value.attempt.clone();
        let bound = live
            .attest(
                a.revision,
                Attestation(TrustedAction::Bind {
                    attempt: attempt.clone(),
                    worker: worker('a'),
                }),
            )
            .unwrap()
            .revision;
        let frozen = live
            .approve_budget(
                bound,
                budget_approval(&task, ceiling, budget_estimate(0, 0, 0)),
            )
            .unwrap()
            .revision;

        // Pre-crash the attempt is bound and no fence is pending, but the credit
        // for the reconciliation a crash would require is already held: the
        // stored entry plus the 6_272-byte overhead.
        let entry = attempt_entry_size(&a.value).unwrap();
        assert_eq!(entry, 161, "stored entry is {entry} bytes");
        let snapshot = live.snapshot().unwrap();
        assert!(snapshot.run().unreconciled().is_empty());
        assert_eq!(
            reconcile_reserve(snapshot.run()).unwrap(),
            entry + MAX_RECONCILE_OVERHEAD
        );

        // Spend every byte of ordinary headroom before the crash.
        let filled = fill_additive_to_zero(&mut live, frozen, "b");
        let snapshot = live.snapshot().unwrap();
        assert_eq!(
            additive_capacity(&snapshot.run().checkpoint(), snapshot.run()).unwrap(),
            0,
            "the additive headroom is exactly spent"
        );

        // The crash: a fresh session projects the fence for the bound attempt.
        let mut fresh = reopen(&directory, &live);
        let snapshot = fresh.snapshot().unwrap();
        assert_eq!(
            snapshot.run().unreconciled(),
            &[attempt.clone()].into(),
            "the crash fences the bound attempt"
        );

        // The reconciliation is `Hard`, so it commits even though the pre-crash
        // floor was zero, and it spends the credit it was reserved from without
        // touching the record credit: measured, 55 bytes of additive headroom
        // remain. A measured reserve that is 64 bytes short leaves -9 here,
        // which the negative control reproduces.
        let reconciled = fresh
            .attest(
                filled,
                Attestation(TrustedAction::ReconcileActive {
                    attempt: attempt.clone(),
                    worker: worker('a'),
                }),
            )
            .unwrap()
            .revision;
        let snapshot = fresh.snapshot().unwrap();
        assert_eq!(
            additive_capacity(&snapshot.run().checkpoint(), snapshot.run()).unwrap(),
            55,
            "the reconciliation kept the record credit intact"
        );

        // A size-maximal record (maximal task id, currency and escaped fields)
        // commits at that floor.
        let recorded = fresh
            .record_budget(reconciled, maximal_record(&task, &currency))
            .unwrap()
            .revision;
        assert_eq!(recorded, reconciled + 1);

        // Settling after a full record keeps the attempt known.
        let terminal = fresh
            .attest(
                recorded,
                Attestation(TrustedAction::Terminal {
                    attempt: attempt.clone(),
                    observation: TerminalObservation::Worker {
                        worker: worker('a'),
                        outcome: WorkerExit::Failed,
                    },
                }),
            )
            .unwrap()
            .revision;
        let settled = fresh
            .attest(
                terminal,
                Attestation(TrustedAction::SettleFailure {
                    attempt,
                    worktree: FailedWorktree::Unchanged,
                    evidence: "baseline-clean".into(),
                }),
            )
            .unwrap()
            .revision;
        let status = fresh.snapshot().unwrap().run().budget_status();
        assert_eq!(status.unknown_attempts, 0);
        assert_eq!(settled, terminal + 1);
    }

    /// A run identity and task at their bounds with maximal worker fields: the
    /// shape that produced the 9_436-byte `ReconcileActive`. The measured entry
    /// plus the overhead must still fund the reconciliation and the record.
    #[test]
    fn a_maximal_identity_reconciles_and_records_after_a_crash() {
        let (directory, mut live) = identity_fixture(&"\u{1}".repeat(FIELD_BYTES));
        let task = "t".repeat(64);
        let currency = maximal_currency();
        let ceiling = budget_ceiling(&currency, u64::MAX, u64::MAX, u64::MAX, u32::MAX);
        let a = live.reserve(0, &task).unwrap();
        let attempt = a.value.attempt.clone();
        let bound = live
            .attest(
                a.revision,
                Attestation(TrustedAction::Bind {
                    attempt: attempt.clone(),
                    worker: worker('a'),
                }),
            )
            .unwrap()
            .revision;
        let frozen = live
            .approve_budget(
                bound,
                budget_approval(&task, ceiling, budget_estimate(0, 0, 0)),
            )
            .unwrap()
            .revision;

        let entry = attempt_entry_size(&a.value).unwrap();
        assert_eq!(entry, 3_230, "maximal stored entry is {entry} bytes");
        let reconciliation = Event {
            sequence: frozen + 1,
            kind: EventKind::Trusted(TrustedAction::ReconcileActive {
                attempt: attempt.clone(),
                worker: worker('a'),
            }),
        };
        let reconciliation = json_size(&reconciliation).unwrap();
        assert_eq!(reconciliation, 9_405, "reconciliation is {reconciliation}");
        assert!(
            entry + MAX_RECONCILE_OVERHEAD >= reconciliation,
            "{entry} + {MAX_RECONCILE_OVERHEAD} must cover {reconciliation}"
        );

        let filled = fill_additive_to_zero(&mut live, frozen, "b");
        let mut fresh = reopen(&directory, &live);
        let reconciled = fresh
            .attest(
                filled,
                Attestation(TrustedAction::ReconcileActive {
                    attempt: attempt.clone(),
                    worker: worker('a'),
                }),
            )
            .unwrap()
            .revision;
        let recorded = fresh
            .record_budget(reconciled, maximal_record(&task, &currency))
            .unwrap()
            .revision;
        assert_eq!(recorded, reconciled + 1);
        let snapshot = fresh.snapshot().unwrap();
        assert!(
            additive_capacity(&snapshot.run().checkpoint(), snapshot.run()).unwrap() > 0,
            "the maximal reconciliation kept the record credit intact"
        );
        assert_eq!(
            snapshot.run().budget_status().recorded,
            BudgetTotals {
                cost_micros: u64::MAX,
                input_tokens: u64::MAX,
                output_tokens: u64::MAX,
            }
        );
    }

    /// Nine attempts (the most a run of this shape can hold, see
    /// `the_admission_boundary_after_a_ceiling_is_frozen`), each approved and
    /// fenced by one crash. The measured reserve must leave records writable,
    /// refuse them at a genuine zero, and release only the credit of the attempt
    /// that was actually reconciled.
    #[test]
    fn fenced_attempts_stay_record_writable_after_one_reconciliation() {
        let names = named_tasks(13);
        let specs: Vec<(&str, bool)> = names
            .iter()
            .enumerate()
            .map(|(index, name)| (name.as_str(), index >= 9))
            .collect();
        let (directory, mut live) = runtime_with(9, 13, &specs);
        let ceiling = budget_ceiling("USD", u64::MAX, u64::MAX, u64::MAX, u32::MAX);
        let mut revision = 0;
        for name in &names[..9] {
            revision = live.reserve(revision, name).unwrap().revision;
            revision = live
                .approve_budget(
                    revision,
                    budget_approval(name, ceiling.clone(), budget_estimate(0, 0, 0)),
                )
                .unwrap()
                .revision;
        }

        let mut fresh = reopen(&directory, &live);
        let snapshot = fresh.snapshot().unwrap();
        assert_eq!(snapshot.revision(), revision);
        assert_eq!(snapshot.run().unreconciled().len(), 9);

        // Measured: the nine two-character task ids store 903 entry bytes in
        // total (98-103 each as the reservation sequence grows), so the reserve
        // is 903 + 9 * 6_272 = 57_351 bytes.
        let reserved = reconcile_reserve(snapshot.run()).unwrap();
        assert_eq!(reserved, 57_351);

        // Records stay writable while the fenced set is unfunded by any
        // reconciliation: each record is paid by its own credit, so the floor
        // only moves by the difference between the credit and the encoded size.
        for name in &names[..9] {
            revision = fresh
                .record_budget(revision, maximal_record(name, "USD"))
                .unwrap()
                .revision;
        }

        // Prepare the next candidate while headroom exists, then spend the rest
        // of the ordinary headroom to exactly zero.
        let ready = fresh
            .attest(
                revision,
                Attestation(TrustedAction::Approve {
                    task: Some("t9".into()),
                    approval: "start".into(),
                    actor: "operator".into(),
                }),
            )
            .unwrap()
            .revision;
        let at_floor = fill_additive_to_zero(&mut fresh, ready, "t10");
        let snapshot = fresh.snapshot().unwrap();
        assert_eq!(
            additive_capacity(&snapshot.run().checkpoint(), snapshot.run()).unwrap(),
            0
        );

        // A record whose credit is intact still commits at a zero floor: the
        // reserve, not the ordinary headroom, is what pays for it. Its credit is
        // 1_664 bytes and its encoded size is smaller, so the floor rises by the
        // difference; the helper below spends that again.
        let funded = fresh
            .record_budget(at_floor, maximal_record("t0", "USD"))
            .unwrap()
            .revision;
        assert_eq!(funded, at_floor + 1);
        let at_floor = fill_additive_to_zero(&mut fresh, funded, "t11");

        // A write with no reservation is a genuine refusal at that floor:
        // `TooLarge`, and the journal keeps the last committed event. A record
        // cannot reach this state while its credit exists, which is exactly the
        // invariant the measured reserve establishes.
        assert!(matches!(
            fresh.attest(
                at_floor,
                Attestation(TrustedAction::Approve {
                    task: Some("t12".into()),
                    approval: "start".into(),
                    actor: "operator".into(),
                }),
            ),
            Err(RuntimeError::Store(StoreError::TooLarge))
        ));
        assert_eq!(fresh.snapshot().unwrap().revision(), at_floor);

        // Reconciling `t0` spends its own credit and releases it; the other eight
        // credits stay booked. Measured: the reserve drops from 57_351 to 50_980
        // and the reconciliation leaves 7_281 bytes of additive headroom (the
        // released credit plus the unbound-spawn credits that binding releases),
        // so the remainder of the run still writes records.
        let reconciled = fresh
            .attest(
                at_floor,
                Attestation(TrustedAction::ReconcileActive {
                    attempt: AttemptId {
                        run_id: "run".into(),
                        task: "t0".into(),
                        number: 1,
                    },
                    worker: worker('0'),
                }),
            )
            .unwrap()
            .revision;
        let snapshot = fresh.snapshot().unwrap();
        assert_eq!(
            reconcile_reserve(snapshot.run()).unwrap(),
            reserved - (99 + MAX_RECONCILE_OVERHEAD)
        );
        assert_eq!(reconcile_reserve(snapshot.run()).unwrap(), 50_980);
        assert_eq!(
            additive_capacity(&snapshot.run().checkpoint(), snapshot.run()).unwrap(),
            7_281
        );
        fresh
            .record_budget(reconciled, maximal_record("t1", "USD"))
            .unwrap();
    }

    #[test]
    fn budget_records_keep_a_full_orchestra_run_writable_until_its_capacity_is_gone() {
        // Nine attempts hold every slot a run can now fill: each open attempt
        // also holds its measured reconciliation credit, so the tenth admission
        // is refused on capacity before the ceiling is even relevant (see
        // `the_admission_boundary_after_a_ceiling_is_frozen`). `t9` is the next
        // candidate and `t10`/`t11` are held behind a task approval so they can
        // spend the admission headroom without holding a slot.
        let names = named_tasks(12);
        let specs: Vec<(&str, bool)> = names
            .iter()
            .enumerate()
            .map(|(index, name)| (name.as_str(), index >= 9))
            .collect();
        let (directory, mut live) = runtime_with(9, 12, &specs);
        let ceiling = budget_ceiling("USD", 1_000, 1_000, 1_000, 10);

        // Eight attempts already estimate the whole ceiling, so the next
        // reservation is refused on budget while a slot is still free.
        let mut revision = 0;
        for name in &names[..8] {
            revision = live.reserve(revision, name).unwrap().revision;
        }
        for name in &names[..8] {
            revision = live
                .approve_budget(
                    revision,
                    budget_approval(name, ceiling.clone(), budget_estimate(126, 126, 126)),
                )
                .unwrap()
                .revision;
        }
        assert!(matches!(
            live.reserve(revision, "t8"),
            Err(RuntimeError::Lifecycle(err)) if err == LifecycleError::BUDGET_EXHAUSTED
        ));
        let snapshot = live.snapshot().unwrap();
        assert_eq!(snapshot.revision(), revision);
        assert_eq!(snapshot.run().occupied_slots(), 8);
        assert_eq!(snapshot.run().dispatches(), 8);

        // The records the reserve keeps writable are what clears the ceiling:
        // every attempt converts its estimate instead of closing unknown.
        for name in &names[..8] {
            revision = live
                .record_budget(revision, zero_record(name, "USD"))
                .unwrap()
                .revision;
        }
        assert_eq!(
            live.snapshot().unwrap().run().budget_status().estimated,
            BudgetTotals::default()
        );
        let last = live.reserve(revision, "t8").unwrap();
        let closing = last.value.attempt.clone();
        revision = live
            .approve_budget(
                last.revision,
                budget_approval("t8", ceiling.clone(), budget_estimate(1_000, 1_000, 1_000)),
            )
            .unwrap()
            .revision;
        assert_eq!(live.snapshot().unwrap().run().occupied_slots(), 9);

        // At the admission floor, nine size-maximal records still commit: each
        // one is paid for by the credit the freeze already booked.
        let mut revision = fill_check_floor(&mut live, revision, "t10");
        let snapshot = live.snapshot().unwrap();
        let admission = check_capacity(&snapshot.run().checkpoint(), snapshot.run());
        assert!(
            match admission {
                Ok(room) => room <= 1,
                Err(_) => true,
            },
            "the admission reserve is spent"
        );
        let spare = additive_capacity(&snapshot.run().checkpoint(), snapshot.run()).unwrap();
        assert!(
            spare <= CONTROL_BYTES + 1,
            "only the control reserve is left: {spare}"
        );
        for name in &names[..9] {
            revision = live
                .record_budget(revision, zero_record(name, "USD"))
                .unwrap()
                .revision;
        }
        let status = live.snapshot().unwrap().run().budget_status();
        assert_eq!(status.estimated, BudgetTotals::default());
        assert_eq!(status.recorded, BudgetTotals::default());
        assert_eq!(status.unknown_attempts, 0);

        // Closing one attempt frees its slot and its credits, so the candidate
        // is admissible again; the floor has to be re-spent before the reserve
        // is refused on capacity rather than on the ceiling.
        let terminal = live
            .attest(
                revision,
                Attestation(TrustedAction::Terminal {
                    attempt: closing.clone(),
                    observation: TerminalObservation::NoWorker,
                }),
            )
            .unwrap()
            .revision;
        let closed = live
            .attest(
                terminal,
                Attestation(TrustedAction::SettleFailure {
                    attempt: closing,
                    worktree: FailedWorktree::BaselineRestored,
                    evidence: "clean-inspection".into(),
                }),
            )
            .unwrap()
            .revision;
        assert_eq!(live.snapshot().unwrap().run().occupied_slots(), 8);

        // `t9` becomes the ready candidate, and the spent floor refuses it on
        // capacity. The ceiling is clear, so the refusal is `TooLarge` and not
        // `budget_exhausted`.
        let candidate = live
            .attest(
                closed,
                Attestation(TrustedAction::Approve {
                    task: Some("t9".into()),
                    approval: "start".into(),
                    actor: "operator".into(),
                }),
            )
            .unwrap()
            .revision;
        let at_floor = fill_check_floor(&mut live, candidate, "t11");
        assert!(matches!(
            live.reserve(at_floor, "t9"),
            Err(RuntimeError::Store(StoreError::TooLarge))
        ));
        let reopened = reopen(&directory, &live).snapshot().unwrap();
        assert_eq!(reopened.revision(), at_floor);
        assert_eq!(reopened.run().budget_status(), status);
        assert_eq!(reopened.run().occupied_slots(), 8);
    }

    #[test]
    fn a_freeze_that_cannot_afford_its_credit_is_refused_until_a_close_frees_room() {
        let (_directory, mut live) = runtime_with(2, 3, &[("a", false), ("b", false), ("c", true)]);
        let a = live.reserve(0, "a").unwrap();
        let b = live.reserve(a.revision, "b").unwrap().revision;
        let filled = fill_check_floor(&mut live, b, "c");
        let ceiling = budget_ceiling("USD", u64::MAX, u64::MAX, u64::MAX, u32::MAX);

        // The freeze has to book a record credit for both open attempts, and the
        // spent control reserve leaves no room for them.
        assert!(matches!(
            live.approve_budget(filled, maximal_approval("a", ceiling.clone())),
            Err(RuntimeError::Store(StoreError::TooLarge))
        ));
        let refused = live.snapshot().unwrap();
        assert_eq!(refused.revision(), filled);
        assert_eq!(refused.run().budget_status().ceiling, None);
        assert_eq!(refused.run().events().len(), filled as usize);

        // A recovery close is written against the hard limit only, so it fits at
        // the same floor and releases the credits the freeze could not afford.
        let terminal = live
            .attest(
                filled,
                Attestation(TrustedAction::Terminal {
                    attempt: a.value.attempt.clone(),
                    observation: TerminalObservation::NoWorker,
                }),
            )
            .unwrap()
            .revision;
        let closed = live
            .attest(
                terminal,
                Attestation(TrustedAction::SettleFailure {
                    attempt: a.value.attempt,
                    worktree: FailedWorktree::BaselineRestored,
                    evidence: "clean-inspection".into(),
                }),
            )
            .unwrap()
            .revision;
        let frozen = live
            .approve_budget(closed, maximal_approval("b", ceiling.clone()))
            .unwrap()
            .revision;
        let snapshot = live.snapshot().unwrap();
        assert_eq!(snapshot.revision(), frozen);
        assert_eq!(snapshot.run().budget_status().ceiling, Some(ceiling));
    }

    /// Restated contract (was `ten_attempts_admit_after_a_ceiling_is_frozen`).
    ///
    /// Every open attempt now holds its own measured reconciliation credit, so
    /// the capacity a run can reach is smaller than the ten slots the Orchestra
    /// mode declares. The measured boundary is nine: after nine approved
    /// attempts the check floor is 95_420 bytes, and the tenth attempt leaves a
    /// post-write state of 169_536 hard bytes minus 101_632 budget reserve
    /// (nine approved records plus one approval credit) minus 63_724 of
    /// reconciliation reserve, which is 4_180 - 14_344 control bytes short. The
    /// refusal is `TooLarge`, not a budget refusal, and this test records the
    /// true boundary instead of weakening a floor.
    #[test]
    fn the_admission_boundary_after_a_ceiling_is_frozen() {
        let names = named_tasks(10);
        let specs: Vec<(&str, bool)> = names.iter().map(|name| (name.as_str(), false)).collect();
        let (_directory, mut live) = runtime_with(10, 10, &specs);
        let ceiling = budget_ceiling("USD", 1_000, 1_000, 1_000, 10);
        let mut revision = live.reserve(0, &names[0]).unwrap().revision;
        revision = live
            .approve_budget(
                revision,
                budget_approval(&names[0], ceiling.clone(), budget_estimate(1, 1, 1)),
            )
            .unwrap()
            .revision;
        for name in &names[1..9] {
            revision = live.reserve(revision, name).unwrap().revision;
            revision = live
                .approve_budget(
                    revision,
                    budget_approval(name, ceiling.clone(), budget_estimate(1, 1, 1)),
                )
                .unwrap()
                .revision;
        }
        let snapshot = live.snapshot().unwrap();
        assert_eq!(snapshot.revision(), revision);
        assert_eq!(snapshot.run().occupied_slots(), 9);
        assert_eq!(snapshot.run().budget_status().ceiling, Some(ceiling));
        assert_eq!(
            check_capacity(&snapshot.run().checkpoint(), snapshot.run()).unwrap(),
            95_420
        );

        // The tenth admission, replayed on a trial run so its projected state is
        // visible: the check floor after it is 1_340 bytes.
        let mut trial = snapshot.run;
        let reservation = trial.reserve("t9").unwrap();
        trial
            .apply_trusted(TrustedAction::ReservationPersisted(reservation))
            .unwrap();
        assert_eq!(hard_capacity(&trial.checkpoint(), &trial).unwrap(), 169_536);
        assert_eq!(budget_reserve(&trial), 101_632);
        assert_eq!(reconcile_reserve(&trial).unwrap(), 63_724);
        assert!(matches!(
            check_capacity(&trial.checkpoint(), &trial),
            Err(RuntimeError::Store(StoreError::TooLarge))
        ));
        assert!(matches!(
            live.reserve(revision, "t9"),
            Err(RuntimeError::Store(StoreError::TooLarge))
        ));
    }

    #[test]
    fn maximal_settlement_and_release_still_commit_at_the_budget_floor() {
        let (_directory, mut live) = fixture();
        let (attempt, _worker, credits) = spend_attempt_credits(&mut live);
        let ceiling = budget_ceiling("USD", u64::MAX, u64::MAX, u64::MAX, 1);
        let frozen = live
            .approve_budget(
                credits,
                budget_approval("a", ceiling, budget_estimate(0, 0, 0)),
            )
            .unwrap()
            .revision;
        let at_floor = fill_additive_floor(&mut live, frozen, "b");
        let snapshot = live.snapshot().unwrap();
        let spare = additive_capacity(&snapshot.run().checkpoint(), snapshot.run()).unwrap();
        assert!(
            spare <= CONTROL_BYTES + 1,
            "only the control reserve is left: {spare}"
        );

        let settled = live
            .attest(
                at_floor,
                Attestation(TrustedAction::SettleFailure {
                    attempt,
                    worktree: FailedWorktree::Dirty {
                        paths: maximal_paths(),
                    },
                    evidence: "\u{1}".repeat(FIELD_BYTES),
                }),
            )
            .unwrap()
            .revision;
        assert!(live.snapshot().unwrap().run().worktree_hold("a").is_some());
        let released = live
            .attest(
                settled,
                Attestation(TrustedAction::ReleaseWorktreeHold {
                    task: "a".into(),
                    inspected: maximal_paths(),
                    evidence: "\u{1}".repeat(FIELD_BYTES),
                }),
            )
            .unwrap()
            .revision;
        let snapshot = live.snapshot().unwrap();
        assert_eq!(snapshot.revision(), released);
        assert_eq!(snapshot.run().worktree_hold("a"), None);
        assert_eq!(snapshot.run().occupied_slots(), 0);
    }

    /// Drives one bound and approved attempt to a zero additive floor, crashes
    /// the session, reconciles the fence, writes all six record credits, and
    /// crashes a second time. The returned session is live at the second
    /// crash's projected fence and the reservation is once more unreconciled.
    fn residual_state_after_a_reconciled_record_journal()
    -> (tempfile::TempDir, Runtime, Reservation) {
        let (directory, mut live) = identity_fixture("run");
        let task = "t".repeat(64);
        let currency = maximal_currency();
        let ceiling = budget_ceiling(&currency, u64::MAX, u64::MAX, u64::MAX, u32::MAX);
        let a = live.reserve(0, &task).unwrap();
        let attempt = a.value.attempt.clone();
        let bound = live
            .attest(
                a.revision,
                Attestation(TrustedAction::Bind {
                    attempt: attempt.clone(),
                    worker: worker('a'),
                }),
            )
            .unwrap()
            .revision;
        let frozen = live
            .approve_budget(
                bound,
                budget_approval(&task, ceiling, budget_estimate(0, 0, 0)),
            )
            .unwrap()
            .revision;

        // Spend the ordinary headroom to exactly zero, then reconcile: the
        // reconciliation is `Hard`, so it commits at the floor and releases the
        // credit it was booked from.
        let filled = fill_additive_to_zero(&mut live, frozen, "b");
        let mut fresh = reopen(&directory, &live);
        let reconciled = fresh
            .attest(
                filled,
                Attestation(TrustedAction::ReconcileActive {
                    attempt: attempt.clone(),
                    worker: worker('a'),
                }),
            )
            .unwrap()
            .revision;

        // Every record credit the freeze booked is now written at its bound.
        let mut revision = reconciled;
        for _ in 0..MAX_BUDGET_RECORDS_PER_ATTEMPT {
            revision = fresh
                .record_budget(revision, maximal_record(&task, &currency))
                .unwrap()
                .revision;
        }
        assert_eq!(
            revision,
            reconciled + u64::from(MAX_BUDGET_RECORDS_PER_ATTEMPT)
        );

        // The second crash re-projects the fence and re-arms the reconciliation
        // credit for the still-open attempt.
        let residual = reopen(&directory, &fresh);
        (directory, residual, a.value)
    }

    /// Liveness of the residual state after a reconciliation and a full record
    /// journal. A second crash re-arms the measured reconciliation credit, so a
    /// second `ReconcileActive` is refused `TooLarge` against the hard floor;
    /// the hard closing writes must still commit and keep the recorded figures.
    ///
    /// Measured on this fixture: 493 bytes of hard slack remain, the re-armed
    /// credit is 6_433 bytes (the 161-byte stored entry plus the 6_272-byte
    /// overhead), and the reconciliation event at the next sequence is 6_337
    /// bytes, so the reserve cannot pay for itself twice.
    #[test]
    fn a_second_crash_refuses_reconciliation_but_keeps_the_closing_writes_committable() {
        let (_directory, mut residual, reservation) =
            residual_state_after_a_reconciled_record_journal();
        let attempt = reservation.attempt.clone();
        let snapshot = residual.snapshot().unwrap();

        assert_eq!(
            snapshot.run().unreconciled(),
            &[attempt.clone()].into(),
            "the second crash fences the still-open attempt again"
        );
        assert_eq!(
            reconcile_reserve(snapshot.run()).unwrap(),
            attempt_entry_size(&reservation).unwrap() + MAX_RECONCILE_OVERHEAD,
            "the reconciliation credit is re-armed"
        );

        // The hard floor cannot pay for the second reconciliation. The fence
        // occupies the next sequence, so the refused write would land one after
        // it; the measured hard slack is a capacity read, never a constant.
        let slack = hard_capacity(&snapshot.run().checkpoint(), snapshot.run()).unwrap();
        assert_eq!(slack, 493, "hard slack after the second crash");
        let reconciliation = Event {
            sequence: u64::MAX,
            kind: EventKind::Trusted(TrustedAction::ReconcileActive {
                attempt: attempt.clone(),
                worker: worker('a'),
            }),
        };
        let size = json_size(&reconciliation).unwrap();
        assert!(
            slack < size,
            "hard slack {slack} must not cover the {size}-byte reconciliation"
        );
        assert!(matches!(
            residual.attest(
                snapshot.revision(),
                Attestation(TrustedAction::ReconcileActive {
                    attempt: attempt.clone(),
                    worker: worker('a'),
                }),
            ),
            Err(RuntimeError::Store(StoreError::TooLarge))
        ));
        assert_eq!(
            residual.snapshot().unwrap().revision(),
            snapshot.revision(),
            "the refused write left the journal unchanged"
        );

        // Closing the attempt is `Hard` and releases every remaining credit, so
        // it commits at the same floor. The second crash's fence is persisted
        // alongside it, hence the two-event step.
        let terminal = residual
            .attest(
                snapshot.revision(),
                Attestation(TrustedAction::Terminal {
                    attempt: attempt.clone(),
                    observation: TerminalObservation::Worker {
                        worker: worker('a'),
                        outcome: WorkerExit::Failed,
                    },
                }),
            )
            .unwrap()
            .revision;
        assert_eq!(terminal, snapshot.revision() + 2);
        let settled = residual
            .attest(
                terminal,
                Attestation(TrustedAction::SettleFailure {
                    attempt,
                    worktree: FailedWorktree::Unchanged,
                    evidence: "baseline-clean".into(),
                }),
            )
            .unwrap()
            .revision;
        assert_eq!(settled, terminal + 1);

        let final_snapshot = residual.snapshot().unwrap();
        assert_eq!(final_snapshot.revision(), settled);
        assert_eq!(final_snapshot.run().occupied_slots(), 0);
        let status = final_snapshot.run().budget_status();
        assert_eq!(status.unknown_attempts, 0);
        assert_eq!(
            status.recorded,
            BudgetTotals {
                cost_micros: u64::MAX,
                input_tokens: u64::MAX,
                output_tokens: u64::MAX,
            },
            "the six records survive the second crash and the close"
        );
    }

    /// The control plane must not starve behind a residual reconciliation: a
    /// second crash re-arms the reconciliation credit, but `Cancel` is `Hard`
    /// and commits at the same floor, and the recorded figures survive it.
    #[test]
    fn a_second_crash_still_admits_a_control_cancel() {
        let (_directory, mut residual, reservation) =
            residual_state_after_a_reconciled_record_journal();
        let snapshot = residual.snapshot().unwrap();

        let cancelled = residual.control(snapshot.revision(), ControlIntent::Cancel);
        let cancelled = cancelled.unwrap().revision;
        assert_eq!(
            cancelled,
            snapshot.revision() + 2,
            "the fence and the cancel are both persisted"
        );

        let final_snapshot = residual.snapshot().unwrap();
        assert_eq!(final_snapshot.run().run_state(), RunState::Cancelled);
        assert_eq!(final_snapshot.revision(), cancelled);
        let status = final_snapshot.run().budget_status();
        assert_eq!(status.unknown_attempts, 0);
        assert_eq!(
            status.recorded,
            BudgetTotals {
                cost_micros: u64::MAX,
                input_tokens: u64::MAX,
                output_tokens: u64::MAX,
            },
            "the recorded figures survive the cancel"
        );
        assert_eq!(
            final_snapshot.run().unreconciled(),
            &[reservation.attempt].into(),
            "cancel records no reconciliation"
        );
    }

    #[test]
    fn journal_only_budget_write_appends_no_recovery_fence_and_keeps_dispatch_authority() {
        let (directory, mut live) = runtime_with(2, 4, &[("a", false), ("b", false)]);
        let a = live.reserve(0, "a").unwrap();

        // Both budget writes are allowed for a journal-only session, each
        // appends exactly one event, and neither persists a recovery fence.
        let mut journal = journal_only(&directory, &live);
        let ceiling = budget_ceiling("USD", u64::MAX, u64::MAX, u64::MAX, u32::MAX);
        let frozen = journal
            .approve_budget(
                a.revision,
                budget_approval("a", ceiling, budget_estimate(0, 0, 0)),
            )
            .unwrap()
            .revision;
        assert_eq!(frozen, a.revision + 1, "one approval, no fence");
        let after_approval = journal.snapshot().unwrap();
        assert_eq!(after_approval.revision(), frozen);
        assert_eq!(recovery_events(after_approval.run()), 0);

        // The Pro CLI records spend against the revision it just wrote. The
        // record appends exactly that one event and no recovery fence.
        let recorded = journal
            .record_budget(frozen, zero_record("a", "USD"))
            .unwrap()
            .revision;
        assert_eq!(recorded, frozen + 1, "one budget event, no fence");
        let snapshot = journal.snapshot().unwrap();
        assert_eq!(
            snapshot.revision(),
            recorded,
            "the snapshot reports the persisted revision"
        );
        assert_eq!(snapshot.events().len(), recorded as usize);
        assert_eq!(
            snapshot.run().events().len(),
            recorded as usize,
            "no fence is projected even in memory"
        );
        assert_eq!(recovery_events(snapshot.run()), 0);
        assert!(snapshot.run().unreconciled().is_empty());
        assert!(matches!(
            snapshot.run().events().last().unwrap().kind,
            EventKind::BudgetRecorded(_)
        ));
        // The run is still dispatchable: `a` holds the only open slot and `b`
        // is the next ready task.
        assert_eq!(snapshot.run().ready(), vec!["b"]);

        // A live driver opened after the write fences as usual, reconciles, and
        // still dispatches. The journal-only write took no authority from it.
        let mut driver = reopen(&directory, &journal);
        let projection = driver.snapshot().unwrap();
        assert_eq!(
            projection.revision(),
            recorded,
            "a live driver projects the fence without persisting it"
        );
        assert_eq!(
            projection.run().unreconciled(),
            &[a.value.attempt.clone()].into()
        );
        let reconciled = driver
            .attest(
                recorded,
                Attestation(TrustedAction::ReconcileActive {
                    attempt: a.value.attempt.clone(),
                    worker: worker('a'),
                }),
            )
            .unwrap()
            .revision;
        assert_eq!(reconciled, recorded + 2, "the fence and the reconciliation");
        let snapshot = driver.snapshot().unwrap();
        assert_eq!(snapshot.run().ready(), vec!["b"]);
        let reserved = driver.reserve(reconciled, "b").unwrap().revision;
        assert_eq!(
            reserved,
            reconciled + 2,
            "the reservation and its acknowledgement"
        );
        assert_eq!(driver.snapshot().unwrap().run().occupied_slots(), 2);
    }

    #[test]
    fn journal_only_refuses_authority_calls_and_leaves_the_checkpoint_byte_identical() {
        let (directory, live) = fixture();
        let mut journal = journal_only(&directory, &live);
        let before = checkpoint_bytes(&directory);

        let report = AuthenticatedReport {
            observed: worker('a'),
            report: WorkerReport {
                attempt: AttemptId {
                    run_id: "run".into(),
                    task: "a".into(),
                    number: 1,
                },
                worker: worker('a'),
                artifact: "candidate".into(),
                usage: Usage::Unknown,
            },
        };

        assert_journal_only(journal.reserve(0, "a").map(|_| ()), &directory, &before);
        assert_journal_only(
            journal
                .attest(
                    0,
                    Attestation(TrustedAction::Approve {
                        task: Some("b".into()),
                        approval: "start".into(),
                        actor: "operator".into(),
                    }),
                )
                .map(|_| ()),
            &directory,
            &before,
        );
        assert_journal_only(journal.report(0, report).map(|_| ()), &directory, &before);
        assert_journal_only(
            journal.control(0, ControlIntent::Pause).map(|_| ()),
            &directory,
            &before,
        );

        // The refusals left the run exactly as it was.
        let snapshot = journal.snapshot().unwrap();
        assert_eq!(snapshot.revision(), 0);
        assert_eq!(recovery_events(snapshot.run()), 0);
    }

    #[test]
    fn a_live_session_still_fences_on_its_first_write() {
        let (directory, mut live) = fixture();
        let a = live.reserve(0, "a").unwrap();
        assert_eq!(live.snapshot().unwrap().revision(), a.revision);
        assert_eq!(recovery_events(live.snapshot().unwrap().run()), 0);

        // Regression pin: the fresh live session's first write persists the
        // fence beside its own event, so the revision advances by two.
        let mut fresh = reopen(&directory, &live);
        let paused = fresh
            .control(a.revision, ControlIntent::Pause)
            .unwrap()
            .revision;
        assert_eq!(
            paused,
            a.revision + 2,
            "the fence and the pause are both persisted"
        );
        let snapshot = fresh.snapshot().unwrap();
        assert_eq!(snapshot.revision(), paused);
        assert_eq!(recovery_events(snapshot.run()), 1);
        assert_eq!(snapshot.run().unreconciled(), &[a.value.attempt].into());
    }

    #[test]
    fn a_journal_only_write_beside_a_live_driver_conflicts_then_a_fresh_replay_succeeds() {
        let (directory, mut live) = fixture();
        let ceiling = budget_ceiling("USD", u64::MAX, u64::MAX, u64::MAX, u32::MAX);
        let a = live.reserve(0, "a").unwrap();
        let frozen = live
            .approve_budget(
                a.revision,
                budget_approval("a", ceiling, budget_estimate(0, 0, 0)),
            )
            .unwrap()
            .revision;

        let mut journal = journal_only(&directory, &live);
        let recorded = journal
            .record_budget(frozen, maximal_record("a", "USD"))
            .unwrap()
            .revision;
        assert_eq!(recorded, frozen + 1);
        let after_journal = checkpoint_bytes(&directory);

        // The driver's stale write is refused by the ordinary compare-and-set
        // and the journal keeps the events the journal-only session appended.
        assert!(matches!(
            live.control(frozen, ControlIntent::Pause),
            Err(RuntimeError::Store(StoreError::Conflict))
        ));
        assert_eq!(checkpoint_bytes(&directory), after_journal);

        // A fresh replay sees every fact, fences once, and commits again.
        let mut driver = reopen(&directory, &live);
        let projection = driver.snapshot().unwrap();
        assert_eq!(projection.revision(), recorded);
        assert_eq!(
            projection.run().budget_status().recorded,
            BudgetTotals {
                cost_micros: u64::MAX,
                input_tokens: u64::MAX,
                output_tokens: u64::MAX,
            },
            "the journal-only record survived the driver's conflict"
        );
        assert_eq!(
            projection.run().unreconciled(),
            &[a.value.attempt.clone()].into()
        );
        let paused = driver
            .control(recorded, ControlIntent::Pause)
            .unwrap()
            .revision;
        assert_eq!(paused, recorded + 2, "the fence and the pause");

        let snapshot = driver.snapshot().unwrap();
        assert_eq!(snapshot.revision(), paused);
        let sequences: Vec<u64> = snapshot
            .run()
            .events()
            .iter()
            .map(|event| event.sequence)
            .collect();
        assert_eq!(
            sequences,
            (1..=paused).collect::<Vec<_>>(),
            "every event is present and the sequence stays monotonic"
        );
        assert_eq!(recovery_events(snapshot.run()), 1);
        assert_eq!(
            snapshot.run().budget_status().recorded,
            BudgetTotals {
                cost_micros: u64::MAX,
                input_tokens: u64::MAX,
                output_tokens: u64::MAX,
            }
        );

        // The journal-only session's own view stays current and adds no fence of
        // its own: the single fence present is the live driver's.
        let journal_view = journal.snapshot().unwrap();
        assert_eq!(journal_view.revision(), paused);
        assert_eq!(recovery_events(journal_view.run()), 1);
    }

    fn routing_activation(runtime: &Runtime, policy: &str) -> RoutingActivation {
        let snapshot = runtime.snapshot().unwrap();
        let plan_digest =
            crate::routing::compile::plan_digest(snapshot.run().validated_plan()).unwrap();
        RoutingActivation {
            policy_digest: policy.into(),
            plan_digest,
            actor: "operator".into(),
            evidence: "policy-file".into(),
        }
    }

    fn primary_route() -> RouteBinding {
        RouteBinding {
            intent: RouteIntent::Primary,
            chain_index: 0,
            provider: "host-m-a".into(),
            model: "model-a".into(),
        }
    }

    #[test]
    fn activation_opts_the_stored_journal_into_version_four() {
        let (directory, mut runtime) = fixture();
        let revision = runtime.snapshot().unwrap().revision();
        let committed = runtime
            .activate_routing(revision, routing_activation(&runtime, &"b".repeat(64)))
            .unwrap();
        assert_eq!(committed.revision, revision + 1);

        let stored: Checkpoint = serde_json::from_slice(&checkpoint_bytes(&directory)).unwrap();
        assert_eq!(stored.version(), ROUTING_CHECKPOINT_VERSION);

        let reopened = reopen(&directory, &runtime);
        let snapshot = reopened.snapshot().unwrap();
        assert_eq!(
            snapshot.run().routing_policy_digest(),
            Some("b".repeat(64).as_str())
        );
        assert_eq!(snapshot.revision(), revision + 1);
    }

    #[test]
    fn a_routed_reservation_publishes_marker_and_acknowledgement_atomically() {
        let (directory, mut runtime) = fixture();
        let activation_revision = runtime.snapshot().unwrap().revision();
        let activated = runtime
            .activate_routing(
                activation_revision,
                routing_activation(&runtime, &"b".repeat(64)),
            )
            .unwrap();
        assert_eq!(activated.revision, activation_revision + 1);

        let reserved = runtime
            .reserve_routed(activated.revision, "a", primary_route())
            .unwrap();
        assert_eq!(reserved.revision, activation_revision + 4);
        assert_eq!(reserved.value.attempt.task, "a");

        let mut reopened = reopen(&directory, &runtime);
        let snapshot = reopened.snapshot().unwrap();
        assert_eq!(snapshot.revision(), activation_revision + 4);
        let kinds: Vec<&EventKind> = snapshot.run().events().iter().map(|e| &e.kind).collect();
        assert!(matches!(
            kinds[0],
            EventKind::Routing(RoutingEvent::Activated(_))
        ));
        assert!(matches!(kinds[1], EventKind::Reserved(_)));
        assert!(matches!(
            kinds[2],
            EventKind::Routing(RoutingEvent::Reserved(_))
        ));
        assert!(matches!(
            kinds[3],
            EventKind::Trusted(TrustedAction::ReservationPersisted(_))
        ));
        assert_eq!(snapshot.run().dispatches(), 1);
        assert_eq!(snapshot.run().occupied_slots(), 1);

        // Plain reservation is closed once routing is active.
        assert_eq!(
            reopened
                .reserve(snapshot.revision(), "b")
                .unwrap_err()
                .to_string(),
            "routing_required"
        );
    }

    #[test]
    fn an_invalid_activation_publishes_nothing() {
        let (directory, mut runtime) = fixture();
        let before = checkpoint_bytes(&directory);
        let revision = runtime.snapshot().unwrap().revision();
        let mut activation = routing_activation(&runtime, &"b".repeat(64));
        activation.plan_digest = "c".repeat(64);
        let error = runtime.activate_routing(revision, activation).unwrap_err();
        assert_eq!(error.to_string(), "routing_activation_invalid");
        assert_eq!(checkpoint_bytes(&directory), before);
    }

    #[test]
    fn journal_only_refuses_routing_writes_and_leaves_the_checkpoint_byte_identical() {
        let (directory, live) = fixture();
        let mut journal = journal_only(&directory, &live);
        let before = checkpoint_bytes(&directory);
        let revision = journal.snapshot().unwrap().revision();
        let activation = routing_activation(&live, &"b".repeat(64));
        assert_journal_only(
            journal.activate_routing(revision, activation).map(|_| ()),
            &directory,
            &before,
        );
        assert_journal_only(
            journal
                .reserve_routed(revision, "a", primary_route())
                .map(|_| ()),
            &directory,
            &before,
        );
    }
}
