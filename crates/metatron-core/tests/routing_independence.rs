//! Dependency-closure independence (§3.3 step 8): which reviewer models a task
//! may use given the models its authors already hold.

use metatron_core::plan::{Role, ValidatedPlan};
use metatron_core::routing::independence::{AuthorChain, CODE_FAMILY_UNKNOWN, exclusions};
use metatron_core::routing::preset::{
    CostTier, Family, FamilySource, IndependenceMode, Model, Preset,
};
use serde_json::{Value, json};

fn preset(models: &[(&str, Option<&str>)]) -> Preset {
    let mut value = json!({
        "preset_version": 1,
        "preset_id": "p",
        "selection_mode": "preferred",
        "unknown_capability_policy": "allow_unknown",
        "fallback": {
            "on_route_failure": "next_fallback",
            "on_attempt_failure": "retry_same",
            "max_fallbacks": 2,
            "max_escalations": 1
        },
        "spend": {
            "max_dispatches": 12,
            "max_cost_tier": "premium"
        },
        "models": [],
        "routes": [{
            "route_id": "forge",
            "role": "FORGE",
            "primary": models[0].0,
        }],
    });
    let declared: Vec<Value> = models
        .iter()
        .map(|(id, family)| {
            json!({
                "id": id,
                "provider": "opencode",
                "model": format!("host-{id}"),
                "cost_tier": "standard",
                "family": family.map(|value| json!({
                    "value": value,
                    "source": "operator_declared"
                })),
            })
        })
        .collect();
    value["models"] = Value::Array(declared);
    Preset::parse(&value.to_string()).expect("preset")
}

fn model_of(preset: &Preset, id: &str) -> Model {
    preset.model(id).expect("declared model").clone()
}

fn plan(edges: &[(&str, &[&str])]) -> ValidatedPlan {
    let tasks: Vec<Value> = edges
        .iter()
        .map(|(id, deps)| {
            json!({
                "id": id,
                "role": "FORGE",
                "archangel": "MICHAEL",
                "goal": format!("goal {id}"),
                "depends_on": deps,
                "reads": [],
                "writes": [format!("src/{id}.rs")],
                "checks": ["tests"],
                "skills": [],
            })
        })
        .collect();
    let value = json!({
        "plan_version": 2,
        "mode": "Standard",
        "run_id": "run",
        "max_parallel": 2,
        "max_dispatches": 8,
        "tasks": tasks,
    });
    ValidatedPlan::parse(&value.to_string()).expect("plan")
}

fn chain(task: &str, mode: IndependenceMode, models: &[&str]) -> AuthorChain {
    AuthorChain::new(task, mode, models.iter().map(|id| id.to_string()).collect())
}

#[test]
fn identity_only_never_excludes_anything() {
    let preset = preset(&[("a", Some("fam")), ("b", Some("fam"))]);
    let plan = plan(&[("t1", &[]), ("t2", &["t1"])]);
    let chains = [
        chain("t1", IndependenceMode::IdentityOnly, &["a"]),
        chain("t2", IndependenceMode::IdentityOnly, &["b"]),
    ];

    let result = exclusions(&plan, &preset, &chains).expect("no refusal");
    assert_eq!(result.len(), 2);
    for task in &result {
        assert_eq!(task.excluded_models().count(), 0, "{task:?}");
        assert_eq!(task.excluded_families().count(), 0, "{task:?}");
    }
    assert!(result[1].permits("b", Some("fam")));
}

#[test]
fn distinct_model_excludes_author_chain_models() {
    let preset = preset(&[("a1", None), ("a2", None), ("b", None)]);
    let plan = plan(&[("t1", &[]), ("t2", &["t1"])]);
    let chains = [
        chain("t1", IndependenceMode::IdentityOnly, &["a1", "a2"]),
        chain("t2", IndependenceMode::DistinctModel, &["b"]),
    ];

    let result = exclusions(&plan, &preset, &chains).expect("no refusal");
    let reviewer = &result[1];
    assert_eq!(reviewer.authors(), ["t1"]);
    let excluded: Vec<&str> = reviewer.excluded_models().collect();
    assert_eq!(excluded, ["a1", "a2"]);
    assert!(!reviewer.permits("a1", None));
    assert!(!reviewer.permits("a2", None));
    assert!(reviewer.permits("b", None));
}

