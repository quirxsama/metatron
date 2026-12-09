//! Filesystem scope inspection, structural diff and worktree settlement.
//!
//! These tests assert detection and bookkeeping only. None of them claim that a
//! scope was enforced; the functions under test report and the run records.

use std::fs;
use std::path::Path;

use metatron_core::lifecycle::{
    ArtifactFingerprint, CheckObservation, CheckOutcome, Checkpoint, FailedWorktree, Integration,
    LifecycleError, ObjectFormat, Reservation, ReviewObservation, ReviewOutcome, Run, RunContext,
    TaskState, TerminalObservation, TrustedAction, Usage, Verification, WorkerExit, WorkerIdentity,
    WorkerReport,
};
use metatron_core::plan::{Role, ValidatedPlan};
use metatron_core::worktree::{
    InspectionError, MAX_INSPECTED_SCOPES, MAX_REPORTED_DIFF_PATHS, ScopeDiff, ScopeObservation,
    diff_against_scopes, expand_rename, inspect_scopes,
};
use serde_json::{Value, json};

const DIGEST: &str = "0123456789abcdef0123456789abcdef01234567";
const SHA256_DIGEST: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

fn task(id: &str, writes: &[&str], reads: &[&str]) -> Value {
    json!({
        "id": id, "role": "FORGE", "archangel": "MICHAEL", "goal": "Implement",
        "depends_on": [], "reads": reads, "writes": writes, "checks": ["test", "lint"],
        "skills": []
    })
}

fn scout(id: &str, reads: &[&str]) -> Value {
    json!({
        "id": id, "role": "SCOUT", "archangel": "URIEL", "goal": "Inspect",
        "depends_on": [], "reads": reads, "writes": [], "checks": ["test", "lint"],
        "skills": []
    })
}

fn run(parallel: usize, budget: usize, tasks: Vec<Value>) -> Run {
    run_with_format(ObjectFormat::Sha1, parallel, budget, tasks)
}

fn run_with_format(
    object_format: ObjectFormat,
    parallel: usize,
    budget: usize,
    tasks: Vec<Value>,
) -> Run {
    let plan = ValidatedPlan::parse(
        &json!({
            "mode": "Standard", "run_id": "run-1", "max_parallel": parallel,
            "max_dispatches": budget, "tasks": tasks
        })
        .to_string(),
    )
    .unwrap();
    Run::new(plan, context(), object_format).unwrap()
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

fn reserve(run: &mut Run, id: &str) -> Reservation {
    run.reserve(id).unwrap()
}

fn persist(run: &mut Run, reservation: &Reservation) {
    run.apply_trusted(TrustedAction::ReservationPersisted(reservation.clone()))
        .unwrap();
}

fn settle(
    run: &mut Run,
    reservation: &Reservation,
    worktree: FailedWorktree,
) -> Result<(), LifecycleError> {
    run.apply_trusted(TrustedAction::SettleFailure {
        attempt: reservation.attempt.clone(),
        worktree,
        evidence: "tree-inspection-1".into(),
    })
}

fn failed_without_worker(run: &mut Run, id: &str) -> Reservation {
    let reservation = reserve(run, id);
    persist(run, &reservation);
    run.apply_trusted(TrustedAction::Terminal {
        attempt: reservation.attempt.clone(),
        observation: TerminalObservation::NoWorker,
    })
    .unwrap();
    reservation
}

fn dirty(paths: &[&str]) -> FailedWorktree {
    FailedWorktree::Dirty {
        paths: paths.iter().map(|path| (*path).into()).collect(),
    }
}

fn hold_run() -> Run {
    run(
        4,
        8,
        vec![
            task("a", &["src/a"], &["config/app.toml"]),
            task("b", &["config/app.toml"], &[]),
            task("c", &["other/x"], &[]),
            task("d", &["src/a/child"], &[]),
            task("g", &["unrelated/y"], &[]),
            scout("e", &["config/app.toml"]),
            scout("f", &["other/x"]),
        ],
    )
}

#[test]
fn existing_missing_and_directory_scopes_are_reported() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("present.rs"), b"x").unwrap();
    fs::create_dir(root.path().join("folder")).unwrap();
    let scopes = vec![
        "present.rs".to_string(),
        "absent.rs".into(),
        "folder".into(),
    ];
    assert_eq!(
        inspect_scopes(root.path(), &scopes).unwrap(),
        vec![
            ScopeObservation::RegularFile,
            ScopeObservation::Missing,
            ScopeObservation::Directory,
        ]
    );
}

