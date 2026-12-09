use metatron_core::lifecycle::*;
use metatron_core::plan::{Mode, Role, ValidatedPlan};
use serde_json::{Value, json};

fn task(id: &str, deps: &[&str], scope: &str, approvals: &[&str]) -> Value {
    json!({
        "id": id, "role": "FORGE", "archangel": "MICHAEL", "goal": "Implement",
        "depends_on": deps, "reads": [], "writes": [scope],
        "checks": ["test", "lint"], "skills": [], "approvals": approvals
    })
}

fn run(parallel: usize, budget: usize, approvals: &[&str], tasks: Vec<Value>) -> Run {
    let plan = ValidatedPlan::parse(
        &json!({
            "mode": "Standard", "run_id": "run-1", "max_parallel": parallel,
            "max_dispatches": budget, "approvals": approvals, "tasks": tasks
        })
        .to_string(),
    )
    .unwrap();
    Run::new(plan, context(), ObjectFormat::Sha1).unwrap()
}

fn context() -> RunContext {
    RunContext {
        run_id: "run-1".into(),
        backend: "host-A".into(),
        worktree: "tree-A".into(),
    }
}

fn worker(handle: &str) -> WorkerIdentity {
    WorkerIdentity {
        handle: handle.into(),
        actor: format!("actor-{handle}"),
    }
}

fn reserve(run: &mut Run, task: &str) -> Reservation {
    run.reserve(task).unwrap()
}

fn apply(run: &mut Run, action: TrustedAction) {
    run.apply_trusted(action).unwrap();
}

fn persist(run: &mut Run, reservation: &Reservation) {
    apply(
        run,
        TrustedAction::ReservationPersisted(reservation.clone()),
    );
}

fn bind(reservation: &Reservation, handle: &str) -> TrustedAction {
    TrustedAction::Bind {
        attempt: reservation.attempt.clone(),
        worker: worker(handle),
    }
}

fn terminal(reservation: &Reservation, handle: &str, outcome: WorkerExit) -> TrustedAction {
    TrustedAction::Terminal {
        attempt: reservation.attempt.clone(),
        observation: TerminalObservation::Worker {
            worker: worker(handle),
            outcome,
        },
    }
}

fn settle_failure(run: &mut Run, reservation: &Reservation) {
    apply(
        run,
        TrustedAction::SettleFailure {
            attempt: reservation.attempt.clone(),
            worktree: FailedWorktree::BaselineRestored,
            evidence: "tree-inspection-1".into(),
        },
    );
}

#[test]
fn reservation_charges_before_bind_and_ambiguous_spawn_holds_dispatch() {
    let mut run = run(
        1,
        3,
        &[],
        vec![task("A", &[], "a", &[]), task("B", &[], "b", &[])],
    );
    let a = reserve(&mut run, "A");
    assert_eq!(run.dispatches(), 1);
    assert_eq!(run.occupied_slots(), 1);
    assert_eq!(run.state("A").unwrap(), TaskState::Ready);
    assert!(run.apply_trusted(bind(&a, "worker-A")).is_err());
    assert!(run.reserve("B").is_err());
    persist(&mut run, &a);
    apply(&mut run, TrustedAction::SpawnAmbiguous(a.attempt.clone()));
    assert!(run.reserve("B").is_err());
    assert!(
        run.apply_trusted(terminal(&a, "unknown", WorkerExit::Stopped))
            .is_err()
    );
    apply(
        &mut run,
        TrustedAction::Terminal {
            attempt: a.attempt.clone(),
            observation: TerminalObservation::NoWorker,
        },
    );
    assert!(run.reserve("B").is_err(), "write scope still unsettled");
    settle_failure(&mut run, &a);
    assert_eq!(run.occupied_slots(), 0);
    reserve(&mut run, "B");
    for (index, event) in run.events().iter().enumerate() {
        assert_eq!(event.sequence, index as u64 + 1);
    }
}

