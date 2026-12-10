//! Michael Swarm admission (`docs/design/hermes-swarm.md` §4): which ready
//! tasks may hold a worktree at the same time, in the order `ready` supplies.

use metatron_core::plan::ValidatedPlan;
use metatron_core::routing::swarm::{HoldReason, admit};
use serde_json::{Value, json};

fn task(id: &str, deps: &[&str], writes: &[&str]) -> Value {
    json!({
        "id": id,
        "role": "FORGE",
        "archangel": "MICHAEL",
        "goal": format!("goal {id}"),
        "depends_on": deps,
        "reads": [],
        "writes": writes,
        "checks": ["cargo test"],
        "skills": [],
    })
}

fn plan(tasks: Vec<Value>) -> ValidatedPlan {
    let value = json!({
        "plan_version": 2,
        "mode": "Standard",
        "run_id": "run",
        "max_parallel": 4,
        "max_dispatches": 12,
        "tasks": tasks,
    });
    ValidatedPlan::parse(&value.to_string()).expect("plan fixture parses")
}

fn simple_plan() -> ValidatedPlan {
    plan(vec![
        task("t1", &[], &["src/a.rs"]),
        task("t2", &[], &["src/b.rs"]),
        task("t3", &[], &["src/c.rs"]),
        task("t4", &[], &["src/d.rs"]),
    ])
}

#[test]
fn admits_up_to_capacity_in_the_ready_order() {
    let plan = simple_plan();
    let wave = admit(&plan, &["t1", "t2", "t3", "t4"], &[], &[], 4, 2, 12, 0);

    assert_eq!(wave.admitted(), ["t1", "t2"]);
    assert_eq!(wave.held().len(), 2);
    assert_eq!(wave.held()[0].task(), "t3");
    assert_eq!(wave.held()[0].reason(), HoldReason::Capacity);
    assert_eq!(wave.held()[1].task(), "t4");
}

#[test]
fn target_parallel_below_slots_bounds_the_wave() {
    let plan = simple_plan();
    let wave = admit(&plan, &["t1", "t2", "t3", "t4"], &[], &[], 8, 3, 12, 0);

    assert_eq!(wave.admitted(), ["t1", "t2", "t3"]);
    assert_eq!(wave.held().len(), 1);
    assert_eq!(wave.held()[0].reason(), HoldReason::Capacity);
}

#[test]
fn reserve_reduces_capacity_but_keeps_one_slot() {
    let plan = simple_plan();
    let wave = admit(&plan, &["t1", "t2", "t3"], &[], &[], 3, 3, 12, 1);

    assert_eq!(wave.admitted(), ["t1", "t2"]);
    assert_eq!(wave.held().len(), 1);
    assert_eq!(wave.held()[0].reason(), HoldReason::Capacity);
}

#[test]
fn a_reserve_larger_than_capacity_still_admits_one() {
    let plan = simple_plan();
    let wave = admit(&plan, &["t1", "t2"], &[], &[], 2, 2, 12, 5);

    assert_eq!(wave.admitted(), ["t1"]);
    assert_eq!(wave.held().len(), 1);
    assert_eq!(wave.held()[0].task(), "t2");
    assert_eq!(wave.held()[0].reason(), HoldReason::Capacity);
}

#[test]
fn skips_writes_that_overlap_a_task_in_flight() {
    let plan = plan(vec![
        task("t1", &[], &["src/a.rs"]),
        task("t2", &[], &["src/a.rs"]),
        task("t3", &[], &["src/b.rs"]),
    ]);
    let wave = admit(&plan, &["t2", "t3"], &["t1"], &[], 2, 2, 12, 0);

    assert_eq!(wave.admitted(), ["t3"]);
    assert_eq!(wave.held().len(), 1);
    assert_eq!(wave.held()[0].task(), "t2");
    assert_eq!(wave.held()[0].reason(), HoldReason::OverlappingWrites);
}

#[test]
fn overlapping_writes_use_the_crate_scope_rule() {
    // `scopes_overlap` compares `/`-separated components up to the shorter
    // path, so a directory and a file inside it overlap.
    let plan = plan(vec![
        task("t1", &[], &["src"]),
        task("t2", &[], &["src/nested.rs"]),
    ]);
    let wave = admit(&plan, &["t2"], &["t1"], &[], 2, 2, 12, 0);

    assert!(wave.admitted().is_empty());
    assert_eq!(wave.held()[0].reason(), HoldReason::OverlappingWrites);
}