#[test]
fn dot_is_accepted_as_the_whole_root_sentinel() {
    let root = tempfile::tempdir().unwrap();
    assert_eq!(
        inspect_scopes(root.path(), &[".".to_string()]).unwrap(),
        vec![ScopeObservation::Directory]
    );
}

#[cfg(unix)]
#[test]
fn special_entries_are_not_reported_as_regular_files() {
    use std::os::unix::net::UnixListener;

    let root = tempfile::tempdir().unwrap();
    let listener = UnixListener::bind(root.path().join("sock")).unwrap();
    let observations = inspect_scopes(root.path(), &["sock".to_string()]).unwrap();
    assert_eq!(
        observations[0],
        ScopeObservation::Special { kind: "socket" }
    );
    drop(listener);
}

#[cfg(unix)]
#[test]
fn symlink_escaping_the_run_root_is_reported() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret"), b"x").unwrap();
    symlink(outside.path().join("secret"), root.path().join("link")).unwrap();

    let observations = inspect_scopes(root.path(), &["link".to_string()]).unwrap();
    let canonical = fs::canonicalize(outside.path().join("secret")).unwrap();
    match &observations[0] {
        ScopeObservation::SymlinkEscape { resolved } => {
            assert_eq!(Path::new(resolved), canonical);
        }
        other => panic!("expected an escape, got {other:?}"),
    }
}

#[cfg(unix)]
#[test]
fn in_root_symlink_is_reported_as_a_link_alias() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("real.rs"), b"x").unwrap();
    fs::create_dir(root.path().join("real")).unwrap();
    fs::write(root.path().join("real/file.rs"), b"x").unwrap();
    symlink("real.rs", root.path().join("alias.rs")).unwrap();
    symlink("real", root.path().join("alias")).unwrap();

    let canonical = fs::canonicalize(root.path().join("real.rs")).unwrap();
    let alias = inspect_scopes(root.path(), &["alias.rs".to_string()]).unwrap();
    assert_eq!(
        alias[0],
        ScopeObservation::Symlink {
            resolved: canonical.to_string_lossy().into_owned()
        }
    );
    // A regular leaf reached through an in-root linked directory is still an alias.
    let nested = inspect_scopes(root.path(), &["alias/file.rs".to_string()]).unwrap();
    let canonical = fs::canonicalize(root.path().join("real/file.rs")).unwrap();
    assert_eq!(
        nested[0],
        ScopeObservation::Symlink {
            resolved: canonical.to_string_lossy().into_owned()
        }
    );
}

#[cfg(unix)]
#[test]
fn symlinked_parent_directory_escape_is_reported() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::create_dir(outside.path().join("nested")).unwrap();
    fs::write(outside.path().join("nested/file.rs"), b"x").unwrap();
    symlink(outside.path(), root.path().join("escape")).unwrap();

    let canonical = fs::canonicalize(outside.path().join("nested/file.rs")).unwrap();
    let existing = inspect_scopes(root.path(), &["escape/nested/file.rs".to_string()]).unwrap();
    assert_eq!(
        existing[0],
        ScopeObservation::SymlinkEscape {
            resolved: canonical.to_string_lossy().into_owned()
        }
    );

    // An absent leaf is not "missing" when its parent resolves outside the root.
    let absent = inspect_scopes(root.path(), &["escape/nested/new.rs".to_string()]).unwrap();
    let resolved = fs::canonicalize(outside.path())
        .unwrap()
        .join("nested/new.rs");
    assert_eq!(
        absent[0],
        ScopeObservation::SymlinkEscape {
            resolved: resolved.to_string_lossy().into_owned()
        }
    );
}