#[test]
fn approvals_are_scoped_and_unsettled_write_scopes_exclude_conflicts() {
    let mut run = run(
        2,
        3,
        &["permission"],
        vec![
            task("A", &[], "src", &["permission"]),
            task("B", &[], "SRC/part", &[]),
            task("C", &[], "other", &[]),
        ],
    );
    assert!(run.reserve("C").is_err());
    apply(
        &mut run,
        TrustedAction::Approve {
            task: None,
            approval: "permission".into(),
            actor: "operator".into(),
        },
    );
    assert!(run.reserve("A").is_err());
    apply(
        &mut run,
        TrustedAction::Approve {
            task: Some("A".into()),
            approval: "permission".into(),
            actor: "operator".into(),
        },
    );
    let a = reserve(&mut run, "A");
    assert!(run.reserve("B").is_err());
    reserve(&mut run, "C");
    assert_eq!(run.occupied_slots(), 2);
    assert!(run.apply_trusted(bind(&a, "worker-A")).is_err());
}

#[test]
fn retries_are_charged_and_handles_are_never_reassigned() {
    let mut run = run(2, 4, &[], vec![task("A", &[], "a", &[])]);
    for number in 1..=3 {
        let a = reserve(&mut run, "A");
        assert_eq!(a.attempt.number, number);
        assert_eq!(run.dispatches(), usize::from(number));
        persist(&mut run, &a);
        if number != 1 {
            assert!(run.apply_trusted(bind(&a, "first")).is_err());
        }
        let handle = if number == 1 {
            "first".into()
        } else {
            number.to_string()
        };
        apply(&mut run, bind(&a, &handle));
        apply(&mut run, terminal(&a, &handle, WorkerExit::Failed));
        assert!(run.apply_trusted(TrustedAction::Retry("A".into())).is_err());
        settle_failure(&mut run, &a);
        if number < 3 {
            apply(&mut run, TrustedAction::Retry("A".into()));
        }
    }
    assert!(run.apply_trusted(TrustedAction::Retry("A".into())).is_err());
}

#[test]
fn dispatch_cap_survives_failure_and_unused_worker_capacity() {
    let mut run = run(2, 1, &[], vec![task("A", &[], "a", &[])]);
    let a = reserve(&mut run, "A");
    apply(
        &mut run,
        TrustedAction::Terminal {
            attempt: a.attempt.clone(),
            observation: TerminalObservation::NoWorker,
        },
    );
    settle_failure(&mut run, &a);
    assert_eq!(run.occupied_slots(), 0);
    assert!(run.apply_trusted(TrustedAction::Retry("A".into())).is_err());
    assert!(run.reserve("A").is_err());
    assert_eq!(run.dispatches(), 1);
}

fn report(a: &Reservation, worker: WorkerIdentity) -> WorkerReport {
    WorkerReport {
        attempt: a.attempt.clone(),
        worker,
        artifact: "candidate".into(),
        usage: Usage::Unknown,
    }
}

const DIGEST: &str = "0123456789abcdef0123456789abcdef01234567";
const OTHER_DIGEST: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

fn integration(a: &Reservation) -> TrustedAction {
    TrustedAction::Integrate(Integration {
        attempt: a.attempt.clone(),
        candidate: "candidate".into(),
        artifact: ArtifactFingerprint::parse(DIGEST).unwrap(),
        integrator: "integrator".into(),
        evidence: "scope-inspection".into(),
    })
}

fn integrate_task(run: &mut Run, name: &str, handle: &str) -> Reservation {
    let a = reserve(run, name);
    persist(run, &a);
    apply(run, bind(&a, handle));
    run.report(&worker(handle), report(&a, worker(handle)))
        .unwrap();
    apply(run, terminal(&a, handle, WorkerExit::Completed));
    apply(run, integration(&a));
    a
}

