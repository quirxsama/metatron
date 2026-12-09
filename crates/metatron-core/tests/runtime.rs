use std::{fs, sync::Barrier, thread};

use metatron_core::{
    lifecycle::{EventKind, ObjectFormat, RunContext, TrustedAction},
    plan::ValidatedPlan,
    runtime::{Runtime, RuntimeError},
    store::{CheckpointStore, StoreError},
};

fn context() -> RunContext {
    RunContext {
        run_id: "run-1".into(),
        backend: "backend-1".into(),
        worktree: "project-1".into(),
    }
}

fn plan() -> ValidatedPlan {
    ValidatedPlan::parse(
        r#"{
            "mode": "Standard", "max_parallel": 2, "max_dispatches": 2,
            "tasks": [
                {"id": "a", "role": "FORGE", "archangel": "MICHAEL", "goal": "a",
                 "depends_on": [], "reads": [], "writes": ["a"], "checks": ["check"], "skills": []},
                {"id": "b", "role": "FORGE", "archangel": "MICHAEL", "goal": "b",
                 "depends_on": [], "reads": [], "writes": ["b"], "checks": ["check"], "skills": []}
            ]
        }"#,
    )
    .unwrap()
}

fn private_dir() -> tempfile::TempDir {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder.tempdir().unwrap()
}

#[test]
fn only_one_competing_reservation_can_commit_at_the_same_revision() {
    let dir = private_dir();
    let path = dir.path();
    Runtime::create(
        CheckpointStore::new(path).unwrap(),
        plan(),
        context(),
        ObjectFormat::Sha1,
    )
    .unwrap();
    let start = Barrier::new(2);
    let results = thread::scope(|scope| {
        let writers = ["a", "b"].map(|task| {
            let start = &start;
            scope.spawn(move || {
                let mut runtime = Runtime::open(
                    CheckpointStore::new(path).unwrap(),
                    context(),
                    ObjectFormat::Sha1,
                );
                start.wait();
                runtime.reserve(0, task)
            })
        });
        writers.map(|writer| writer.join().unwrap())
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(result, Err(RuntimeError::Store(StoreError::Conflict))))
            .count(),
        1
    );
    let fresh = Runtime::open(
        CheckpointStore::new(path).unwrap(),
        context(),
        ObjectFormat::Sha1,
    );
    let snapshot = fresh.snapshot().unwrap();
    assert_eq!(snapshot.revision(), 2);
    assert_eq!(snapshot.run().dispatches(), 1);
    assert_eq!(snapshot.run().unreconciled().len(), 1);
    let committed = &results
        .iter()
        .find_map(|result| result.as_ref().ok())
        .unwrap()
        .value;
    assert!(matches!(
        &snapshot.events()[0].kind,
        EventKind::Reserved(reservation) if reservation == committed
    ));
    assert!(matches!(
        &snapshot.events()[1].kind,
        EventKind::Trusted(TrustedAction::ReservationPersisted(reservation)) if reservation == committed
    ));
}

#[test]
fn live_owner_can_reserve_again_but_fresh_runtime_must_reconcile() {
    let dir = private_dir();
    let path = dir.path();
    let mut live = Runtime::create(
        CheckpointStore::new(path).unwrap(),
        plan(),
        context(),
        ObjectFormat::Sha1,
    )
    .unwrap();
    let a = live.reserve(0, "a").unwrap();
    assert_eq!(a.revision, 2);
    assert!(live.snapshot().unwrap().run().unreconciled().is_empty());
    let mut fresh = Runtime::open(
        CheckpointStore::new(path).unwrap(),
        context(),
        ObjectFormat::Sha1,
    );
    let snapshot = fresh.snapshot().unwrap();
    assert_eq!(snapshot.revision(), 2);
    assert_eq!(snapshot.run().unreconciled(), &([a.value.attempt].into()));
    assert_eq!(snapshot.run().ready(), Vec::<&str>::new());
    assert!(matches!(
        fresh.reserve(2, "b"),
        Err(RuntimeError::Lifecycle(_))
    ));
    assert_eq!(live.reserve(2, "b").unwrap().revision, 4);
}

#[test]
fn rejects_corrupt_event_sequence_and_wrong_observed_context() {
    let dir = private_dir();
    let path = dir.path();
    let mut live = Runtime::create(
        CheckpointStore::new(path).unwrap(),
        plan(),
        context(),
        ObjectFormat::Sha1,
    )
    .unwrap();
    live.reserve(0, "a").unwrap();
    let mut other = context();
    other.backend = "not-the-backend".into();
    assert!(matches!(
        Runtime::open(
            CheckpointStore::new(path).unwrap(),
            other,
            ObjectFormat::Sha1,
        )
        .snapshot(),
        Err(RuntimeError::Lifecycle(_))
    ));

    let file = path.join("checkpoint.json");
    let mut json: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    json["events"][0]["sequence"] = 9.into();
    fs::write(&file, serde_json::to_vec(&json).unwrap()).unwrap();
    let fresh = Runtime::open(
        CheckpointStore::new(path).unwrap(),
        context(),
        ObjectFormat::Sha1,
    );
    assert!(matches!(fresh.snapshot(), Err(RuntimeError::Lifecycle(_))));
    assert!(matches!(
        live.reserve(2, "b"),
        Err(RuntimeError::Lifecycle(_))
    ));
}

#[test]
fn matching_revision_does_not_restore_live_trust_for_a_different_checkpoint() {
    let dir = private_dir();
    let path = dir.path();
    let mut live = Runtime::create(
        CheckpointStore::new(path).unwrap(),
        plan(),
        context(),
        ObjectFormat::Sha1,
    )
    .unwrap();
    let reservation = live.reserve(0, "a").unwrap();
    let file = path.join("checkpoint.json");
    let mut json: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    json["plan"]["objective"] = "changed checkpoint".into();
    fs::write(&file, serde_json::to_vec(&json).unwrap()).unwrap();
    let snapshot = live.snapshot().unwrap();
    assert_eq!(snapshot.revision(), reservation.revision);
    assert_eq!(
        snapshot.run().unreconciled(),
        &[reservation.value.attempt].into()
    );
    assert!(matches!(
        live.reserve(reservation.revision, "b"),
        Err(RuntimeError::Lifecycle(_))
    ));
}

#[test]
fn refuses_to_reserve_when_the_required_verification_would_not_fit() {
    let dir = private_dir();
    let mut plan = plan().plan().clone();
    plan.tasks[0].checks = (0..1000).map(|i| format!("required-check-{i}")).collect();
    let mut runtime = Runtime::create(
        CheckpointStore::new(dir.path()).unwrap(),
        ValidatedPlan::new(plan).unwrap(),
        context(),
        ObjectFormat::Sha1,
    )
    .unwrap();
    assert!(matches!(
        runtime.reserve(0, "a"),
        Err(RuntimeError::Store(StoreError::TooLarge))
    ));
    assert_eq!(runtime.snapshot().unwrap().revision(), 0);
    assert_eq!(runtime.snapshot().unwrap().run().dispatches(), 0);
    assert!(runtime.reserve(0, "b").is_ok());
}