#[test]
fn declared_scopes_that_differ_only_by_case_are_ambiguous() {
    let root = tempfile::tempdir().unwrap();
    let scopes = vec!["src/Api".to_string(), "src/api".to_string()];
    assert_eq!(
        inspect_scopes(root.path(), &scopes).unwrap(),
        vec![
            ScopeObservation::AmbiguousCase {
                other: "src/api".into(),
                observed: Box::new(ScopeObservation::Missing),
            },
            ScopeObservation::AmbiguousCase {
                other: "src/Api".into(),
                observed: Box::new(ScopeObservation::Missing),
            },
        ]
    );
}

#[test]
fn inspection_rejects_invalid_and_excessive_scopes() {
    let root = tempfile::tempdir().unwrap();
    assert!(matches!(
        inspect_scopes(root.path(), &["src/../escape".to_string()]),
        Err(InspectionError::InvalidScope { .. })
    ));
    let too_many = vec!["x".to_string(); MAX_INSPECTED_SCOPES + 1];
    assert!(matches!(
        inspect_scopes(root.path(), &too_many),
        Err(InspectionError::TooManyScopes { .. })
    ));
    assert!(matches!(
        inspect_scopes(Path::new("/definitely/not/a/run/root"), &[]),
        Err(InspectionError::Root(_))
    ));
}

#[test]
fn empty_observation_is_in_scope() {
    assert_eq!(
        diff_against_scopes(&["src".to_string()], &[]),
        ScopeDiff::InScope
    );
}

#[test]
fn rename_is_out_of_scope_on_both_sides() {
    let declared = vec!["src/new.rs".to_string()];
    let observed: Vec<String> = expand_rename("src/old.rs", "src/new.rs").into();
    assert_eq!(
        diff_against_scopes(&declared, &observed),
        ScopeDiff::OutOfScope {
            paths: vec!["src/old.rs".into()],
            total: 1,
        }
    );
}

#[test]
fn declared_directories_cover_exact_case_descendants_only() {
    assert_eq!(
        diff_against_scopes(&["src".to_string()], &["src/lib.rs".to_string()]),
        ScopeDiff::InScope
    );
    assert_eq!(
        diff_against_scopes(&["src".to_string()], &["srcfoo/lib.rs".to_string()]),
        ScopeDiff::OutOfScope {
            paths: vec!["srcfoo/lib.rs".into()],
            total: 1,
        }
    );
    assert_eq!(
        diff_against_scopes(&["src/api".to_string()], &["src/API/file.rs".to_string()]),
        ScopeDiff::AmbiguousCase {
            paths: vec!["src/API/file.rs".into()],
            total: 1,
        }
    );
}

#[test]
fn declared_case_aliases_make_the_diff_ambiguous() {
    let declared = vec!["src/Api".to_string(), "src/api".to_string()];
    assert_eq!(
        diff_against_scopes(&declared, &[]),
        ScopeDiff::AmbiguousCase {
            paths: vec!["src/Api".into(), "src/api".into()],
            total: 2,
        }
    );
}

#[test]
fn out_of_scope_paths_are_sorted_deduplicated_and_bounded() {
    let declared = vec!["kept".to_string()];
    let mut observed = vec![
        "z/last".to_string(),
        "a/first".into(),
        "kept/child".into(),
        "a/first".into(),
    ];
    for index in 0..MAX_REPORTED_DIFF_PATHS + 8 {
        observed.push(format!("out/{index:03}"));
    }
    let ScopeDiff::OutOfScope { paths, total } = diff_against_scopes(&declared, &observed) else {
        panic!("expected out-of-scope paths");
    };
    assert_eq!(paths.len(), MAX_REPORTED_DIFF_PATHS);
    // The repeated `a/first` is one distinct path.
    assert_eq!(total, MAX_REPORTED_DIFF_PATHS + 8 + 2);
    assert_eq!(paths[0], "a/first");
    assert_eq!(paths[1], "out/000");
    assert_eq!(
        paths[MAX_REPORTED_DIFF_PATHS - 1],
        format!("out/{:03}", MAX_REPORTED_DIFF_PATHS - 2)
    );
    assert!(!paths.contains(&"kept/child".to_string()));
}

