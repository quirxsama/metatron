//! Manual route resolution contract: §3.3 step 4 (base-route precedence) and
//! §3.7 (manual overrides applied to the selected base chain).
//!
//! This slice resolves a plan task to a preset route and one override. It does
//! not evaluate capabilities, final independence, spend ceilings or digests, so
//! these tests assert only the draft and its refusal codes.

use metatron_core::plan::{Role, ValidatedPlan};
use metatron_core::routing::preset::{
    CODE_INVALID, IndependenceMode, OverrideScope, Preset, Requirement,
};
use metatron_core::routing::resolve::{
    CODE_ROUTE_UNCOVERED, DraftRequirements, RouteDraft, resolve_routes,
};
use metatron_core::routing::{ComplexityTier, TaskClass};
use serde_json::{Value, json};

fn task(id: &str, role: &str, archangel: &str) -> Value {
    json!({
        "id": id, "role": role, "archangel": archangel, "goal": "goal",
        "depends_on": [], "reads": [], "writes": [], "checks": ["check"], "skills": []
    })
}

fn plan(risk: Option<&str>, tasks: Vec<Value>) -> ValidatedPlan {
    let mut value = json!({
        "mode": "Standard",
        "max_parallel": 4,
        "max_dispatches": 12,
        "tasks": tasks,
    });
    if let Some(risk) = risk {
        value["risk"] = json!(risk);
    }
    ValidatedPlan::parse(&value.to_string()).unwrap()
}

#[allow(clippy::too_many_arguments)]
fn route(
    route_id: &str,
    role: Option<&str>,
    class: Option<&str>,
    complexity: Option<&[&str]>,
    primary: &str,
    fallbacks: &[&str],
    escalation: Option<&str>,
) -> Value {
    let mut value = json!({
        "route_id": route_id,
        "primary": primary,
        "fallbacks": fallbacks,
    });
    if let Some(role) = role {
        value["role"] = json!(role);
    }
    if let Some(class) = class {
        value["class"] = json!(class);
    }
    if let Some(complexity) = complexity {
        value["complexity"] = json!(complexity);
    }
    if let Some(escalation) = escalation {
        value["escalation"] = json!(escalation);
    }
    value
}

fn pin(scope: &str, target: &str, model: &str) -> Value {
    json!({
        "scope": scope,
        "target": target,
        "pin_primary": model,
        "disable": [],
        "reason": "test pin",
        "actor": "operator:test",
    })
}

fn disabled(scope: &str, target: &str, models: &[&str]) -> Value {
    json!({
        "scope": scope,
        "target": target,
        "disable": models,
        "reason": "test disable",
        "actor": "operator:test",
    })
}

fn preset_of(routes: Vec<Value>, overrides: Vec<Value>) -> Preset {
    preset_with_mode("preferred", routes, overrides)
}

fn preset_with_mode(mode: &str, routes: Vec<Value>, overrides: Vec<Value>) -> Preset {
    let models: Vec<Value> = ["m-a", "m-b", "m-c", "m-d"]
        .iter()
        .map(|id| {
            json!({
                "id": id,
                "provider": "opencode",
                "model": format!("host-{id}"),
                "cost_tier": "standard",
                "family": null,
            })
        })
        .collect();
    let on_route_failure = if mode == "locked" {
        "halt"
    } else {
        "next_fallback"
    };
    let value = json!({
        "preset_version": 1,
        "preset_id": "community-default",
        "selection_mode": mode,
        "models": models,
        "routes": routes,
        "fallback": {
            "on_route_failure": on_route_failure,
            "on_attempt_failure": "retry_same",
            "max_fallbacks": 3,
            "max_escalations": 1,
        },
        "spend": { "max_dispatches": 12, "max_cost_tier": "premium" },
        "overrides": overrides,
    });
    Preset::parse(&value.to_string()).unwrap()
}

fn ids(values: &[String]) -> Vec<&str> {
    values.iter().map(String::as_str).collect()
}

fn base_route() -> Value {
    route(
        "impl",
        None,
        Some("implementation"),
        None,
        "m-a",
        &["m-b"],
        Some("m-c"),
    )
}