#[test]
fn skips_an_unverified_dependency() {
    let plan = plan(vec![
        task("t1", &[], &["src/a.rs"]),
        task("t2", &["t1"], &["src/b.rs"]),
        task("t3", &[], &["src/c.rs"]),
    ]);

    let wave = admit(&plan, &["t2", "t3"], &[], &[], 2, 2, 12, 0);
    assert_eq!(wave.admitted(), ["t3"]);
    assert_eq!(wave.held()[0].task(), "t2");
    assert_eq!(wave.held()[0].reason(), HoldReason::UnverifiedDependency);

    let verified = admit(&plan, &["t2", "t3"], &[], &["t1"], 2, 2, 12, 0);
    assert_eq!(verified.admitted(), ["t2", "t3"]);
    assert!(verified.held().is_empty());
}

#[test]
fn records_budget_once_the_dispatch_budget_is_reached() {
    let plan = simple_plan();
    let wave = admit(&plan, &["t1", "t2", "t3"], &[], &[], 4, 4, 1, 0);

    assert_eq!(wave.admitted(), ["t1"]);
    assert_eq!(wave.held().len(), 2);
    for held in wave.held() {
        assert_eq!(held.reason(), HoldReason::Budget);
    }
}

#[test]
fn a_spent_budget_holds_every_candidate() {
    let plan = simple_plan();
    let wave = admit(&plan, &["t1", "t2"], &[], &[], 4, 4, 0, 0);

    assert!(wave.admitted().is_empty());
    assert_eq!(wave.held().len(), 2);
    assert_eq!(wave.held()[0].reason(), HoldReason::Budget);
}

#[test]
fn records_capacity_for_the_rest_of_the_wave() {
    let plan = simple_plan();
    let wave = admit(&plan, &["t1", "t2", "t3", "t4"], &[], &[], 2, 4, 12, 0);

    assert_eq!(wave.admitted(), ["t1", "t2"]);
    assert_eq!(wave.held().len(), 2);
    for held in wave.held() {
        assert_eq!(held.reason(), HoldReason::Capacity);
    }
}

#[test]
fn empty_ready_yields_an_empty_wave() {
    let plan = simple_plan();
    let wave = admit(&plan, &[], &[], &[], 0, 4, 0, 4);

    assert!(wave.admitted().is_empty());
    assert!(wave.held().is_empty());
}

#[test]
fn a_wave_never_includes_a_task_outside_ready() {
    let plan = simple_plan();
    let wave = admit(&plan, &["t2"], &[], &[], 4, 4, 12, 0);

    assert_eq!(wave.admitted(), ["t2"]);
    assert!(wave.held().is_empty());
}

#[test]
fn unknown_ready_ids_are_ignored_entirely() {
    // `Run::ready` never emits an id outside the plan, so the swarm neither
    // admits nor holds an unknown one.
    let plan = simple_plan();
    let wave = admit(&plan, &["ghost", "t1"], &[], &[], 4, 4, 12, 0);

    assert_eq!(wave.admitted(), ["t1"]);
    assert!(wave.held().is_empty());
}

#[test]
fn overlapping_writers_inside_one_wave_are_left_to_the_governor() {
    // §4 step 3 serializes overlap against tasks already in flight. A
    // cross-task overlap inside one wave is the governor's
    // `OverlappingWriters` finding, not an admission refusal.
    let plan = plan(vec![
        task("t1", &[], &["src/shared.rs"]),
        task("t2", &[], &["src/shared.rs"]),
    ]);
    let wave = admit(&plan, &["t1", "t2"], &[], &[], 2, 2, 12, 0);

    assert_eq!(wave.admitted(), ["t1", "t2"]);
    assert!(wave.held().is_empty());
}

#[test]
fn hold_reasons_have_stable_wire_names() {
    assert_eq!(HoldReason::OverlappingWrites.as_str(), "overlapping_writes");
    assert_eq!(
        HoldReason::UnverifiedDependency.as_str(),
        "unverified_dependency"
    );
    assert_eq!(HoldReason::Budget.as_str(), "budget");
    assert_eq!(HoldReason::Capacity.as_str(), "capacity");
}
