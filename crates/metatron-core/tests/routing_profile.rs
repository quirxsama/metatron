//! Hermes profiles (`docs/design/hermes-swarm.md` §2, §3): the three named
//! bundles resolve to their §3 numbers, and every compile refusal is reachable
//! with its stable wire code.

use std::str::FromStr;

use metatron_core::plan::{Archangel, Risk, Role, Task, ValidatedPlan};
use metatron_core::routing::TaskClass;
use metatron_core::routing::preset::{IndependenceMode, Preset, SelectionMode};
use metatron_core::routing::profile::{HermesProfile, ProfileSpec, resolve, resolve_spec};
use serde_json::{Value, json};

fn task(id: &str, role: &str, deps: &[&str], writes: &[&str], checks: &[&str]) -> Value {
    let archangel = match role {
        "SCOUT" => "URIEL",
        "VISIONARY" => "JOPHIEL",
        "ARCHITECT" => "RAZIEL",
        "FORGE" => "MICHAEL",
        "ORACLE" => "GABRIEL",
        "SENTINEL" => "RAPHAEL",
        other => panic!("unknown role {other}"),
    };
    json!({
        "id": id,
        "role": role,
        "archangel": archangel,
        "goal": format!("goal {id}"),
        "depends_on": deps,
        "reads": [],
        "writes": writes,
        "checks": checks,
        "skills": [],
    })
}

fn plan(
    mode: &str,
    max_parallel: usize,
    max_dispatches: usize,
    risk: Option<&str>,
    tasks: Vec<Value>,
) -> ValidatedPlan {
    let mut value = json!({
        "plan_version": 2,
        "mode": mode,
        "run_id": "run",
        "max_parallel": max_parallel,
        "max_dispatches": max_dispatches,
        "tasks": tasks,
    });
    if let Some(risk) = risk {
        value["risk"] = json!(risk);
    }
    ValidatedPlan::parse(&value.to_string()).expect("plan fixture parses")
}

/// One preset with a single FORGE route; `independence` is the route's own
/// declaration, which `preset.rs` validates document-locally.
fn preset(
    selection_mode: &str,
    independence: &str,
    max_fallbacks: usize,
    max_escalations: usize,
) -> Preset {
    let value = json!({
        "preset_version": 1,
        "preset_id": "profile",
        "selection_mode": selection_mode,
        "unknown_capability_policy": "allow_unknown",
        "fallback": {
            "on_route_failure": "next_fallback",
            "on_attempt_failure": "retry_same",
            "max_fallbacks": max_fallbacks,
            "max_escalations": max_escalations
        },
        "spend": {},
        "models": [{
            "id": "reviewer",
            "provider": "opencode",
            "model": "host-reviewer",
            "cost_tier": "standard",
            "family": { "value": "fam", "source": "operator_declared" }
        }],
        "routes": [{
            "route_id": "forge",
            "role": "FORGE",
            "primary": "reviewer",
            "independence": independence
        }],
    });
    Preset::parse(&value.to_string()).expect("preset fixture parses")
}

fn lightning_plan() -> ValidatedPlan {
    plan(
        "Standard",
        2,
        6,
        Some("low"),
        vec![
            task("t1", "FORGE", &[], &["src/a.rs"], &["cargo test"]),
            task("t2", "FORGE", &["t1"], &["src/b.rs"], &["cargo test"]),
        ],
    )
}

fn turbo_plan() -> ValidatedPlan {
    plan(
        "Orchestra",
        6,
        24,
        Some("medium"),
        vec![
            task("t1", "FORGE", &[], &["src/a.rs"], &["cargo test"]),
            task("t2", "FORGE", &["t1"], &["src/b.rs"], &["cargo test"]),
        ],
    )
}

fn extreme_plan(risk: &str) -> ValidatedPlan {
    plan(
        "Orchestra",
        10,
        40,
        Some(risk),
        vec![
            task("t1", "FORGE", &[], &["src/a.rs"], &["cargo test"]),
            task("t2", "FORGE", &["t1"], &["src/b.rs"], &["cargo test"]),
        ],
    )
}

fn bare_task(id: &str, role: Role, archangel: Archangel, checks: &[&str]) -> Task {
    Task {
        id: id.to_string(),
        role,
        archangel,
        goal: format!("goal {id}"),
        non_goals: Vec::new(),
        depends_on: Vec::new(),
        reads: Vec::new(),
        writes: Vec::new(),
        checks: checks.iter().map(|check| check.to_string()).collect(),
        skills: Vec::new(),
        approvals: Vec::new(),
        stop_conditions: Vec::new(),
    }
}

#[test]
fn profile_names_round_trip() {
    for (name, profile) in [
        ("lightning_fast", HermesProfile::LightningFast),
        ("turbo", HermesProfile::Turbo),
        ("extreme", HermesProfile::Extreme),
    ] {
        assert_eq!(profile.as_str(), name);
        assert_eq!(
            HermesProfile::from_str(name).expect("known profile"),
            profile
        );
    }
    assert_eq!(
        HermesProfile::from_str("warp")
            .expect_err("unknown profile")
            .code(),
        "routing.profile.unknown"
    );
}