#[test]
fn path_forms_that_cannot_match_a_scope_are_out_of_scope() {
    let declared = vec!["a".to_string()];
    let observed = vec!["/abs".to_string(), "a/../b".into(), "a//b".into()];
    let ScopeDiff::OutOfScope { paths, total } = diff_against_scopes(&declared, &observed) else {
        panic!("expected out-of-scope paths");
    };
    assert_eq!(paths, ["/abs", "a/../b", "a//b"]);
    assert_eq!(total, 3);
}

#[test]
fn the_root_sentinel_still_rejects_forms_that_cannot_name_an_entry() {
    assert_eq!(
        diff_against_scopes(
            &[".".into()],
            &["/abs".into(), "a/../b".into(), "a//b".into()]
        ),
        ScopeDiff::OutOfScope {
            paths: vec!["/abs".into(), "a/../b".into(), "a//b".into()],
            total: 3,
        }
    );
    assert_eq!(
        diff_against_scopes(&[".".into()], &["docs/Türkçe.md".into()]),
        ScopeDiff::InScope
    );
}

#[test]
fn a_declared_directory_covers_legal_names_the_plan_grammar_refuses() {
    assert_eq!(
        diff_against_scopes(&["docs".into()], &["docs/Türkçe.md".into()]),
        ScopeDiff::InScope
    );
    // A glob-looking observation is matched textually, never expanded: it is
    // in scope beneath `docs`, but it does not match a differently named file.
    assert_eq!(
        diff_against_scopes(&["docs".into()], &["docs/*.md".into()]),
        ScopeDiff::InScope
    );
    assert_eq!(
        diff_against_scopes(&["docs/a.md".into()], &["docs/*.md".into()]),
        ScopeDiff::OutOfScope {
            paths: vec!["docs/*.md".into()],
            total: 1,
        }
    );
}

#[test]
fn non_ascii_dirty_evidence_is_retained_and_freezes_its_writer() {
    let mut run = run(
        3,
        6,
        vec![
            task("a", &["src/a"], &[]),
            task("w", &["docs"], &[]),
            task("g", &["unrelated/y"], &[]),
        ],
    );
    let a = failed_without_worker(&mut run, "a");
    settle(
        &mut run,
        &a,
        dirty(&["docs/Türkçe.md", "docs/naïve file.txt", "docs/*.md"]),
    )
    .unwrap();
    assert_eq!(
        run.worktree_hold("a"),
        Some(&dirty(&[
            "docs/Türkçe.md",
            "docs/naïve file.txt",
            "docs/*.md"
        ]))
    );
    assert!(
        run.reserve("w").is_err(),
        "a writer covering the exact dirty path is frozen"
    );
    reserve(&mut run, "g");
}

#[test]
fn settlement_and_release_still_refuse_control_characters() {
    let mut run = hold_run();
    let a = failed_without_worker(&mut run, "a");
    assert!(settle(&mut run, &a, dirty(&["docs/bad\u{7}name"])).is_err());
    assert_eq!(run.worktree_hold("a"), None);

    settle(&mut run, &a, dirty(&["other/x"])).unwrap();
    assert!(
        run.apply_trusted(TrustedAction::ReleaseWorktreeHold {
            task: "a".into(),
            inspected: vec!["docs/bad\u{7}name".into()],
            evidence: "inspection-log-8".into(),
        })
        .is_err()
    );
    assert_eq!(run.worktree_hold("a"), Some(&dirty(&["other/x"])));
}