#[test]
fn resolves_a_class_route_with_absent_risk() {
    let plan = plan(None, vec![task("T1", "FORGE", "MICHAEL")]);
    let preset = preset_of(vec![base_route()], vec![]);

    let drafts = resolve_routes(&plan, &preset).unwrap();
    assert_eq!(drafts.len(), 1);
    let draft = &drafts[0];

    assert_eq!(draft.task(), "T1");
    assert_eq!(draft.role(), Role::Forge);
    assert_eq!(draft.class(), TaskClass::Implementation);
    assert_eq!(draft.complexity().tier(), ComplexityTier::Low);
    assert!(draft.complexity().basis().is_empty());
    assert_eq!(draft.route_id(), "impl");
    assert_eq!(draft.primary(), "m-a");
    assert_eq!(ids(draft.fallbacks()), ["m-b"]);
    assert_eq!(draft.escalation(), Some("m-c"));
    assert_eq!(draft.independence(), IndependenceMode::IdentityOnly);
    assert_eq!(draft.reason(), "route:impl");
    assert_eq!(draft.override_scope(), None);
    assert_eq!(draft.override_target(), None);
    assert_eq!(draft.requirements(), &DraftRequirements::default());
}

#[test]
fn absent_risk_resolves_like_low_risk() {
    let tasks = vec![task("T1", "FORGE", "MICHAEL")];
    let preset = preset_of(vec![base_route()], vec![]);
    let absent = resolve_routes(&plan(None, tasks.clone()), &preset).unwrap();
    let low = resolve_routes(&plan(Some("low"), tasks), &preset).unwrap();
    assert_eq!(absent, low);
}

#[test]
fn copies_route_requirements_into_the_draft() {
    let mut route = base_route();
    route["requires"] = json!(["tool_calling", "vision_input"]);
    route["min_context_tokens"] = json!(128000);
    route["min_max_output_tokens"] = json!(8192);
    let plan = plan(None, vec![task("T1", "FORGE", "MICHAEL")]);
    let preset = preset_of(vec![route], vec![]);

    let draft = &resolve_routes(&plan, &preset).unwrap()[0];
    let requirements = draft.requirements();
    assert_eq!(
        requirements.requires(),
        [Requirement::ToolCalling, Requirement::VisionInput]
    );
    assert_eq!(requirements.min_context_tokens(), Some(128000));
    assert_eq!(requirements.min_max_output_tokens(), Some(8192));
}

#[test]
fn class_and_complexity_beats_role_and_complexity() {
    let plan = plan(Some("high"), vec![task("T1", "FORGE", "MICHAEL")]);
    let preset = preset_of(
        vec![
            route(
                "class-moderate",
                None,
                Some("implementation"),
                Some(&["moderate"]),
                "m-a",
                &[],
                None,
            ),
            route(
                "role-moderate",
                Some("FORGE"),
                None,
                Some(&["moderate"]),
                "m-b",
                &[],
                None,
            ),
        ],
        vec![],
    );

    let draft = &resolve_routes(&plan, &preset).unwrap()[0];
    assert_eq!(draft.complexity().tier(), ComplexityTier::Moderate);
    assert_eq!(draft.route_id(), "class-moderate");
}

#[test]
fn role_and_complexity_matches_when_the_class_route_does_not() {
    let plan = plan(Some("high"), vec![task("T1", "FORGE", "MICHAEL")]);
    let preset = preset_of(
        vec![
            route(
                "class-high",
                None,
                Some("implementation"),
                Some(&["high"]),
                "m-a",
                &[],
                None,
            ),
            route(
                "role-moderate",
                Some("FORGE"),
                None,
                Some(&["moderate"]),
                "m-b",
                &[],
                None,
            ),
        ],
        vec![],
    );

    let draft = &resolve_routes(&plan, &preset).unwrap()[0];
    assert_eq!(draft.route_id(), "role-moderate");
    assert_eq!(draft.primary(), "m-b");
}

#[test]
fn role_and_complexity_beats_a_class_only_route() {
    let plan = plan(Some("high"), vec![task("T1", "FORGE", "MICHAEL")]);
    let preset = preset_of(
        vec![
            route(
                "class-any",
                None,
                Some("implementation"),
                None,
                "m-a",
                &[],
                None,
            ),
            route(
                "role-moderate",
                Some("FORGE"),
                None,
                Some(&["moderate"]),
                "m-b",
                &[],
                None,
            ),
        ],
        vec![],
    );

    let draft = &resolve_routes(&plan, &preset).unwrap()[0];
    assert_eq!(draft.route_id(), "role-moderate");
}

#[test]
fn class_only_beats_role_only() {
    let plan = plan(None, vec![task("T1", "FORGE", "MICHAEL")]);
    let preset = preset_of(
        vec![
            route(
                "class-any",
                None,
                Some("implementation"),
                None,
                "m-a",
                &[],
                None,
            ),
            route("role-any", Some("FORGE"), None, None, "m-b", &[], None),
        ],
        vec![],
    );

    let draft = &resolve_routes(&plan, &preset).unwrap()[0];
    assert_eq!(draft.route_id(), "class-any");
}