#[test]
fn lightning_fast_resolves_to_the_design_numbers() {
    let resolved = resolve(
        HermesProfile::LightningFast,
        &lightning_plan(),
        &preset("preferred", "identity_only", 1, 1),
    )
    .expect("Lightning Fast resolves");

    assert_eq!(resolved.profile(), HermesProfile::LightningFast);
    assert_eq!(resolved.target_parallel(), 2);
    assert_eq!(resolved.dispatch_budget(), 6);
    assert_eq!(resolved.max_fallbacks(), 1);
    assert_eq!(resolved.max_escalations(), 1);
    assert_eq!(resolved.selection_mode(), SelectionMode::Preferred);
    assert_eq!(
        resolved.required_independence(),
        IndependenceMode::IdentityOnly
    );
    assert_eq!(resolved.plan_risk(), Some(Risk::Low));
}

#[test]
fn turbo_resolves_to_the_design_numbers() {
    let resolved = resolve(
        HermesProfile::Turbo,
        &turbo_plan(),
        &preset("preferred", "distinct_model", 2, 1),
    )
    .expect("Turbo resolves");

    assert_eq!(resolved.profile(), HermesProfile::Turbo);
    assert_eq!(resolved.target_parallel(), 6);
    assert_eq!(resolved.dispatch_budget(), 24);
    assert_eq!(resolved.max_fallbacks(), 2);
    assert_eq!(resolved.max_escalations(), 1);
    assert_eq!(
        resolved.required_independence(),
        IndependenceMode::DistinctModel
    );
}

#[test]
fn extreme_resolves_to_the_design_numbers() {
    let resolved = resolve(
        HermesProfile::Extreme,
        &extreme_plan("medium"),
        &preset("preferred", "distinct_model", 3, 1),
    )
    .expect("Extreme resolves");

    assert_eq!(resolved.profile(), HermesProfile::Extreme);
    assert_eq!(resolved.target_parallel(), 10);
    assert_eq!(resolved.dispatch_budget(), 40);
    assert_eq!(resolved.max_fallbacks(), 3);
    assert_eq!(resolved.max_escalations(), 1);
    assert_eq!(
        resolved.required_independence(),
        IndependenceMode::DistinctModel
    );
}

#[test]
fn refuses_a_parallel_target_above_the_mode_ceiling() {
    let plan = plan(
        "Lite",
        1,
        1,
        Some("low"),
        vec![task("t1", "FORGE", &[], &["src/a.rs"], &["cargo test"])],
    );
    let error = resolve(
        HermesProfile::LightningFast,
        &plan,
        &preset("preferred", "identity_only", 1, 1),
    )
    .expect_err("2 > Lite's parallel ceiling of 1");

    assert_eq!(error.code(), "routing.profile.parallel_ceiling");
}

#[test]
fn refuses_a_dispatch_budget_above_the_mode_ceiling() {
    // §3 fixes Turbo's budget at 24, which is inside Orchestra's 40, so the
    // ceiling refusal is reached with a custom spec (the §3 note calls the
    // numbers operator-tunable) rather than the shipped constant.
    let spec = ProfileSpec::of(HermesProfile::Turbo).with_dispatch_budget(41);
    let error = resolve_spec(
        &spec,
        &extreme_plan("medium"),
        &preset("preferred", "distinct_model", 3, 1),
    )
    .expect_err("41 > Orchestra's dispatch ceiling of 40");

    assert_eq!(error.code(), "routing.profile.dispatch_ceiling");
}

#[test]
fn refuses_a_dispatch_budget_above_the_plan() {
    let plan = plan(
        "Orchestra",
        6,
        12,
        Some("medium"),
        vec![task("t1", "FORGE", &[], &["src/a.rs"], &["cargo test"])],
    );
    let error = resolve(
        HermesProfile::Turbo,
        &plan,
        &preset("preferred", "distinct_model", 2, 1),
    )
    .expect_err("24 > the plan's 12 dispatches");

    assert_eq!(error.code(), "routing.profile.dispatch_plan");
}

#[test]
fn refuses_a_fallback_cap_above_the_preset() {
    let error = resolve(
        HermesProfile::LightningFast,
        &lightning_plan(),
        &preset("preferred", "identity_only", 0, 1),
    )
    .expect_err("the profile wants 1 fallback and the preset allows 0");

    assert_eq!(error.code(), "routing.profile.fallback_widened");
}

#[test]
fn refuses_an_escalation_cap_above_the_preset() {
    let error = resolve(
        HermesProfile::LightningFast,
        &lightning_plan(),
        &preset("preferred", "identity_only", 1, 0),
    )
    .expect_err("the profile wants 1 escalation and the preset allows 0");

    assert_eq!(error.code(), "routing.profile.fallback_widened");
}