#[test]
fn release_accepts_legal_names_the_plan_grammar_refuses() {
    let mut run = hold_run();
    let a = failed_without_worker(&mut run, "a");
    settle(&mut run, &a, dirty(&["other/x"])).unwrap();
    run.apply_trusted(TrustedAction::ReleaseWorktreeHold {
        task: "a".into(),
        inspected: vec![
            "docs/Türkçe.md".into(),
            "docs/*.md".into(),
            "con".into(),
            "trailing.dot".into(),
        ],
        evidence: "inspection-log-8".into(),
    })
    .unwrap();
    assert_eq!(run.worktree_hold("a"), None);
    reserve(&mut run, "b");
}

#[test]
fn a_reader_of_a_held_write_is_blocked() {
    let mut run = run(
        3,
        6,
        vec![
            task("a", &["src/a"], &[]),
            scout("r", &["src/a"]),
            scout("s", &["src/other"]),
        ],
    );
    let a = failed_without_worker(&mut run, "a");
    settle(&mut run, &a, dirty(&["other/x"])).unwrap();
    assert!(
        run.reserve("r").is_err(),
        "reading a held write launders untrusted content"
    );
    reserve(&mut run, "s");
}

#[test]
fn dirty_hold_freezes_writes_reads_and_observed_paths() {
    let mut run = hold_run();
    let a = failed_without_worker(&mut run, "a");
    settle(&mut run, &a, dirty(&["other/x"])).unwrap();

    assert_eq!(run.state("a").unwrap(), TaskState::Failed);
    assert_eq!(run.occupied_slots(), 0);
    assert_eq!(run.worktree_hold("a"), Some(&dirty(&["other/x"])));
    // A candidate write into the failed task's declared write is blocked.
    assert!(run.reserve("d").is_err(), "declared write is frozen");
    // A candidate write over a path the failed task only read is blocked.
    assert!(run.reserve("b").is_err(), "declared read is frozen");
    // A candidate write over an observed dirty path is blocked even though it
    // was never declared by the failed task.
    assert!(run.reserve("c").is_err(), "observed dirty path is frozen");
    // A read-only candidate is admitted, including a read of a held read.
    reserve(&mut run, "e");
    // A read-only candidate of an observed dirty path is refused.
    assert!(run.reserve("f").is_err(), "dirty path cannot be read");
    reserve(&mut run, "g");
}

#[test]
fn a_write_less_hold_still_blocks_writers_of_observed_paths() {
    let mut run = run(
        3,
        6,
        vec![
            scout("s", &[]),
            task("w", &["other/x"], &[]),
            scout("r", &[]),
        ],
    );
    let s = failed_without_worker(&mut run, "s");
    settle(&mut run, &s, dirty(&["other/x"])).unwrap();
    assert_eq!(run.worktree_hold("s"), Some(&dirty(&["other/x"])));
    assert!(run.reserve("w").is_err());
    reserve(&mut run, "r");
}

#[test]
fn unknown_settlement_is_a_whole_tree_write_barrier() {
    let mut run = hold_run();
    let a = failed_without_worker(&mut run, "a");
    settle(&mut run, &a, FailedWorktree::Unknown).unwrap();

    for writer in ["b", "c", "d", "g"] {
        assert!(run.reserve(writer).is_err(), "{writer}");
    }
    // Read-only candidates stay admissible: only declared writes are blocked.
    reserve(&mut run, "e");
    reserve(&mut run, "f");
}

#[test]
fn clean_settlements_release_the_frozen_region() {
    for worktree in [FailedWorktree::BaselineRestored, FailedWorktree::Unchanged] {
        let mut run = hold_run();
        let a = failed_without_worker(&mut run, "a");
        settle(&mut run, &a, worktree).unwrap();
        assert_eq!(run.state("a").unwrap(), TaskState::Failed);
        assert_eq!(run.worktree_hold("a"), None);
        reserve(&mut run, "b");
        reserve(&mut run, "c");
    }
}