fn verification(a: &Reservation) -> Verification {
    Verification {
        attempt: a.attempt.clone(),
        checks: ["test", "lint"]
            .into_iter()
            .map(|name| CheckObservation {
                attempt: a.attempt.clone(),
                artifact: ArtifactFingerprint::parse(DIGEST).unwrap(),
                name: name.into(),
                runner: "check-runner".into(),
                outcome: CheckOutcome::Passed,
                evidence: "check-output".into(),
            })
            .collect(),
        review: ReviewObservation {
            attempt: a.attempt.clone(),
            artifact: ArtifactFingerprint::parse(DIGEST).unwrap(),
            reviewer: "reviewer".into(),
            role: Role::Sentinel,
            outcome: ReviewOutcome::Accepted,
            evidence: "review-findings".into(),
        },
    }
}

#[test]
fn only_independent_checks_on_the_integrated_revision_unlock_dependents() {
    let mut run = run(
        2,
        3,
        &[],
        vec![task("A", &[], "a", &[]), task("B", &["A"], "b", &[])],
    );
    assert_eq!(run.state("B").unwrap(), TaskState::Pending);
    let a = reserve(&mut run, "A");
    persist(&mut run, &a);
    apply(&mut run, bind(&a, "worker-A"));
    let author = worker("worker-A");
    let other = worker("worker-B");
    assert!(run.report(&author, report(&a, other.clone())).is_err());
    assert!(run.report(&other, report(&a, author.clone())).is_err());
    let mut foreign = report(&a, worker("worker-A"));
    foreign.attempt.run_id = "other-run".into();
    assert!(run.report(&author, foreign).is_err());
    let mut oversized = report(&a, author.clone());
    oversized.artifact = "x".repeat(512 * 1024);
    assert!(run.report(&author, oversized).is_err());
    run.report(&author, report(&a, author.clone())).unwrap();
    assert_eq!(run.state("A").unwrap(), TaskState::Reported);
    assert!(run.reserve("B").is_err());
    let integration = integration(&a);
    assert!(run.apply_trusted(integration.clone()).is_err());
    apply(&mut run, terminal(&a, "worker-A", WorkerExit::Completed));
    apply(&mut run, integration);
    assert_eq!(run.state("A").unwrap(), TaskState::Integrated);
    assert!(run.reserve("B").is_err());

    let mut invalid = verification(&a);
    invalid.review.reviewer = worker("worker-A").actor;
    assert!(run.apply_trusted(TrustedAction::Verify(invalid)).is_err());
    let mut invalid = verification(&a);
    invalid.review.role = Role::Oracle;
    assert!(run.apply_trusted(TrustedAction::Verify(invalid)).is_err());
    let mut invalid = verification(&a);
    invalid.review.artifact = ArtifactFingerprint::parse(OTHER_DIGEST).unwrap();
    assert!(run.apply_trusted(TrustedAction::Verify(invalid)).is_err());
    let mut invalid = verification(&a);
    invalid.checks[0].artifact = ArtifactFingerprint::parse(OTHER_DIGEST).unwrap();
    assert!(run.apply_trusted(TrustedAction::Verify(invalid)).is_err());
    let mut invalid = verification(&a);
    invalid.checks.pop();
    assert!(run.apply_trusted(TrustedAction::Verify(invalid)).is_err());
    apply(&mut run, TrustedAction::Verify(verification(&a)));
    assert_eq!(run.state("A").unwrap(), TaskState::Verified);
    assert_eq!(run.state("B").unwrap(), TaskState::Ready);
    reserve(&mut run, "B");
}

