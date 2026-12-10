//! Classifier v1 contract: class is a closed projection of role, complexity is a
//! deterministic score over the validated plan/task with exact basis codes.

use metatron_core::plan::ValidatedPlan;
use metatron_core::routing::{
    CLASSIFIER_VERSION, Complexity, ComplexityBasis, ComplexityTier, TaskClass, TaskProfile,
    classify,
};
use serde_json::{Value, json};

fn task(id: &str, role: &str, archangel: &str) -> Value {
    json!({
        "id": id, "role": role, "archangel": archangel, "goal": "goal",
        "depends_on": [], "reads": [], "writes": [], "checks": ["check"], "skills": []
    })
}

fn classify_plan(risk: Option<&str>, tasks: Vec<Value>) -> Vec<TaskProfile> {
    let mut plan = json!({
        "mode": "Standard",
        "max_parallel": 4,
        "max_dispatches": 12,
        "tasks": tasks,
    });
    if let Some(risk) = risk {
        plan["risk"] = json!(risk);
    }
    let validated = ValidatedPlan::parse(&plan.to_string()).unwrap();
    let plan = validated.plan();
    plan.tasks
        .iter()
        .map(|task| classify(task, plan.risk))
        .collect()
}

fn classify_one(task: Value) -> TaskProfile {
    classify_plan(None, vec![task]).remove(0)
}

/// A single FORGE target after `deps` dependency tasks, with exact vector lengths.
fn complexity_with(
    risk: Option<&str>,
    writes: usize,
    reads: usize,
    deps: usize,
    checks: usize,
) -> Complexity {
    let mut tasks: Vec<Value> = (0..deps)
        .map(|i| task(&format!("D{i}"), "FORGE", "MICHAEL"))
        .collect();
    let depends_on: Vec<String> = (0..deps).map(|i| format!("D{i}")).collect();
    let mut target = task("T", "FORGE", "MICHAEL");
    target["depends_on"] = json!(depends_on);
    target["writes"] = json!(
        (0..writes)
            .map(|i| format!("src/w{i}.rs"))
            .collect::<Vec<_>>()
    );
    target["reads"] = json!(
        (0..reads)
            .map(|i| format!("src/r{i}.rs"))
            .collect::<Vec<_>>()
    );
    target["checks"] = json!((0..checks).map(|i| format!("check{i}")).collect::<Vec<_>>());
    tasks.push(target);
    let profiles = classify_plan(risk, tasks);
    profiles.last().unwrap().complexity().clone()
}

#[test]
fn classifier_version_is_pinned() {
    assert_eq!(CLASSIFIER_VERSION, 1);
}

#[test]
fn class_is_a_closed_projection_of_role() {
    for (role, archangel, class, wire) in [
        ("SCOUT", "URIEL", TaskClass::Research, "research"),
        ("VISIONARY", "JOPHIEL", TaskClass::Design, "design"),
        (
            "ARCHITECT",
            "RAZIEL",
            TaskClass::Architecture,
            "architecture",
        ),
        (
            "FORGE",
            "MICHAEL",
            TaskClass::Implementation,
            "implementation",
        ),
        (
            "ORACLE",
            "GABRIEL",
            TaskClass::RenderedReview,
            "rendered_review",
        ),
        (
            "SENTINEL",
            "RAPHAEL",
            TaskClass::TechnicalReview,
            "technical_review",
        ),
    ] {
        let profile = classify_one(task("T", role, archangel));
        assert_eq!(profile.class(), class, "{role}");
        assert_eq!(profile.class().as_str(), wire, "{role}");
        assert_eq!(TaskClass::from(profile_class_role(role)), class);
    }
}

fn profile_class_role(role: &str) -> metatron_core::plan::Role {
    match role {
        "SCOUT" => metatron_core::plan::Role::Scout,
        "VISIONARY" => metatron_core::plan::Role::Visionary,
        "ARCHITECT" => metatron_core::plan::Role::Architect,
        "FORGE" => metatron_core::plan::Role::Forge,
        "ORACLE" => metatron_core::plan::Role::Oracle,
        "SENTINEL" => metatron_core::plan::Role::Sentinel,
        other => panic!("unknown role {other}"),
    }
}

#[test]
fn risk_thresholds_are_exact() {
    let cases = [
        (None, 0, Vec::new()),
        (Some("low"), 0, Vec::new()),
        (Some("medium"), 1, vec![ComplexityBasis::RiskMedium]),
        (Some("high"), 3, vec![ComplexityBasis::RiskHigh]),
        (Some("critical"), 5, vec![ComplexityBasis::RiskCritical]),
    ];
    for (risk, expected_score, expected_basis) in cases {
        let complexity = complexity_with(risk, 0, 0, 0, 1);
        assert_eq!(complexity.basis(), expected_basis, "{risk:?}");
        assert_eq!(
            complexity.tier(),
            tier_for(expected_score),
            "{risk:?} score {expected_score}"
        );
    }
}