#[test]
fn dirty_settlement_survives_restore_until_a_structured_release() {
    let mut run = hold_run();
    let a = failed_without_worker(&mut run, "a");
    settle(&mut run, &a, dirty(&["other/x"])).unwrap();

    let wire = serde_json::to_string(&run.checkpoint()).unwrap();
    let mut restored = Run::restore(
        serde_json::from_str(&wire).unwrap(),
        context(),
        ObjectFormat::Sha1,
    )
    .unwrap();
    assert_eq!(restored.worktree_hold("a"), Some(&dirty(&["other/x"])));
    assert!(restored.reserve("b").is_err());

    // Free text alone, an empty path list, and an escaping path are all refused.
    for (inspected, evidence) in [
        (Vec::new(), "looks clean to me"),
        (vec!["src/a".to_string()], " "),
        (vec!["../outside".to_string()], "inspection-log-7"),
        (
            vec!["src/a".to_string(), "src/a".to_string()],
            "inspection-log-7",
        ),
    ] {
        assert!(
            restored
                .apply_trusted(TrustedAction::ReleaseWorktreeHold {
                    task: "a".into(),
                    inspected,
                    evidence: evidence.into(),
                })
                .is_err()
        );
    }
    assert_eq!(restored.worktree_hold("a"), Some(&dirty(&["other/x"])));
    assert!(
        restored
            .apply_trusted(TrustedAction::ReleaseWorktreeHold {
                task: "b".into(),
                inspected: vec!["src/a".into()],
                evidence: "inspection-log-7".into(),
            })
            .is_err(),
        "only a held task can be released"
    );

    restored
        .apply_trusted(TrustedAction::ReleaseWorktreeHold {
            task: "a".into(),
            inspected: vec!["src/a".into(), "config/app.toml".into(), "other/x".into()],
            evidence: "inspection-log-7".into(),
        })
        .unwrap();
    assert_eq!(restored.worktree_hold("a"), None);
    reserve(&mut restored, "b");
    restored
        .apply_trusted(TrustedAction::Retry("a".into()))
        .unwrap();
    assert_eq!(restored.state("a").unwrap(), TaskState::Retrying);
}

#[test]
fn a_second_settlement_is_refused_and_skip_keeps_the_hold() {
    let mut run = hold_run();
    let a = failed_without_worker(&mut run, "a");
    settle(&mut run, &a, dirty(&["other/x"])).unwrap();
    assert!(settle(&mut run, &a, FailedWorktree::Unchanged).is_err());

    run.apply_trusted(TrustedAction::Skip {
        task: "a".into(),
        evidence: "operator disposition".into(),
    })
    .unwrap();
    assert_eq!(run.state("a").unwrap(), TaskState::Skipped);
    assert_eq!(run.worktree_hold("a"), Some(&dirty(&["other/x"])));
    assert!(run.reserve("b").is_err());
}

#[test]
fn cancel_retains_the_hold_until_a_structured_release() {
    let mut run = hold_run();
    let a = failed_without_worker(&mut run, "a");
    settle(&mut run, &a, dirty(&["other/x"])).unwrap();

    run.apply_trusted(TrustedAction::Cancel).unwrap();
    assert_eq!(run.worktree_hold("a"), Some(&dirty(&["other/x"])));
    assert_eq!(run.state("a").unwrap(), TaskState::Failed);

    run.apply_trusted(TrustedAction::ReleaseWorktreeHold {
        task: "a".into(),
        inspected: vec!["other/x".into()],
        evidence: "post-cancel-inspection".into(),
    })
    .unwrap();
    assert_eq!(run.worktree_hold("a"), None);
}