#[test]
fn trusted_artifacts_require_full_canonical_digests_on_input_and_restore() {
    for invalid in ["HEAD", "refs/heads/main", "abcd012", &DIGEST.to_uppercase()] {
        assert!(ArtifactFingerprint::parse(invalid).is_err());
        assert!(serde_json::from_value::<ArtifactFingerprint>(json!(invalid)).is_err());
    }
    let mut run = run(1, 3, &[], vec![task("A", &[], "a", &[])]);
    let a = integrate_task(&mut run, "A", "worker-A");
    apply(&mut run, TrustedAction::Verify(verification(&a)));

    let checkpoint = serde_json::to_value(run.checkpoint()).unwrap();
    for pointer in [
        "/events/5/kind/trusted/integrate/artifact",
        "/events/6/kind/trusted/verify/checks/0/artifact",
        "/events/6/kind/trusted/verify/review/artifact",
    ] {
        let mut tampered = checkpoint.clone();
        let artifact = tampered.pointer_mut(pointer).unwrap();
        assert_eq!(*artifact, json!(DIGEST));
        *artifact = json!("HEAD");
        assert!(serde_json::from_value::<Checkpoint>(tampered).is_err());
    }
}

#[test]
fn negative_observations_survive_restore_without_unlocking_dependents() {
    for (check, review) in [
        (CheckOutcome::Failed, ReviewOutcome::Accepted),
        (CheckOutcome::NotRun, ReviewOutcome::Accepted),
        (CheckOutcome::Passed, ReviewOutcome::Rejected),
    ] {
        let mut run = run(
            2,
            3,
            &[],
            vec![task("A", &[], "a", &[]), task("B", &["A"], "b", &[])],
        );
        let a = integrate_task(&mut run, "A", "worker-A");
        let mut observed = verification(&a);
        observed.checks[0].outcome = check;
        observed.review.outcome = review;
        let mut invalid = observed.clone();
        invalid.checks[0].evidence.clear();
        let before = run.events().len();
        assert!(run.apply_trusted(TrustedAction::Verify(invalid)).is_err());
        assert_eq!(run.events().len(), before);
        apply(&mut run, TrustedAction::Verify(observed.clone()));
        let event = run.events().last().unwrap();
        assert_eq!(
            event.kind,
            EventKind::Trusted(TrustedAction::Verify(observed))
        );
        let wire = serde_json::to_string(&run.checkpoint()).unwrap();
        let mut restored = Run::restore(
            serde_json::from_str(&wire).unwrap(),
            context(),
            ObjectFormat::Sha1,
        )
        .unwrap();
        assert_eq!(restored.events().last(), Some(event));
        assert_eq!(restored.state("A").unwrap(), TaskState::Integrated);
        assert!(restored.reserve("B").is_err());
        assert!(
            restored
                .apply_trusted(TrustedAction::Verify(verification(&a)))
                .is_err()
        );
        let mut fresh = verification(&a);
        fresh.checks[0].evidence = "fresh-check-output".into();
        fresh.review.evidence = "fresh-review-findings".into();
        apply(
            &mut restored,
            TrustedAction::Recheck {
                supersedes: event.sequence,
                reason: "fresh check and review evidence".into(),
                verification: fresh,
            },
        );
        assert_eq!(restored.state("A").unwrap(), TaskState::Verified);
        assert_eq!(restored.ready(), vec!["B"]);
    }
}

#[test]
fn rechecks_are_bounded_and_same_digest_retry_cannot_bypass_rejection() {
    let mut run = run(1, 3, &[], vec![task("A", &[], "a", &[])]);
    let a = integrate_task(&mut run, "A", "worker-A");
    let mut rejected = verification(&a);
    rejected.review.outcome = ReviewOutcome::Rejected;
    apply(&mut run, TrustedAction::Verify(rejected.clone()));
    let first = run.events().last().unwrap().sequence;
    let recheck = |supersedes, verification| TrustedAction::Recheck {
        supersedes,
        reason: "review supersession".into(),
        verification,
    };
    assert!(
        run.apply_trusted(recheck(first - 1, verification(&a)))
            .is_err()
    );
    assert!(run.apply_trusted(recheck(first, rejected.clone())).is_err());
    rejected.review.evidence = "second-rejection".into();
    apply(&mut run, recheck(first, rejected));
    let second = run.events().last().unwrap().sequence;
    assert!(
        run.apply_trusted(recheck(second, verification(&a)))
            .is_err()
    );

    settle_failure(&mut run, &a);
    apply(&mut run, TrustedAction::Retry("A".into()));
    let retry = integrate_task(&mut run, "A", "worker-B");
    assert!(
        run.apply_trusted(TrustedAction::Verify(verification(&retry)))
            .is_err()
    );
    let mut fresh = verification(&retry);
    fresh.review.evidence = "third-review".into();
    assert!(run.apply_trusted(recheck(first, fresh.clone())).is_err());
    apply(&mut run, recheck(second, fresh));
    assert_eq!(run.state("A").unwrap(), TaskState::Verified);
}