#[test]
fn writes_thresholds_are_exact_and_cap_at_two() {
    // > 2 starts at 3; > 8 starts at 9 and replaces the +1 code with a +2 code.
    for (writes, basis) in [
        (0, None),
        (2, None),
        (3, Some(ComplexityBasis::WritesGt2)),
        (8, Some(ComplexityBasis::WritesGt2)),
        (9, Some(ComplexityBasis::WritesGt8)),
    ] {
        let complexity = complexity_with(None, writes, 0, 0, 1);
        assert_eq!(
            complexity.basis(),
            basis.into_iter().collect::<Vec<_>>(),
            "writes {writes}"
        );
        // A lone writes contribution never reaches `high`: 2 points max.
        assert_ne!(complexity.tier(), ComplexityTier::High, "writes {writes}");
    }
    // 2 + 1 + 1 = 4 would be moderate; a third writes point would be 5 and `high`.
    let complexity = complexity_with(None, 9, 7, 0, 5);
    assert_eq!(complexity.tier(), ComplexityTier::Moderate);
    assert_eq!(
        complexity.basis(),
        [
            ComplexityBasis::WritesGt8,
            ComplexityBasis::ReadsGt6,
            ComplexityBasis::ChecksGt4
        ]
    );
}

#[test]
fn read_dep_and_check_thresholds_are_exact() {
    let cases = [
        (0, 0, 1, Vec::new()),
        (6, 0, 1, Vec::new()),
        (7, 0, 1, vec![ComplexityBasis::ReadsGt6]),
        (0, 4, 1, Vec::new()),
        (0, 5, 1, vec![ComplexityBasis::DepsGt4]),
        (0, 0, 4, Vec::new()),
        (0, 0, 5, vec![ComplexityBasis::ChecksGt4]),
    ];
    for (reads, deps, checks, basis) in cases {
        let complexity = complexity_with(None, 0, reads, deps, checks);
        assert_eq!(
            complexity.basis(),
            basis,
            "reads {reads} deps {deps} checks {checks}"
        );
        assert_eq!(complexity.tier(), ComplexityTier::Low);
    }
}

fn tier_for(score: u32) -> ComplexityTier {
    match score {
        0..=1 => ComplexityTier::Low,
        2..=4 => ComplexityTier::Moderate,
        _ => ComplexityTier::High,
    }
}

#[test]
fn tier_boundaries_are_exact() {
    // score 1 -> low, score 2 -> moderate, score 4 -> moderate, score 5 -> high.
    let cases = [
        (Some("medium"), 0, 0, ComplexityTier::Low),      // 1
        (Some("medium"), 3, 0, ComplexityTier::Moderate), // 1 + 1 = 2
        (Some("high"), 7, 0, ComplexityTier::Moderate),   // 3 + 1 = 4
        (Some("high"), 3, 7, ComplexityTier::High),       // 3 + 1 + 1 = 5
    ];
    for (risk, writes, reads, tier) in cases {
        let complexity = complexity_with(risk, writes, reads, 0, 1);
        assert_eq!(
            complexity.tier(),
            tier,
            "{risk:?} writes {writes} reads {reads}"
        );
    }
}

#[test]
fn basis_is_canonical_and_ordered() {
    let complexity = complexity_with(Some("critical"), 9, 7, 5, 5);
    assert_eq!(
        complexity.basis(),
        [
            ComplexityBasis::RiskCritical,
            ComplexityBasis::WritesGt8,
            ComplexityBasis::ReadsGt6,
            ComplexityBasis::DepsGt4,
            ComplexityBasis::ChecksGt4
        ]
    );
    let wire: Vec<&str> = complexity.basis().iter().map(|b| b.as_str()).collect();
    assert_eq!(
        wire,
        [
            "risk_critical",
            "writes_gt_8",
            "reads_gt_6",
            "deps_gt_4",
            "checks_gt_4"
        ]
    );
    assert_eq!(complexity.tier().as_str(), "high");
    // Every code appears once: `writes_gt_8` subsumes `writes_gt_2`.
    let mut deduped = complexity.basis().to_vec();
    deduped.dedup();
    assert_eq!(deduped.len(), complexity.basis().len());
}

#[test]
fn classification_is_deterministic() {
    let mut target = task("T", "FORGE", "MICHAEL");
    target["writes"] = json!(["src/b.rs", "src/a.rs", "src/c.rs"]);
    target["reads"] = json!(["src/r1.rs", "src/r0.rs"]);
    let first = classify_one(target.clone());
    let second = classify_one(target.clone());
    assert_eq!(first, second);

    // Declaration order inside the plan does not change a task's profile.
    let mut reordered = target.clone();
    reordered["writes"] = json!(["src/c.rs", "src/a.rs", "src/b.rs"]);
    reordered["reads"] = json!(["src/r0.rs", "src/r1.rs"]);
    assert_eq!(first, classify_one(reordered));
}

#[test]
fn absent_and_low_risk_classify_the_same() {
    let absent = complexity_with(None, 3, 0, 0, 1);
    let low = complexity_with(Some("low"), 3, 0, 0, 1);
    assert_eq!(absent, low);
    assert_eq!(absent.tier(), ComplexityTier::Low);
    assert_eq!(absent.basis(), [ComplexityBasis::WritesGt2]);
}