#[test]
fn role_only_resolves_when_no_class_route_matches() {
    let plan = plan(None, vec![task("T1", "FORGE", "MICHAEL")]);
    let preset = preset_of(
        vec![
            route("scout-any", None, Some("research"), None, "m-a", &[], None),
            route("role-any", Some("FORGE"), None, None, "m-b", &[], None),
        ],
        vec![],
    );

    let draft = &resolve_routes(&plan, &preset).unwrap()[0];
    assert_eq!(draft.route_id(), "role-any");
}

#[test]
fn no_matching_route_refuses_with_route_uncovered() {
    let plan = plan(None, vec![task("T1", "FORGE", "MICHAEL")]);
    let preset = preset_of(
        vec![route(
            "scout-any",
            None,
            Some("research"),
            None,
            "m-a",
            &[],
            None,
        )],
        vec![],
    );

    let error = resolve_routes(&plan, &preset).unwrap_err();
    assert_eq!(error.code(), CODE_ROUTE_UNCOVERED);
    assert_eq!(error.task(), Some("T1"));
    assert!(error.message().contains("impl"));

    let empty = preset_of(vec![], vec![]);
    let error = resolve_routes(&plan, &empty).unwrap_err();
    assert_eq!(error.code(), CODE_ROUTE_UNCOVERED);
}

#[test]
fn a_complexity_specific_route_does_not_cover_another_tier() {
    let plan = plan(None, vec![task("T1", "FORGE", "MICHAEL")]);
    let preset = preset_of(
        vec![route(
            "class-high",
            None,
            Some("implementation"),
            Some(&["high"]),
            "m-a",
            &[],
            None,
        )],
        vec![],
    );

    let error = resolve_routes(&plan, &preset).unwrap_err();
    assert_eq!(error.code(), CODE_ROUTE_UNCOVERED);
}

#[test]
fn a_locked_route_resolves_as_a_single_primary() {
    let plan = plan(None, vec![task("T1", "FORGE", "MICHAEL")]);
    let preset = preset_with_mode(
        "locked",
        vec![route(
            "impl",
            None,
            Some("implementation"),
            None,
            "m-a",
            &[],
            None,
        )],
        vec![],
    );

    let draft = &resolve_routes(&plan, &preset).unwrap()[0];
    assert_eq!(draft.primary(), "m-a");
    assert!(draft.fallbacks().is_empty());
    assert_eq!(draft.escalation(), None);
}

#[test]
fn a_task_override_pins_the_primary_and_keeps_chain_refs_distinct() {
    let plan = plan(None, vec![task("T1", "FORGE", "MICHAEL")]);
    // m-c is the escalation of the base route; pinning it must remove the
    // duplicate escalation entry rather than leave the same model twice.
    let preset = preset_of(vec![base_route()], vec![pin("task", "T1", "m-c")]);

    let draft = &resolve_routes(&plan, &preset).unwrap()[0];
    assert_eq!(draft.primary(), "m-c");
    assert_eq!(ids(draft.fallbacks()), ["m-b"]);
    assert_eq!(draft.escalation(), None);
    assert_eq!(draft.override_scope(), Some(OverrideScope::Task));
    assert_eq!(draft.override_target(), Some("T1"));
    assert_eq!(draft.reason(), "override:task:T1+route:impl");
    // The base route identity and its requirements are retained.
    assert_eq!(draft.route_id(), "impl");
    assert_eq!(draft.requirements(), &DraftRequirements::default());
}

#[test]
fn a_pin_outside_the_chain_replaces_the_displaced_primary() {
    let plan = plan(None, vec![task("T1", "FORGE", "MICHAEL")]);
    let preset = preset_of(vec![base_route()], vec![pin("task", "T1", "m-d")]);

    let draft = &resolve_routes(&plan, &preset).unwrap()[0];
    assert_eq!(draft.primary(), "m-d");
    assert_eq!(ids(draft.fallbacks()), ["m-b"]);
    assert_eq!(draft.escalation(), Some("m-c"));
    // The displaced primary leaves the chain; no model is invented for it.
    assert!(!draft.fallbacks().iter().any(|id| id == "m-a"));
}

#[test]
fn a_pin_that_is_a_fallback_promotes_it() {
    let plan = plan(None, vec![task("T1", "FORGE", "MICHAEL")]);
    let preset = preset_of(vec![base_route()], vec![pin("task", "T1", "m-b")]);

    let draft = &resolve_routes(&plan, &preset).unwrap()[0];
    assert_eq!(draft.primary(), "m-b");
    assert!(draft.fallbacks().is_empty());
    assert_eq!(draft.escalation(), Some("m-c"));
}