#[test]
fn lightning_fast_refuses_adaptive_selection() {
    let fast = ProfileSpec::of(HermesProfile::LightningFast);
    let error = fast
        .permits_selection(SelectionMode::Adaptive)
        .expect_err("Lightning Fast is preferred only");

    assert_eq!(error.code(), "routing.profile.selection_mode");
    assert!(fast.permits_selection(SelectionMode::Preferred).is_ok());
    assert!(fast.permits_selection(SelectionMode::Locked).is_ok());
    assert!(
        ProfileSpec::of(HermesProfile::Turbo)
            .permits_selection(SelectionMode::Adaptive)
            .is_ok()
    );
    assert!(
        ProfileSpec::of(HermesProfile::Extreme)
            .permits_selection(SelectionMode::Adaptive)
            .is_ok()
    );
}

#[test]
fn lightning_fast_resolves_identity_only_at_low_risk() {
    for risk in [None, Some("low")] {
        let plan = plan(
            "Standard",
            2,
            6,
            risk,
            vec![task("t1", "FORGE", &[], &["src/a.rs"], &["cargo test"])],
        );
        let resolved = resolve(
            HermesProfile::LightningFast,
            &plan,
            &preset("preferred", "identity_only", 1, 1),
        )
        .expect("identity_only is permitted at low or absent risk");
        assert_eq!(
            resolved.required_independence(),
            IndependenceMode::IdentityOnly
        );
    }
}

#[test]
fn lightning_fast_refuses_identity_only_above_low_risk() {
    let plan = plan(
        "Standard",
        2,
        6,
        Some("high"),
        vec![task("t1", "FORGE", &[], &["src/a.rs"], &["cargo test"])],
    );
    let error = resolve(
        HermesProfile::LightningFast,
        &plan,
        &preset("preferred", "identity_only", 1, 1),
    )
    .expect_err("identity_only is refused above Low (§3.1)");

    assert_eq!(error.code(), "routing.profile.independence_weaker");
}

#[test]
fn turbo_refuses_a_preset_that_declares_identity_only() {
    let error = resolve(
        HermesProfile::Turbo,
        &turbo_plan(),
        &preset("preferred", "identity_only", 2, 1),
    )
    .expect_err("Turbo requires distinct_model (§3.2)");

    assert_eq!(error.code(), "routing.profile.independence_weaker");
}

#[test]
fn extreme_requires_distinct_family_at_critical_risk() {
    let plan = extreme_plan("critical");
    let error = resolve(
        HermesProfile::Extreme,
        &plan,
        &preset("preferred", "distinct_model", 3, 1),
    )
    .expect_err("Critical risk requires distinct_family (§3.3)");
    assert_eq!(error.code(), "routing.profile.independence_weaker");

    let resolved = resolve(
        HermesProfile::Extreme,
        &plan,
        &preset("preferred", "distinct_family", 3, 1),
    )
    .expect("distinct_family satisfies Extreme at Critical risk");
    assert_eq!(
        resolved.required_independence(),
        IndependenceMode::DistinctFamily
    );
}

#[test]
fn refuses_to_drop_a_mandatory_review_when_a_task_has_no_checks() {
    // `ValidatedPlan` requires at least one check per task, so this refusal can
    // never be reached through `resolve`; the rule is public on the spec so it
    // stays reachable and testable ("Fast is fewer round trips, never less
    // evidence", §2 invariant 2).
    let sentinel = bare_task("sentinel", Role::Sentinel, Archangel::Raphael, &[]);
    let error = ProfileSpec::of(HermesProfile::LightningFast)
        .check_review_gate(&sentinel, Some(Risk::Low))
        .expect_err("a reviewed class may not declare zero checks");
    assert_eq!(error.code(), "routing.profile.review_gate");
    assert_eq!(error.task(), Some("sentinel"));

    let forge = bare_task("forge", Role::Forge, Archangel::Michael, &[]);
    assert!(
        ProfileSpec::of(HermesProfile::LightningFast)
            .check_review_gate(&forge, Some(Risk::Low))
            .is_ok()
    );
}

#[test]
fn resolved_profile_reports_the_review_gate() {
    let resolved = resolve(
        HermesProfile::Turbo,
        &turbo_plan(),
        &preset("preferred", "distinct_model", 2, 1),
    )
    .expect("Turbo resolves");

    assert!(resolved.requires_review(TaskClass::TechnicalReview, Some(Risk::Low)));
    assert!(resolved.requires_review(TaskClass::RenderedReview, None));
    assert!(!resolved.requires_review(TaskClass::Implementation, Some(Risk::Low)));
    assert!(resolved.requires_review(TaskClass::Implementation, Some(Risk::High)));
    assert!(resolved.requires_review(TaskClass::Research, Some(Risk::Critical)));
}

#[test]
fn resolve_never_mutates_the_plan_or_the_preset() {
    let plan = turbo_plan();
    let preset = preset("preferred", "distinct_model", 2, 1);
    let plan_before = serde_json::to_vec(plan.plan()).expect("plan serializes");
    // `Preset` has no `Serialize` impl in this edition, so its structural
    // fingerprint is the derived `Debug` rendering.
    let preset_before = format!("{preset:?}");

    resolve(HermesProfile::Turbo, &plan, &preset).expect("Turbo resolves");

    assert_eq!(
        serde_json::to_vec(plan.plan()).expect("plan serializes"),
        plan_before
    );
    assert_eq!(format!("{preset:?}"), preset_before);
}