#[test]
fn settlement_rejects_unbounded_or_escaping_dirty_evidence() {
    let mut run = hold_run();
    let a = failed_without_worker(&mut run, "a");
    let before = run.events().len();
    let cases: [Vec<String>; 6] = [
        Vec::new(),
        vec!["src/a".into(), "src/a".into()],
        vec!["/abs".into()],
        vec!["../out".into()],
        (0..33).map(|index| format!("src/{index}.rs")).collect(),
        vec!["x".repeat(257)],
    ];
    for paths in cases {
        assert!(
            settle(&mut run, &a, FailedWorktree::Dirty { paths }).is_err(),
            "malformed dirty evidence must be refused"
        );
    }
    // Nine 256-byte paths exceed the 2048-byte raw total.
    let over: Vec<String> = (0..9)
        .map(|index| format!("{index:02}{}", "y".repeat(254)))
        .collect();
    assert!(over.iter().map(String::len).sum::<usize>() > 2048);
    assert!(
        settle(&mut run, &a, FailedWorktree::Dirty { paths: over }).is_err(),
        "total byte bound must refuse the payload"
    );
    assert_eq!(run.events().len(), before);
    assert_eq!(run.worktree_hold("a"), None);

    // Exactly the 2048-byte raw total is accepted.
    let at_cap: Vec<String> = (0..8)
        .map(|index| format!("{index:02}{}", "y".repeat(254)))
        .collect();
    settle(
        &mut run,
        &a,
        FailedWorktree::Dirty {
            paths: at_cap.clone(),
        },
    )
    .unwrap();
    assert_eq!(
        run.worktree_hold("a"),
        Some(&FailedWorktree::Dirty { paths: at_cap })
    );
}

fn digest_run() -> Run {
    run_with_format(ObjectFormat::Sha1, 2, 4, vec![task("a", &["src/a"], &[])])
}

fn terminal_attempt(run: &mut Run, id: &str, handle: &str) -> Reservation {
    let reservation = reserve(run, id);
    persist(run, &reservation);
    let worker = worker(handle);
    run.apply_trusted(TrustedAction::Bind {
        attempt: reservation.attempt.clone(),
        worker: worker.clone(),
    })
    .unwrap();
    run.report(
        &worker,
        WorkerReport {
            attempt: reservation.attempt.clone(),
            worker: worker.clone(),
            artifact: "candidate".into(),
            usage: Usage::Unknown,
        },
    )
    .unwrap();
    run.apply_trusted(TrustedAction::Terminal {
        attempt: reservation.attempt.clone(),
        observation: TerminalObservation::Worker {
            worker,
            outcome: WorkerExit::Completed,
        },
    })
    .unwrap();
    reservation
}

fn integration(reservation: &Reservation, digest: &str) -> TrustedAction {
    TrustedAction::Integrate(Integration {
        attempt: reservation.attempt.clone(),
        candidate: "candidate".into(),
        artifact: ArtifactFingerprint::parse(digest).unwrap(),
        integrator: "integrator".into(),
        evidence: "scope-inspection".into(),
    })
}

fn verification(reservation: &Reservation, digest: &str) -> Verification {
    let artifact = ArtifactFingerprint::parse(digest).unwrap();
    Verification {
        attempt: reservation.attempt.clone(),
        checks: ["test", "lint"]
            .into_iter()
            .map(|name| CheckObservation {
                attempt: reservation.attempt.clone(),
                artifact: artifact.clone(),
                name: name.into(),
                runner: "check-runner".into(),
                outcome: CheckOutcome::Passed,
                evidence: "check-output".into(),
            })
            .collect(),
        review: ReviewObservation {
            attempt: reservation.attempt.clone(),
            artifact,
            reviewer: "reviewer".into(),
            role: Role::Sentinel,
            outcome: ReviewOutcome::Accepted,
            evidence: "review-findings".into(),
        },
    }
}

#[test]
fn digest_format_binding_refuses_mismatch() {
    let mut run = digest_run();
    assert_eq!(run.object_format(), ObjectFormat::Sha1);
    let a = terminal_attempt(&mut run, "a", "worker-a");
    assert!(run.apply_trusted(integration(&a, SHA256_DIGEST)).is_err());
    assert_eq!(run.state("a").unwrap(), TaskState::Reported);
    run.apply_trusted(integration(&a, DIGEST)).unwrap();
    assert_eq!(run.state("a").unwrap(), TaskState::Integrated);
    assert!(
        run.apply_trusted(TrustedAction::Verify(verification(&a, SHA256_DIGEST)))
            .is_err()
    );
    run.apply_trusted(TrustedAction::Verify(verification(&a, DIGEST)))
        .unwrap();
    assert_eq!(run.state("a").unwrap(), TaskState::Verified);
}