#[test]
fn a_disable_removes_refs_from_every_chain_slot() {
    let plan = plan(None, vec![task("T1", "FORGE", "MICHAEL")]);
    let preset = preset_of(
        vec![base_route()],
        vec![disabled("task", "T1", &["m-b", "m-c"])],
    );

    let draft = &resolve_routes(&plan, &preset).unwrap()[0];
    assert_eq!(draft.primary(), "m-a");
    assert!(draft.fallbacks().is_empty());
    assert_eq!(draft.escalation(), None);
    assert_eq!(draft.override_scope(), Some(OverrideScope::Task));
}

#[test]
fn a_disable_of_a_model_outside_the_chain_is_a_no_op() {
    let plan = plan(None, vec![task("T1", "FORGE", "MICHAEL")]);
    let preset = preset_of(vec![base_route()], vec![disabled("task", "T1", &["m-d"])]);

    let draft = &resolve_routes(&plan, &preset).unwrap()[0];
    assert_eq!(draft.primary(), "m-a");
    assert_eq!(ids(draft.fallbacks()), ["m-b"]);
    assert_eq!(draft.escalation(), Some("m-c"));
}

#[test]
fn disabling_the_last_primary_refuses() {
    let plan = plan(None, vec![task("T1", "FORGE", "MICHAEL")]);
    let preset = preset_of(vec![base_route()], vec![disabled("task", "T1", &["m-a"])]);

    let error = resolve_routes(&plan, &preset).unwrap_err();
    assert_eq!(error.code(), CODE_INVALID);
    assert_eq!(error.task(), Some("T1"));
}

#[test]
fn a_pin_can_re_establish_a_primary_removed_by_the_same_override() {
    let plan = plan(None, vec![task("T1", "FORGE", "MICHAEL")]);
    let mut override_ = pin("task", "T1", "m-d");
    override_["disable"] = json!(["m-a"]);
    let preset = preset_of(vec![base_route()], vec![override_]);

    let draft = &resolve_routes(&plan, &preset).unwrap()[0];
    assert_eq!(draft.primary(), "m-d");
    assert_eq!(ids(draft.fallbacks()), ["m-b"]);
    assert_eq!(draft.escalation(), Some("m-c"));
}

#[test]
fn task_override_beats_class_and_role_overrides() {
    let plan = plan(None, vec![task("T1", "FORGE", "MICHAEL")]);
    let preset = preset_of(
        vec![base_route()],
        vec![
            pin("task", "T1", "m-d"),
            pin("class", "implementation", "m-c"),
            pin("role", "FORGE", "m-b"),
        ],
    );

    let draft = &resolve_routes(&plan, &preset).unwrap()[0];
    assert_eq!(draft.primary(), "m-d");
    assert_eq!(draft.override_scope(), Some(OverrideScope::Task));
}

#[test]
fn class_override_beats_role_override_and_applies_to_the_derived_class() {
    let plan = plan(None, vec![task("T1", "FORGE", "MICHAEL")]);
    // The base route is role-scoped, but override matching is over the task's
    // derived class and role, not over the route's own scope.
    let preset = preset_of(
        vec![route(
            "role-any",
            Some("FORGE"),
            None,
            None,
            "m-a",
            &[],
            None,
        )],
        vec![
            pin("class", "implementation", "m-c"),
            pin("role", "FORGE", "m-b"),
        ],
    );

    let draft = &resolve_routes(&plan, &preset).unwrap()[0];
    assert_eq!(draft.primary(), "m-c");
    assert_eq!(draft.override_scope(), Some(OverrideScope::Class));
    assert_eq!(draft.override_target(), Some("implementation"));
    assert_eq!(
        draft.reason(),
        "override:class:implementation+route:role-any"
    );
}

#[test]
fn role_override_applies_when_no_higher_override_matches() {
    let plan = plan(None, vec![task("T1", "FORGE", "MICHAEL")]);
    let preset = preset_of(vec![base_route()], vec![pin("role", "FORGE", "m-b")]);

    let draft = &resolve_routes(&plan, &preset).unwrap()[0];
    assert_eq!(draft.primary(), "m-b");
    assert_eq!(draft.override_scope(), Some(OverrideScope::Role));
    assert_eq!(draft.reason(), "override:role:FORGE+route:impl");
}

