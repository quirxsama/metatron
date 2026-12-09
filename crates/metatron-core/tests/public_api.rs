//! The CLI, MCP server, SDK adapter and Pro crate live outside this package.
//! This test is compiled as an external crate, so it fails if the host-facing
//! entry points stop being constructible from a downstream consumer.

use metatron_core::{
    lifecycle::{
        ArtifactFingerprint, CheckObservation, CheckOutcome, Integration, ObjectFormat,
        ReviewObservation, ReviewOutcome, RunContext, TaskState, TerminalObservation,
        TrustedAction, Usage, Verification, WorkerExit, WorkerIdentity, WorkerReport,
    },
    plan::{Role, ValidatedPlan},
    runtime::{Attestation, AuthenticatedReport, Runtime},
    store::CheckpointStore,
};

const DIGEST: &str = "0123456789abcdef0123456789abcdef01234567";

fn runtime(directory: &tempfile::TempDir) -> Runtime {
    let store = CheckpointStore::new(directory.path()).unwrap();
    let context = RunContext {
        run_id: "run".into(),
        backend: "backend".into(),
        worktree: "worktree".into(),
    };
    let plan = ValidatedPlan::parse(
        r#"{
          "mode":"Standard","max_parallel":1,"max_dispatches":1,
          "tasks":[
            {"id":"a","role":"FORGE","archangel":"MICHAEL","goal":"a","depends_on":[],
             "reads":[],"writes":["a"],"checks":["tests"],"skills":[]}
          ]
        }"#,
    )
    .unwrap();
    Runtime::create(store, plan, context, ObjectFormat::Sha1).unwrap()
}

#[test]
fn a_downstream_crate_can_drive_a_full_attempt_through_the_public_api() {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::{fs::Permissions, os::unix::fs::PermissionsExt};
        builder.permissions(Permissions::from_mode(0o700));
    }
    let directory = builder.tempdir().unwrap();
    let mut live = runtime(&directory);
    let worker = WorkerIdentity {
        actor: "FORGE".into(),
        handle: "worker-1".into(),
    };

    let reservation = live.reserve(0, "a").unwrap();
    let attempt = reservation.value.attempt.clone();

    let bound = live
        .attest(
            reservation.revision,
            Attestation::from_trusted_driver(TrustedAction::Bind {
                attempt: attempt.clone(),
                worker: worker.clone(),
            }),
        )
        .unwrap();
    let reported = live
        .report(
            bound.revision,
            AuthenticatedReport::new(
                worker.clone(),
                WorkerReport {
                    attempt: attempt.clone(),
                    worker: worker.clone(),
                    artifact: "candidate".into(),
                    usage: Usage::Unknown,
                },
            ),
        )
        .unwrap();
    let terminal = live
        .attest(
            reported.revision,
            Attestation::from_trusted_driver(TrustedAction::Terminal {
                attempt: attempt.clone(),
                observation: TerminalObservation::Worker {
                    worker: worker.clone(),
                    outcome: WorkerExit::Completed,
                },
            }),
        )
        .unwrap();
    let integrated = live
        .attest(
            terminal.revision,
            Attestation::from_trusted_driver(TrustedAction::Integrate(Integration {
                attempt: attempt.clone(),
                candidate: "candidate".into(),
                artifact: ArtifactFingerprint::parse(DIGEST).unwrap(),
                integrator: "integrator".into(),
                evidence: "scope-inspection".into(),
            })),
        )
        .unwrap();
    let verified = live
        .attest(
            integrated.revision,
            Attestation::from_trusted_driver(TrustedAction::Verify(Verification {
                attempt: attempt.clone(),
                checks: vec![CheckObservation {
                    attempt: attempt.clone(),
                    artifact: ArtifactFingerprint::parse(DIGEST).unwrap(),
                    name: "tests".into(),
                    runner: "check-runner".into(),
                    outcome: CheckOutcome::Passed,
                    evidence: "check-output".into(),
                }],
                review: ReviewObservation {
                    attempt: attempt.clone(),
                    artifact: ArtifactFingerprint::parse(DIGEST).unwrap(),
                    reviewer: "reviewer".into(),
                    role: Role::Sentinel,
                    outcome: ReviewOutcome::Accepted,
                    evidence: "review-findings".into(),
                },
            })),
        )
        .unwrap();

    let snapshot = live.snapshot().unwrap();
    assert_eq!(snapshot.revision(), verified.revision);
    assert_eq!(snapshot.run().state("a").unwrap(), TaskState::Verified);
    assert_eq!(snapshot.run().occupied_slots(), 0);
}
