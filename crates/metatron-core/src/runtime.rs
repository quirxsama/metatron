//! Durable run transactions.

use std::{fmt, io};

use crate::{
    lifecycle::{
        Checkpoint, EventKind, LifecycleError, MAX_RELEASE_PATH_LIST_BYTES,
        MAX_SETTLEMENT_PATH_LIST_BYTES, ObjectFormat, Reservation, Run, RunContext, RunState,
        TerminalObservation, TrustedAction, Verification, WorkerIdentity, WorkerReport,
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
pub enum RuntimeError {
    Store(StoreError),
    Lifecycle(LifecycleError),
    FieldTooLarge,
    ReservedAction,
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
        }
    }
}

impl std::error::Error for RuntimeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(err) => Some(err),
            Self::Lifecycle(err) => Some(err),
            Self::FieldTooLarge | Self::ReservedAction => None,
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
        }
    }

    pub fn snapshot(&self) -> Result<Snapshot> {
        self.replay(self.store.read()?)
    }

    /// Atomically charge dispatch and acknowledge persistence. Do not submit
    /// host work if this returns an error, including uncertain publication.
    pub fn reserve(&mut self, expected: Revision, task: &str) -> Result<Committed<Reservation>> {
        self.update(expected, |run| {
            let reservation = run.reserve(task)?;
            run.apply_trusted(TrustedAction::ReservationPersisted(reservation.clone()))?;
            Ok(reservation)
        })
    }

    /// Publish a ledger-only control at the expected revision. The caller must
    /// authorize the request; this method does not dispatch or stop workers.
    pub fn control(&mut self, expected: Revision, intent: ControlIntent) -> Result<Committed<()>> {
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
        self.update(expected, |run| {
            check_worker(&input.report.worker)?;
            Ok(run.report(&input.observed, input.report)?)
        })
    }

    fn replay(&self, checkpoint: Checkpoint) -> Result<Snapshot> {
        bounded(&[&self.context.run_id])?;
        let exact_live = self.acknowledged.as_ref() == Some(&checkpoint);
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
        if !exact_live {
            run.start_recovery()?;
        }
        Ok(Snapshot { revision, run })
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
                let value = apply(&mut run)?;
                let next = run.checkpoint();
                if run.occupied_slots() > occupied {
                    // Admitting work must leave the control reserve intact.
                    check_capacity(&next, &run)?;
                } else {
                    hard_capacity(&next, &run)?;
                }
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
                self.acknowledged = Some(checkpoint);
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
    let remaining = hard_capacity(checkpoint, run)?;
    remaining
        .checked_sub(CONTROL_BYTES)
        .ok_or_else(|| StoreError::TooLarge.into())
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
            ArtifactFingerprint, AttemptId, CheckObservation, CheckOutcome, FailedWorktree,
            Integration, MAX_SETTLEMENT_PATHS, ObjectFormat, ReviewObservation, ReviewOutcome,
            TaskState, Usage, WorkerExit,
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
}