#[test]
fn a_class_override_applies_to_every_task_of_that_class() {
    let plan = plan(
        None,
        vec![
            task("T1", "FORGE", "MICHAEL"),
            task("T2", "FORGE", "MICHAEL"),
            task("T3", "SENTINEL", "RAPHAEL"),
        ],
    );
    let preset = preset_of(
        vec![
            route("impl", None, Some("implementation"), None, "m-a", &[], None),
            route(
                "review",
                None,
                Some("technical_review"),
                None,
                "m-b",
                &[],
                None,
            ),
        ],
        vec![pin("class", "implementation", "m-d")],
    );

    let drafts = resolve_routes(&plan, &preset).unwrap();
    assert_eq!(drafts.len(), 3);
    assert_eq!(drafts[0].primary(), "m-d");
    assert_eq!(drafts[1].primary(), "m-d");
    assert_eq!(drafts[2].primary(), "m-b");
    assert_eq!(drafts[2].override_scope(), None);
}

#[test]
fn overrides_do_not_change_the_route_requirements() {
    let mut route = base_route();
    route["requires"] = json!(["tool_calling"]);
    route["min_context_tokens"] = json!(64000);
    let plan = plan(None, vec![task("T1", "FORGE", "MICHAEL")]);
    let preset = preset_of(vec![route], vec![pin("task", "T1", "m-d")]);

    let draft = &resolve_routes(&plan, &preset).unwrap()[0];
    assert_eq!(draft.requirements().requires(), [Requirement::ToolCalling]);
    assert_eq!(draft.requirements().min_context_tokens(), Some(64000));
}

#[test]
fn every_task_override_target_is_validated_before_resolution() {
    let plan = plan(None, vec![task("T1", "FORGE", "MICHAEL")]);

    // T1 resolves fine, but the second task override names an unknown task.
    let preset = preset_of(
        vec![base_route()],
        vec![pin("task", "T1", "m-d"), pin("task", "T404", "m-c")],
    );
    let error = resolve_routes(&plan, &preset).unwrap_err();
    assert_eq!(error.code(), CODE_INVALID);
    assert_eq!(error.task(), Some("T404"));

    // An uncovered plan does not mask the unknown override target: the override
    // pass runs first, so the refusal is about the override, not the route.
    let preset = preset_of(
        vec![route(
            "scout-any",
            None,
            Some("research"),
            None,
            "m-a",
            &[],
            None,
        )],
        vec![pin("task", "T404", "m-c")],
    );
    let error = resolve_routes(&plan, &preset).unwrap_err();
    assert_eq!(error.code(), CODE_INVALID);
    assert_eq!(error.task(), Some("T404"));
}

#[test]
fn class_and_role_override_targets_are_not_validated_against_the_plan() {
    // A class or role override with no matching task is unused, not invalid.
    let plan = plan(None, vec![task("T1", "FORGE", "MICHAEL")]);
    let preset = preset_of(
        vec![base_route()],
        vec![pin("class", "research", "m-c"), pin("role", "SCOUT", "m-d")],
    );

    let draft = &resolve_routes(&plan, &preset).unwrap()[0];
    assert_eq!(draft.primary(), "m-a");
    assert_eq!(draft.override_scope(), None);
}

#[test]
fn drafts_follow_plan_order_and_are_deterministic() {
    let plan = plan(
        Some("high"),
        vec![
            task("T2", "SENTINEL", "RAPHAEL"),
            task("T1", "FORGE", "MICHAEL"),
        ],
    );
    let preset = preset_of(
        vec![
            base_route(),
            route(
                "review",
                None,
                Some("technical_review"),
                Some(&["moderate"]),
                "m-b",
                &[],
                None,
            ),
        ],
        vec![],
    );

    let first = resolve_routes(&plan, &preset).unwrap();
    let second = resolve_routes(&plan, &preset).unwrap();
    assert_eq!(first, second);
    assert_eq!(first[0].task(), "T2");
    assert_eq!(first[1].task(), "T1");
    assert_eq!(first[0].route_id(), "review");
}

#[test]
fn a_draft_carries_no_policy_or_digest_claim() {
    // The draft is resolution output only. This smoke test pins the public
    // surface used by the later compiler: task decisions, not a policy artifact.
    let plan = plan(None, vec![task("T1", "FORGE", "MICHAEL")]);
    let preset = preset_of(vec![base_route()], vec![]);
    let drafts: Vec<RouteDraft> = resolve_routes(&plan, &preset).unwrap();
    let draft = &drafts[0];
    assert_eq!(draft.task(), "T1");
    // No digest, activation or selection method exists on the draft type.
    let _: String = draft.reason();
}
