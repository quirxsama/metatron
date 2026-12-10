use metatron_core::plan::{GovernorCode, GovernorReport, GovernorSeverity, ValidatedPlan};
use serde_json::{Value, json};

fn task(id: &str, goal: &str, writes: &[&str], depends_on: &[&str]) -> Value {
    json!({
        "id": id, "role": "FORGE", "archangel": "MICHAEL",
        "goal": goal, "depends_on": depends_on,
        "reads": [], "writes": writes, "checks": ["Test"], "skills": []
    })
}

fn plan(tasks: Vec<Value>) -> Value {
    json!({"mode": "Standard", "max_parallel": 4, "max_dispatches": 12, "tasks": tasks})
}

fn codes(report: &GovernorReport) -> Vec<GovernorCode> {
    report.findings.iter().map(|finding| finding.code).collect()
}

#[test]
fn governor_reports_excess_checks_without_blocking_the_plan() {
    let mut input = plan(vec![task("implementation", "Build feature", &["src"], &[])]);
    input["tasks"][0]["checks"] = json!(["A", "B", "C", "D", "E", "F", "G"]);
    let validated = ValidatedPlan::parse(&input.to_string()).unwrap();
    let report = serde_json::to_value(validated.governance()).unwrap();
    assert_eq!(
        report["findings"],
        json!([{
            "code": "checks_per_task", "severity": "reject", "measured": 7,
            "limit": 6, "evidence": ["implementation"]
        }])
    );
}

#[test]
fn governor_reports_excess_tasks_and_scouts_in_code_order() {
    let tasks = (1..=6)
        .map(|index| {
            let mut scout = task(
                &format!("scout_{index}"),
                &format!("Explore {index}"),
                &[],
                &[],
            );
            scout["role"] = json!("SCOUT");
            scout["archangel"] = json!("URIEL");
            scout
        })
        .collect();
    let validated = ValidatedPlan::parse(&plan(tasks).to_string()).unwrap();
    let report = serde_json::to_value(validated.governance()).unwrap();
    assert_eq!(
        report["findings"],
        json!([
            {"code": "task_count", "severity": "reject", "measured": 6, "limit": 5, "evidence": []},
            {"code": "scout_task_count", "severity": "reject", "measured": 6, "limit": 2, "evidence": []}
        ])
    );
}

#[test]
fn duplicate_work_is_reported_but_does_not_block_validation() {
    let input = plan(vec![
        task("first", "Implement  The Core", &["src/lib.rs"], &[]),
        task("second", "implement the core", &["src/lib.rs"], &["first"]),
    ]);
    let validated = ValidatedPlan::parse(&input.to_string())
        .expect("the report must not reject a plan that old validation accepted");
    let report = validated.governance();

    assert_eq!(codes(&report), [GovernorCode::DuplicateWork]);
    let finding = &report.findings[0];
    assert_eq!(finding.severity, GovernorSeverity::Reject);
    assert_eq!(finding.measured, 2);
    assert_eq!(finding.limit, 1);
    assert_eq!(finding.evidence, ["first", "second"]);
    assert!(report.rejected());
}

#[test]
fn distinct_goals_or_write_sets_are_not_duplicate_work() {
    let input = plan(vec![
        task("a", "First goal", &["src/lib.rs"], &[]),
        task("b", "Second goal", &["src/lib.rs"], &["a"]),
        task("c", "Second goal", &["src/main.rs"], &["b"]),
    ]);
    let validated = ValidatedPlan::parse(&input.to_string()).unwrap();
    let report = validated.governance();

    assert!(!report.rejected());
    assert!(
        !report
            .findings
            .iter()
            .any(|finding| finding.code == GovernorCode::DuplicateWork)
    );
}

#[test]
fn legitimate_ordered_writers_do_not_warn() {
    // The same scope is written by a chain: each writer is an ancestor of the next.
    let input = plan(vec![
        task("schema", "Add schema", &["src/lib.rs"], &[]),
        task("api", "Add API", &["src/lib.rs"], &["schema"]),
        task("ui", "Add UI", &["src/lib.rs", "src/ui.rs"], &["api"]),
        task("reader", "Read the API", &[], &["ui"]),
    ]);
    let validated = ValidatedPlan::parse(&input.to_string()).unwrap();
    let report = validated.governance();

    assert!(!report.rejected());
    assert!(
        !report
            .findings
            .iter()
            .any(|finding| finding.code == GovernorCode::OverlappingWriters)
    );
}

#[test]
fn unrelated_overlapping_writers_warn_but_do_not_block() {
    let input = plan(vec![
        task(
            "writer",
            "Write the core",
            &["src/lib.rs", "README.md"],
            &[],
        ),
        task("other", "Write documentation", &["src/lib.rs"], &[]),
        task("reader", "Read the core", &[], &[]),
    ]);
    let validated = ValidatedPlan::parse(&input.to_string()).unwrap();
    assert_eq!(
        validated.ready(&[], &[], &["writer", "other"], 4, 4),
        ["writer"],
        "the scheduler must still serialize the overlapping writers"
    );

    let report = validated.governance();
    assert_eq!(codes(&report), [GovernorCode::OverlappingWriters]);
    let finding = &report.findings[0];
    assert_eq!(finding.severity, GovernorSeverity::Warn);
    assert_eq!(
        finding.evidence,
        ["writer", "other", "src/lib.rs", "src/lib.rs"]
    );
    assert!(!report.rejected());
    assert_eq!(report.warnings().count(), 1);
}

#[test]
fn governor_report_is_deterministic_and_code_ordered() {
    let input = plan(vec![
        task("dup_a", "Implement core", &["src/core.rs"], &[]),
        task("dup_b", "implement  core", &["src/core.rs"], &["dup_a"]),
        task("unrelated_a", "Write the API", &["src/api.rs"], &[]),
        task(
            "unrelated_b",
            "Write the client",
            &["src/api.rs", "src/client.rs"],
            &[],
        ),
    ]);
    let validated = ValidatedPlan::parse(&input.to_string()).unwrap();

    let first = validated.governance();
    let second = validated.governance();
    assert_eq!(first, second);
    assert_eq!(
        codes(&first),
        [
            GovernorCode::DuplicateWork,
            GovernorCode::OverlappingWriters,
        ]
    );
    assert_eq!(first.findings[0].evidence, ["dup_a", "dup_b"]);
    assert_eq!(
        first.findings[1].evidence,
        ["unrelated_a", "unrelated_b", "src/api.rs", "src/api.rs"]
    );
    assert_eq!(
        serde_json::to_string(&first).unwrap(),
        serde_json::to_string(&second).unwrap()
    );
}

#[test]
fn report_survives_revalidation_without_changing_validation() {
    let input = plan(vec![
        task("a", "Implement core", &["src/core.rs"], &[]),
        task("b", "Implement core", &["src/core.rs"], &["a"]),
    ]);
    let validated = ValidatedPlan::parse(&input.to_string()).unwrap();
    let revalidated = ValidatedPlan::new(validated.plan().clone()).unwrap();

    assert_eq!(revalidated.governance(), validated.governance());

    let mut invalid = input;
    invalid["tasks"][1]["depends_on"] = json!(["missing"]);
    assert!(
        ValidatedPlan::parse(&invalid.to_string()).is_err(),
        "old graph validation must still run unchanged"
    );
}