#[test]
fn recovery_replays_validation_and_reconciles_before_redispatch() {
    let mut run = run(
        2,
        3,
        &[],
        vec![task("A", &[], "a", &[]), task("B", &[], "b", &[])],
    );
    let a = reserve(&mut run, "A");
    persist(&mut run, &a);
    apply(&mut run, bind(&a, "worker-A"));
    let wire = serde_json::to_string(&run.checkpoint()).unwrap();
    let mut tampered: Value = serde_json::from_str(&wire).unwrap();
    tampered["events"][0]["sequence"] = json!(2);
    assert!(
        Run::restore(
            serde_json::from_value(tampered).unwrap(),
            context(),
            ObjectFormat::Sha1
        )
        .is_err()
    );
    let mut wrong_context = context();
    wrong_context.backend = "other".into();
    assert!(
        Run::restore(
            serde_json::from_str(&wire).unwrap(),
            wrong_context,
            ObjectFormat::Sha1,
        )
        .is_err()
    );
    let mut restored = Run::restore(
        serde_json::from_str(&wire).unwrap(),
        context(),
        ObjectFormat::Sha1,
    )
    .unwrap();
    assert!(restored.reserve("B").is_err());
    let observation = |handle| TrustedAction::ReconcileActive {
        attempt: a.attempt.clone(),
        worker: worker(handle),
    };
    assert!(restored.apply_trusted(observation("worker-B")).is_err());
    apply(&mut restored, observation("worker-A"));
    reserve(&mut restored, "B");
    assert_eq!(restored.occupied_slots(), 2);
}

#[test]
fn recovery_adopts_a_confirmed_worker_after_the_commit_before_bind_crash_window() {
    let mut run = run(
        2,
        3,
        &[],
        vec![task("A", &[], "a", &[]), task("B", &[], "b", &[])],
    );
    let a = reserve(&mut run, "A");
    let durable = run.checkpoint();
    persist(&mut run, &a);
    apply(&mut run, bind(&a, "worker-A"));

    let mut recovered = Run::restore(durable, context(), ObjectFormat::Sha1).unwrap();
    assert_eq!(recovered.ready(), Vec::<&str>::new());
    assert_eq!(recovered.dispatches(), 1);
    assert!(recovered.reserve("A").is_err());
    assert!(recovered.reserve("B").is_err());
    apply(
        &mut recovered,
        TrustedAction::ReconcileStopped {
            attempt: a.attempt.clone(),
            worker: worker("worker-A"),
            outcome: WorkerExit::Completed,
        },
    );
    assert_eq!(recovered.ready(), vec!["B"]);
    let b = reserve(&mut recovered, "B");
    persist(&mut recovered, &b);
    assert!(recovered.apply_trusted(bind(&b, "worker-A")).is_err());
    recovered
        .report(&worker("worker-A"), report(&a, worker("worker-A")))
        .unwrap();
    assert_eq!(recovered.occupied_slots(), 2);
}

