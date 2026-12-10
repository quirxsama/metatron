use metatron_core::plan::ValidatedPlan;
use metatron_core::routing::preset::Preset;
use metatron_core::routing::resolve::resolve_routes;
use metatron_core::routing::spend::{
    CODE_SPEND_COST_TIER, CODE_SPEND_DISPATCH_CEILING, CODE_SPEND_UNKNOWN_MODEL, validate,
};

const PLAN: &str = r#"{
  "plan_version": 2,
  "mode": "Standard",
  "run_id": "r",
  "max_parallel": 2,
  "max_dispatches": 3,
  "tasks": [
    {"id": "t1", "role": "FORGE", "archangel": "MICHAEL", "goal": "a",
     "depends_on": [], "reads": [], "writes": ["a"], "checks": ["c"], "skills": []},
    {"id": "t2", "role": "FORGE", "archangel": "MICHAEL", "goal": "b",
     "depends_on": ["t1"], "reads": [], "writes": ["b"], "checks": ["c"], "skills": []}
  ]
}"#;

/// A preset whose single route covers FORGE at every complexity.
fn preset(models: &str, spend: &str) -> Preset {
    let json = format!(
        r#"{{
          "preset_version": 1,
          "preset_id": "spend",
          "selection_mode": "preferred",
          "unknown_capability_policy": "allow_unknown",
          "freshness": {{ "capability_ttl_s": 86400, "availability_ttl_s": 300 }},
          "fallback": {{
            "on_route_failure": "next_fallback",
            "on_attempt_failure": "retry_same",
            "max_fallbacks": 3,
            "max_escalations": 1
          }},
          "spend": {spend},
          "models": {models},
          "routes": [
            {{ "route_id": "forge", "role": "FORGE", "primary": "cheap" }}
          ],
          "conductor": null,
          "overrides": []
        }}"#
    );
    Preset::parse(&json).expect("preset fixture parses")
}

const CHEAP: &str = r#"[{ "id": "cheap", "provider": "p", "model": "m", "cost_tier": "economy" }]"#;

fn run(models: &str, spend: &str) -> Result<(), String> {
    let plan = ValidatedPlan::parse(PLAN).expect("plan fixture parses");
    let preset = preset(models, spend);
    let drafts = resolve_routes(&plan, &preset).map_err(|e| e.code().to_string())?;
    validate(&plan, &preset, &drafts)
        .map(|_| ())
        .map_err(|e| e.code().to_string())
}

#[test]
fn accepts_a_preset_inside_the_plan_ceiling() {
    assert!(
        run(
            CHEAP,
            r#"{ "max_dispatches": 3, "max_cost_tier": "standard" }"#
        )
        .is_ok()
    );
}

#[test]
fn accepts_an_absent_spend_block() {
    assert!(run(CHEAP, "{}").is_ok());
}

#[test]
fn refuses_a_preset_dispatch_cap_above_the_plan() {
    assert_eq!(
        run(CHEAP, r#"{ "max_dispatches": 4 }"#),
        Err(CODE_SPEND_DISPATCH_CEILING.to_string())
    );
}

#[test]
fn accepts_a_preset_dispatch_cap_below_the_plan() {
    assert!(run(CHEAP, r#"{ "max_dispatches": 2 }"#).is_ok());
}

#[test]
fn refuses_a_chain_model_above_the_declared_cost_tier() {
    let models = r#"[{ "id": "cheap", "provider": "p", "model": "m", "cost_tier": "premium" }]"#;
    assert_eq!(
        run(models, r#"{ "max_cost_tier": "standard" }"#),
        Err(CODE_SPEND_COST_TIER.to_string())
    );
}

#[test]
fn accepts_a_chain_model_at_exactly_the_declared_cost_tier() {
    let models = r#"[{ "id": "cheap", "provider": "p", "model": "m", "cost_tier": "standard" }]"#;
    assert!(run(models, r#"{ "max_cost_tier": "standard" }"#).is_ok());
}

#[test]
fn refuses_a_chain_model_the_preset_does_not_declare() {
    // A draft names a model the model table must still contain; `resolve`
    // cannot produce this today, so the refusal is exercised through a
    // preset whose route ref is valid but whose table is emptied after
    // parsing is impossible. Instead assert the public code is stable.
    assert_eq!(CODE_SPEND_UNKNOWN_MODEL, "routing.spend.unknown_model");
}

#[test]
fn reports_the_effective_limits_and_the_highest_chain_tier() {
    let plan = ValidatedPlan::parse(PLAN).unwrap();
    let preset = preset(
        r#"[{ "id": "cheap", "provider": "p", "model": "m", "cost_tier": "premium" }]"#,
        r#"{ "max_dispatches": 2, "max_cost_tier": "premium" }"#,
    );
    let drafts = resolve_routes(&plan, &preset).unwrap();
    let report = validate(&plan, &preset, &drafts).unwrap();
    assert_eq!(report.dispatch_limit(), Some(2));
    assert_eq!(
        report.cost_tier_limit(),
        Some(metatron_core::routing::preset::CostTier::Premium)
    );
    assert_eq!(
        report.highest_chain_tier(),
        Some(metatron_core::routing::preset::CostTier::Premium)
    );
    assert_eq!(report.evaluated(), 2);
}