#[test]
fn exclusions_follow_the_transitive_dependency_closure() {
    let preset = preset(&[("a", None), ("b", None), ("c", None)]);
    let plan = plan(&[("t1", &[]), ("t2", &["t1"]), ("t3", &["t2"])]);
    let chains = [
        chain("t1", IndependenceMode::IdentityOnly, &["a"]),
        chain("t2", IndependenceMode::IdentityOnly, &["b"]),
        chain("t3", IndependenceMode::DistinctModel, &["c"]),
    ];

    let result = exclusions(&plan, &preset, &chains).expect("no refusal");
    assert_eq!(result[2].authors(), ["t1", "t2"]);
    let mut excluded: Vec<&str> = result[2].excluded_models().collect();
    excluded.sort_unstable();
    assert_eq!(excluded, ["a", "b"]);
}

#[test]
fn diamond_dependencies_are_visited_once() {
    let preset = preset(&[("a", None), ("b", None), ("r", None)]);
    let plan = plan(&[
        ("t1", &[]),
        ("t2", &["t1"]),
        ("t3", &["t1"]),
        ("t4", &["t2", "t3"]),
    ]);
    let chains = [
        chain("t1", IndependenceMode::IdentityOnly, &["a"]),
        chain("t2", IndependenceMode::IdentityOnly, &["b"]),
        chain("t3", IndependenceMode::IdentityOnly, &["b"]),
        chain("t4", IndependenceMode::DistinctModel, &["r"]),
    ];

    let result = exclusions(&plan, &preset, &chains).expect("no refusal");
    assert_eq!(result[3].authors(), ["t1", "t2", "t3"]);
    let mut excluded: Vec<&str> = result[3].excluded_models().collect();
    excluded.sort_unstable();
    assert_eq!(excluded, ["a", "b"]);
}

#[test]
fn distinct_family_excludes_declared_author_families() {
    let preset = preset(&[
        ("a", Some("fam-a")),
        ("b", Some("fam-b")),
        ("c", Some("fam-c")),
    ]);
    let plan = plan(&[("t1", &[]), ("t2", &["t1"])]);
    let chains = [
        chain("t1", IndependenceMode::IdentityOnly, &["a"]),
        chain("t2", IndependenceMode::DistinctFamily, &["b"]),
    ];

    let result = exclusions(&plan, &preset, &chains).expect("no refusal");
    let reviewer = &result[1];
    let families: Vec<&str> = reviewer.excluded_families().collect();
    assert_eq!(families, ["fam-a"]);
    assert!(!reviewer.permits("b", Some("fam-a")));
    assert!(reviewer.permits("c", Some("fam-c")));
}

#[test]
fn distinct_family_refuses_when_an_author_family_is_unknown() {
    let preset = preset(&[("a", None), ("b", Some("fam-b"))]);
    let plan = plan(&[("t1", &[]), ("t2", &["t1"])]);
    let chains = [
        chain("t1", IndependenceMode::IdentityOnly, &["a"]),
        chain("t2", IndependenceMode::DistinctFamily, &["b"]),
    ];

    let error = exclusions(&plan, &preset, &chains).expect_err("refused");
    assert_eq!(error.code(), CODE_FAMILY_UNKNOWN);
    assert_eq!(error.task(), Some("t2"));
    assert!(error.message().contains('a'), "{}", error.message());
}

#[test]
fn distinct_family_does_not_permit_an_unproven_reviewer_family() {
    let preset = preset(&[("a", Some("fam-a")), ("b", None)]);
    let plan = plan(&[("t1", &[]), ("t2", &["t1"])]);
    let chains = [
        chain("t1", IndependenceMode::IdentityOnly, &["a"]),
        chain("t2", IndependenceMode::DistinctFamily, &["b"]),
    ];

    let result = exclusions(&plan, &preset, &chains).expect("no refusal");
    assert!(
        !result[1].permits("b", None),
        "an unknown candidate family cannot prove distinctness"
    );
}

#[test]
fn a_task_without_dependencies_excludes_nothing() {
    let preset = preset(&[("a", Some("fam"))]);
    let plan = plan(&[("t1", &[])]);
    let chains = [chain("t1", IndependenceMode::DistinctModel, &["a"])];

    let result = exclusions(&plan, &preset, &chains).expect("no refusal");
    assert_eq!(result[0].authors().len(), 0);
    assert!(result[0].permits("a", Some("fam")));
}

#[test]
fn model_of_a_chain_ref_round_trips_to_its_family() {
    let preset = preset(&[("a", Some("fam-a"))]);
    assert_eq!(
        model_of(&preset, "a").family().map(Family::value),
        Some("fam-a")
    );
    assert_eq!(CostTier::Standard, model_of(&preset, "a").cost_tier());
    assert_eq!(
        model_of(&preset, "a").family().map(Family::source),
        Some(FamilySource::OperatorDeclared)
    );
    assert_eq!(Role::Forge, Role::Forge);
}