#[test]
fn a_sha256_run_refuses_sha1_digests() {
    let mut run = run_with_format(ObjectFormat::Sha256, 2, 4, vec![task("a", &["src/a"], &[])]);
    let a = terminal_attempt(&mut run, "a", "worker-a");
    assert!(run.apply_trusted(integration(&a, DIGEST)).is_err());
    run.apply_trusted(integration(&a, SHA256_DIGEST)).unwrap();
    assert!(
        run.apply_trusted(TrustedAction::Verify(verification(&a, DIGEST)))
            .is_err()
    );
}

#[test]
fn recheck_refuses_a_wrong_length_digest() {
    let mut run = digest_run();
    let a = terminal_attempt(&mut run, "a", "worker-a");
    run.apply_trusted(integration(&a, DIGEST)).unwrap();
    let mut rejected = verification(&a, DIGEST);
    rejected.review.outcome = ReviewOutcome::Rejected;
    run.apply_trusted(TrustedAction::Verify(rejected)).unwrap();
    let negative = run.events().last().unwrap().sequence;

    let mut wrong = verification(&a, SHA256_DIGEST);
    wrong.review.evidence = "second-review".into();
    assert!(
        run.apply_trusted(TrustedAction::Recheck {
            supersedes: negative,
            reason: "wrong digest".into(),
            verification: wrong,
        })
        .is_err()
    );

    let mut fresh = verification(&a, DIGEST);
    fresh.review.evidence = "second-review".into();
    run.apply_trusted(TrustedAction::Recheck {
        supersedes: negative,
        reason: "fresh review evidence".into(),
        verification: fresh,
    })
    .unwrap();
    assert_eq!(run.state("a").unwrap(), TaskState::Verified);
}

#[test]
fn restore_rejects_a_bound_format_mismatch() {
    let mut run = digest_run();
    let a = terminal_attempt(&mut run, "a", "worker-a");
    run.apply_trusted(integration(&a, DIGEST)).unwrap();
    let wire = serde_json::to_string(&run.checkpoint()).unwrap();

    let mut tampered: Value = serde_json::from_str(&wire).unwrap();
    let artifact = tampered
        .pointer_mut("/events/5/kind/trusted/integrate/artifact")
        .unwrap();
    assert_eq!(*artifact, json!(DIGEST));
    *artifact = json!(SHA256_DIGEST);

    // Checkpoint v1 does not carry the format, so decoding is lenient; replay
    // re-checks every artifact against the runtime-attested format.
    let checkpoint: Checkpoint = serde_json::from_value(tampered).unwrap();
    assert!(Run::restore(checkpoint, context(), ObjectFormat::Sha1).is_err());
    assert!(
        Run::restore(
            serde_json::from_str(&wire).unwrap(),
            context(),
            ObjectFormat::Sha1
        )
        .is_ok()
    );
}

#[test]
fn legacy_fingerprint_parsing_is_lenient_for_checkpoint_v1() {
    assert!(ArtifactFingerprint::parse(DIGEST).is_ok());
    assert!(ArtifactFingerprint::parse(SHA256_DIGEST).is_ok());
    assert!(ArtifactFingerprint::parse_bound(DIGEST, ObjectFormat::Sha1).is_ok());
    assert!(ArtifactFingerprint::parse_bound(SHA256_DIGEST, ObjectFormat::Sha1).is_err());
    assert!(ArtifactFingerprint::parse_bound(DIGEST, ObjectFormat::Sha256).is_err());
    assert!(ArtifactFingerprint::parse_bound(SHA256_DIGEST, ObjectFormat::Sha256).is_ok());
}