#[test]
fn reservations_follow_shared_scheduler_priority() {
    let mut run = run(
        1,
        3,
        &[],
        vec![
            task("A", &[], "a", &[]),
            task("B", &[], "b", &[]),
            task("C", &["B"], "c", &[]),
        ],
    );
    assert_eq!(run.ready(), vec!["B"]);
    assert!(run.reserve("A").is_err());
    reserve(&mut run, "B");
}

#[test]
fn mode_changes_fit_current_use_and_never_expand_approved_limits() {
    let mut run = run(
        2,
        3,
        &[],
        vec![task("A", &[], "a", &[]), task("B", &[], "b", &[])],
    );
    apply(&mut run, TrustedAction::ChangeMode(Mode::Lite));
    assert_eq!(run.ready(), vec!["A"]);
    let a = reserve(&mut run, "A");
    assert!(run.reserve("B").is_err());
    apply(&mut run, TrustedAction::ChangeMode(Mode::Orchestra));
    let b = reserve(&mut run, "B");
    assert!(
        run.apply_trusted(TrustedAction::ChangeMode(Mode::Lite))
            .is_err()
    );
    for reservation in [&a, &b] {
        apply(
            &mut run,
            TrustedAction::Terminal {
                attempt: reservation.attempt.clone(),
                observation: TerminalObservation::NoWorker,
            },
        );
        settle_failure(&mut run, reservation);
    }
    assert!(
        run.apply_trusted(TrustedAction::ChangeMode(Mode::Lite))
            .is_err()
    );
    apply(&mut run, TrustedAction::Retry("A".into()));
    reserve(&mut run, "A");
    assert!(run.apply_trusted(TrustedAction::Retry("B".into())).is_err());
}

#[test]
fn skipping_a_prerequisite_blocks_transitive_dependents() {
    let mut run = run(
        2,
        3,
        &[],
        vec![
            task("A", &[], "a", &[]),
            task("B", &["A"], "b", &[]),
            task("C", &["B"], "c", &[]),
        ],
    );
    apply(
        &mut run,
        TrustedAction::Skip {
            task: "A".into(),
            evidence: "operator disposition".into(),
        },
    );
    assert_eq!(run.state("A").unwrap(), TaskState::Skipped);
    assert_eq!(run.state("B").unwrap(), TaskState::Blocked);
    assert_eq!(run.state("C").unwrap(), TaskState::Blocked);
    assert!(run.ready().is_empty());
}

#[test]
fn pause_and_cancel_do_not_claim_a_timed_out_worker_has_stopped() {
    let mut run = run(
        2,
        3,
        &[],
        vec![task("A", &[], "a", &[]), task("B", &[], "b", &[])],
    );
    apply(&mut run, TrustedAction::Pause);
    assert!(run.reserve("A").is_err());
    apply(&mut run, TrustedAction::Resume);
    let a = reserve(&mut run, "A");
    persist(&mut run, &a);
    apply(&mut run, bind(&a, "worker-A"));
    apply(&mut run, TrustedAction::Timeout(a.attempt.clone()));
    apply(&mut run, TrustedAction::Cancel);
    assert_eq!(run.state("A").unwrap(), TaskState::Running);
    assert_eq!(run.state("B").unwrap(), TaskState::Cancelled);
    assert_eq!(run.occupied_slots(), 1);
    assert!(run.apply_trusted(TrustedAction::Resume).is_err());
    assert!(
        run.apply_trusted(TrustedAction::SettleFailure {
            attempt: a.attempt.clone(),
            worktree: FailedWorktree::BaselineRestored,
            evidence: "premature".into(),
        })
        .is_err()
    );
    assert!(
        run.apply_trusted(terminal(&a, "worker-B", WorkerExit::Stopped))
            .is_err()
    );
    apply(&mut run, terminal(&a, "worker-A", WorkerExit::Stopped));
    settle_failure(&mut run, &a);
    assert_eq!(run.state("A").unwrap(), TaskState::Cancelled);
    assert_eq!(run.occupied_slots(), 0);
}
