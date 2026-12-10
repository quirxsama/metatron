//! Execution-policy compiler contract: §3.3 steps 6–11, the §3.4 artifact and
//! the §3.9 refusal classes.
//!
//! These tests exercise the pure compiler only: no clock, no network, no
//! filesystem. Digests are re-derived from the emitted bytes with an
//! independent `serde_json::Value` → canonical conversion, so the assertions do
//! not trust the compiler's own building blocks.

use metatron_core::plan::ValidatedPlan;
use metatron_core::routing::canonical::{ArtifactDomain, CanonicalValue};
use metatron_core::routing::capability::{CODE_CAPABILITY_UNSATISFIED, HostSnapshot};
use metatron_core::routing::compile::{
    CODE_ARITHMETIC_OVERFLOW, CompileError, CompiledPolicy, OverridesDocument, RefusalClass,
    compile, compile_with,
};
use metatron_core::routing::independence::CODE_INDEPENDENCE_UNAVAILABLE;
use metatron_core::routing::preset::{Preset, SelectionMode};
use metatron_core::routing::spend::{CODE_SPEND_COST_TIER, CODE_SPEND_DISPATCH_CEILING};
use serde_json::{Value, json};

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

const PRESET_ID: &str = "community-default";

fn model(id: &str, tier: &str, family: Option<&str>) -> Value {
    json!({
        "id": id,
        "provider": "opencode",
        "model": format!("host-{id}"),
        "cost_tier": tier,
        "family": family.map(|value| json!({"value": value, "source": "operator_declared"})),
    })
}

fn route(
    route_id: &str,
    class: &str,
    primary: &str,
    fallbacks: &[&str],
    escalation: Option<&str>,
    independence: &str,
) -> Value {
    let mut value = json!({
        "route_id": route_id,
        "class": class,
        "primary": primary,
        "fallbacks": fallbacks,
        "independence": independence,
    });
    if let Some(escalation) = escalation {
        value["escalation"] = json!(escalation);
    }
    value
}

fn preset_of(models: Vec<Value>, routes: Vec<Value>) -> Value {
    json!({
        "preset_version": 1,
        "preset_id": PRESET_ID,
        "selection_mode": "preferred",
        "unknown_capability_policy": "allow_unknown",
        "freshness": { "capability_ttl_s": 86_400, "availability_ttl_s": 300 },
        "models": models,
        "routes": routes,
        "fallback": {
            "on_route_failure": "next_fallback",
            "on_attempt_failure": "retry_same",
            "max_fallbacks": 3,
            "max_escalations": 0,
        },
        "spend": { "max_dispatches": 12, "max_cost_tier": "premium" },
    })
}

fn base_preset() -> Value {
    preset_of(
        vec![
            model("m-a", "standard", Some("family-a")),
            model("m-b", "economy", None),
        ],
        vec![route(
            "forge-default",
            "implementation",
            "m-a",
            &["m-b"],
            None,
            "identity_only",
        )],
    )
}

fn task(id: &str, role: &str, archangel: &str, depends_on: &[&str]) -> Value {
    json!({
        "id": id,
        "role": role,
        "archangel": archangel,
        "goal": "goal",
        "depends_on": depends_on,
        "reads": [],
        "writes": [],
        "checks": ["check"],
        "skills": [],
    })
}

fn plan_of(tasks: Vec<Value>) -> ValidatedPlan {
    let value = json!({
        "mode": "Standard",
        "max_parallel": 4,
        "max_dispatches": 12,
        "tasks": tasks,
    });
    ValidatedPlan::parse(&value.to_string()).unwrap()
}

fn base_plan() -> ValidatedPlan {
    plan_of(vec![task("build", "FORGE", "MICHAEL", &[])])
}

fn preset(value: &Value) -> Preset {
    Preset::parse(&value.to_string()).unwrap()
}

fn available(observed_at_unix_s: u64, capabilities: Value) -> HostSnapshot {
    let value = json!({
        "snapshot_version": 1,
        "observed_at_unix_s": observed_at_unix_s,
        "host": { "features": { "catalog_complete": true } },
        "providers": [{
            "provider_id": "opencode",
            "auth_status": "ready",
            "models": [
                {
                    "model_id": "host-m-a",
                    "availability": "available",
                    "capabilities": capabilities.clone(),
                },
                {
                    "model_id": "host-m-b",
                    "availability": "available",
                    "capabilities": capabilities,
                },
            ],
        }],
    });
    HostSnapshot::parse(&value.to_string()).unwrap()
}

fn full_capabilities() -> Value {
    json!({
        "context_tokens": 200_000,
        "max_output_tokens": 16_384,
        "tool_calling": true,
        "structured_output": true,
        "streaming": true,
        "vision_input": false,
    })
}

// ---------------------------------------------------------------------------
// Independent canonical helpers: the digest assertions never reuse the
// compiler's own builders.
// ---------------------------------------------------------------------------

fn canonical(value: &Value) -> CanonicalValue {
    match value {
        Value::Null => CanonicalValue::Null,
        Value::Bool(flag) => CanonicalValue::Bool(*flag),
        // Canonical JSON v1 is integer-only, so a float here is a test bug.
        Value::Number(number) => {
            CanonicalValue::Int(number.as_i64().expect("canonical JSON is integer-only"))
        }
        Value::String(text) => CanonicalValue::Str(text.clone()),
        Value::Array(items) => CanonicalValue::Array(items.iter().map(canonical).collect()),
        Value::Object(entries) => CanonicalValue::Object(
            entries
                .iter()
                .map(|(key, value)| (key.clone(), canonical(value)))
                .collect(),
        ),
    }
}

fn digest(domain: ArtifactDomain, value: &Value) -> String {
    canonical(value).digest(domain)
}

fn emitted(policy: &CompiledPolicy) -> Value {
    serde_json::from_slice(policy.canonical_bytes()).expect("the artifact is canonical JSON")
}

// ---------------------------------------------------------------------------
// Artifact shape and determinism
// ---------------------------------------------------------------------------

#[test]
fn minimal_plan_and_preset_compile_without_a_snapshot() {
    let plan = base_plan();
    let preset = preset(&base_preset());
    let policy = compile(&plan, &preset, None).unwrap();
    let value = emitted(&policy);

    assert_eq!(value["policy_version"], 1);
    assert_eq!(value["origin"], "community_preset");
    assert_eq!(value["preset_id"], PRESET_ID);
    assert_eq!(value["classifier_version"], 1);
    assert_eq!(value["selection_mode"], "preferred");
    assert_eq!(value["valid_until_unix_s"], Value::Null);
    assert_eq!(value["capability_snapshot_digest"], Value::Null);
    assert_eq!(value["override_digest"], Value::Null);
    assert_eq!(value["conductor"], Value::Null);
    assert_eq!(
        value["constraints"]["unknown_capability_policy"],
        "allow_unknown"
    );
    assert_eq!(
        value["constraints"]["fallback"]["on_route_failure"],
        "next_fallback"
    );
    assert_eq!(value["constraints"]["spend"]["max_dispatches"], 12);
    assert_eq!(
        value["constraints"]["spend"]["monetary_ceiling_micros"],
        Value::Null
    );

    let decisions = value["decisions"].as_array().unwrap();
    assert_eq!(decisions.len(), 1);
    assert_eq!(decisions[0]["task"], "build");
    assert_eq!(decisions[0]["role"], "FORGE");
    assert_eq!(decisions[0]["class"], "implementation");
    assert_eq!(decisions[0]["primary"]["ref"]["provider"], "opencode");
    assert_eq!(decisions[0]["primary"]["ref"]["model"], "host-m-a");
    // No snapshot under allow_unknown: availability and auth are waived.
    assert_eq!(decisions[0]["primary"]["capability"], "unknown_allowed");
    assert_eq!(
        decisions[0]["fallbacks"][0]["capability"],
        "unknown_allowed"
    );
    assert_eq!(decisions[0]["estimate"], Value::Null);
    assert_eq!(decisions[0]["reason"], "route:forge-default");
    assert_eq!(decisions[0]["independence"]["mode"], "identity_only");
    assert_eq!(decisions[0]["independence"]["excluded_refs"], json!([]));
    // The route declares no capability requirement, so the field is absent.
    assert!(decisions[0].get("requirements").is_none());

    assert_eq!(value["unknowns"].as_array().unwrap().len(), 4);
    assert!(value["diagnostics"].as_array().unwrap().is_empty());

    for digest in [
        "preset_digest",
        "plan_digest",
        "approved_models_digest",
        "policy_digest",
    ] {
        let text = value[digest].as_str().unwrap();
        assert_eq!(text.len(), 64, "{digest}");
        assert!(
            text.bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        );
    }
    assert_eq!(value["policy_digest"], policy.policy_digest());
}

#[test]
fn the_same_inputs_recompile_to_identical_bytes() {
    let plan = base_plan();
    let preset = preset(&base_preset());
    let snapshot = available(1_700_000_000, full_capabilities());
    let first = compile(&plan, &preset, Some(&snapshot)).unwrap();
    let second = compile(&plan, &preset, Some(&snapshot)).unwrap();
    assert_eq!(first.canonical_bytes(), second.canonical_bytes());
    assert_eq!(first.policy_digest(), second.policy_digest());
}

#[test]
fn policy_digest_recomputes_from_the_emitted_bytes_without_its_own_field() {
    let policy = compile(&base_plan(), &preset(&base_preset()), None).unwrap();
    let mut value = emitted(&policy);
    let claimed = value["policy_digest"].as_str().unwrap().to_owned();
    value.as_object_mut().unwrap().remove("policy_digest");
    assert_eq!(digest(ArtifactDomain::Policy, &value), claimed);
}

#[test]
fn plan_digest_covers_the_canonical_serde_form_of_the_whole_plan() {
    let plan = base_plan();
    let policy = compile(&plan, &preset(&base_preset()), None).unwrap();
    let value = emitted(&policy);
    let serialised = serde_json::to_value(plan.plan()).unwrap();
    assert_eq!(
        value["plan_digest"],
        json!(digest(ArtifactDomain::Plan, &serialised))
    );
}

#[test]
fn preset_digest_is_stable_under_json_key_reordering() {
    let reordered = r#"{"spend":{"max_cost_tier":"premium","max_dispatches":12},
        "fallback":{"max_escalations":0,"max_fallbacks":3,"on_attempt_failure":"retry_same",
        "on_route_failure":"next_fallback"},
        "routes":[{"independence":"identity_only","fallbacks":["m-b"],"primary":"m-a",
        "class":"implementation","route_id":"forge-default"}],
        "models":[{"model":"host-m-a","id":"m-a","cost_tier":"standard","provider":"opencode",
        "family":{"source":"operator_declared","value":"family-a"}},
        {"family":null,"cost_tier":"economy","model":"host-m-b","provider":"opencode","id":"m-b"}],
        "freshness":{"availability_ttl_s":300,"capability_ttl_s":86400},
        "unknown_capability_policy":"allow_unknown","selection_mode":"preferred",
        "preset_id":"community-default","preset_version":1}"#;

    let ordered = compile(&base_plan(), &preset(&base_preset()), None).unwrap();
    let shuffled = compile(&base_plan(), &Preset::parse(reordered).unwrap(), None).unwrap();
    assert_eq!(ordered.policy_digest(), shuffled.policy_digest());
    assert_eq!(ordered.canonical_bytes(), shuffled.canonical_bytes());
}

// ---------------------------------------------------------------------------
// Snapshot freshness (§3.3 step 10)
// ---------------------------------------------------------------------------

#[test]
fn valid_until_is_the_minimum_of_the_ttl_classes_actually_used() {
    let mut value = base_preset();
    value["freshness"] = json!({"capability_ttl_s": 60, "availability_ttl_s": 300});
    value["routes"][0]["requires"] = json!(["tool_calling"]);
    let required_preset = preset(&value);
    let plan = base_plan();

    let snapshot = available(1_700_000_000, full_capabilities());
    let policy = compile(&plan, &required_preset, Some(&snapshot)).unwrap();
    assert_eq!(policy.valid_until_unix_s(), Some(1_700_000_060));
    assert_eq!(
        emitted(&policy)["valid_until_unix_s"],
        json!(1_700_000_060u64)
    );

    // Without a capability requirement, only the availability class is used.
    let mut plain = base_preset();
    plain["freshness"] = json!({"capability_ttl_s": 60, "availability_ttl_s": 300});
    let policy = compile(&plan, &preset(&plain), Some(&snapshot)).unwrap();
    assert_eq!(policy.valid_until_unix_s(), Some(1_700_000_300));
}

#[test]
fn no_snapshot_leaves_validity_null() {
    let policy = compile(&base_plan(), &preset(&base_preset()), None).unwrap();
    assert_eq!(policy.valid_until_unix_s(), None);
    assert_eq!(emitted(&policy)["valid_until_unix_s"], Value::Null);
}

#[test]
fn a_ttl_overflow_is_a_typed_refusal_not_a_wrapped_timestamp() {
    let snapshot = available(u64::MAX - 10, full_capabilities());
    let error = compile(&base_plan(), &preset(&base_preset()), Some(&snapshot)).unwrap_err();
    assert_eq!(error.code(), CODE_ARITHMETIC_OVERFLOW);
    assert_eq!(error.class(), RefusalClass::CompileRefusal);
    assert_eq!(error.class().exit_code(), 3);
    assert_eq!(error.task(), None);
}

// ---------------------------------------------------------------------------
// Refusals through the pipeline
// ---------------------------------------------------------------------------

#[test]
fn a_cost_ceiling_violation_refuses_with_the_effective_chain() {
    let mut value = base_preset();
    value["spend"]["max_cost_tier"] = json!("economy");
    let error = compile(&base_plan(), &preset(&value), None).unwrap_err();
    assert_eq!(error.code(), CODE_SPEND_COST_TIER);
    assert_eq!(error.task(), Some("build"));
    assert_eq!(error.class(), RefusalClass::CompileRefusal);
}

#[test]
fn a_dispatch_ceiling_above_the_plan_refuses_plan_wide() {
    let mut value = base_preset();
    value["spend"]["max_dispatches"] = json!(13);
    let error = compile(&base_plan(), &preset(&value), None).unwrap_err();
    assert_eq!(error.code(), CODE_SPEND_DISPATCH_CEILING);
    assert_eq!(error.task(), None);
    assert_eq!(error.class().exit_code(), 3);
}

#[test]
fn an_unsatisfiable_capability_refuses_with_the_originating_task() {
    let mut value = base_preset();
    value["routes"][0]["requires"] = json!(["tool_calling"]);
    let preset = preset(&value);
    let snapshot = available(
        1_700_000_000,
        json!({"tool_calling": false, "structured_output": true}),
    );
    let error = compile(&base_plan(), &preset, Some(&snapshot)).unwrap_err();
    assert_eq!(error.code(), CODE_CAPABILITY_UNSATISFIED);
    assert_eq!(error.task(), Some("build"));
    assert_eq!(error.class(), RefusalClass::CompileRefusal);
    assert_eq!(error.class().exit_code(), 3);
}

#[test]
fn a_distinct_model_reviewer_with_only_author_models_refuses_as_unavailable() {
    let mut value = preset_of(
        vec![model("m-a", "standard", Some("family-a"))],
        vec![
            route(
                "forge-default",
                "implementation",
                "m-a",
                &[],
                None,
                "identity_only",
            ),
            route(
                "sentinel-default",
                "technical_review",
                "m-a",
                &[],
                None,
                "distinct_model",
            ),
        ],
    );
    value["fallback"]["max_escalations"] = json!(0);
    let plan = plan_of(vec![
        task("build", "FORGE", "MICHAEL", &[]),
        task("review", "SENTINEL", "RAPHAEL", &["build"]),
    ]);
    let error = compile(&plan, &preset(&value), None).unwrap_err();
    assert_eq!(error.code(), CODE_INDEPENDENCE_UNAVAILABLE);
    assert_eq!(error.task(), Some("review"));
    assert_eq!(error.class(), RefusalClass::CompileRefusal);
}

#[test]
fn independence_drops_the_author_model_and_promotes_the_next_permitted_fallback() {
    let value = preset_of(
        vec![
            model("m-a", "standard", Some("family-a")),
            model("m-b", "economy", Some("family-b")),
        ],
        vec![
            route(
                "forge-default",
                "implementation",
                "m-a",
                &[],
                None,
                "identity_only",
            ),
            route(
                "sentinel-default",
                "technical_review",
                "m-a",
                &["m-b"],
                None,
                "distinct_model",
            ),
        ],
    );
    let plan = plan_of(vec![
        task("build", "FORGE", "MICHAEL", &[]),
        task("review", "SENTINEL", "RAPHAEL", &["build"]),
    ]);
    let policy = compile(&plan, &preset(&value), None).unwrap();
    let value = emitted(&policy);
    let review = &value["decisions"][1];
    // The primary was an author model, so the permitted fallback is promoted and
    // no fallback remainder is invented.
    assert_eq!(review["primary"]["ref"]["model"], "host-m-b");
    assert_eq!(review["fallbacks"], json!([]));
    assert_eq!(review["independence"]["mode"], "distinct_model");
    assert_eq!(
        review["independence"]["excluded_refs"],
        json!([{"provider": "opencode", "model": "host-m-a"}])
    );
}

#[test]
fn independence_removal_of_the_last_fallback_records_an_effective_halt() {
    let value = preset_of(
        vec![
            model("m-a", "standard", Some("family-a")),
            model("m-b", "economy", Some("family-b")),
        ],
        vec![
            route(
                "forge-default",
                "implementation",
                "m-a",
                &[],
                None,
                "identity_only",
            ),
            route(
                "sentinel-default",
                "technical_review",
                "m-b",
                &["m-a"],
                None,
                "distinct_model",
            ),
        ],
    );
    let plan = plan_of(vec![
        task("build", "FORGE", "MICHAEL", &[]),
        task("review", "SENTINEL", "RAPHAEL", &["build"]),
    ]);
    let policy = compile(&plan, &preset(&value), None).unwrap();
    let emitted = emitted(&policy);
    let review = &emitted["decisions"][1];

    assert_eq!(review["primary"]["ref"]["model"], "host-m-b");
    assert_eq!(review["fallbacks"], json!([]));
    // The requested behaviour cannot be honored, so the artifact records the
    // policy it can honor and names the task in a diagnostic.
    assert_eq!(
        emitted["constraints"]["fallback"]["on_route_failure"],
        "halt"
    );
    let diagnostics = emitted["diagnostics"].as_array().unwrap();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0]["code"], "routing.chain.fallback_exhausted");
    assert_eq!(diagnostics[0]["severity"], "warning");
    assert_eq!(diagnostics[0]["task"], "review");

    // The waived unknowns of the removed author model are not emitted: the
    // policy can never dispatch that entry.
    let unknowns = emitted["unknowns"].as_array().unwrap();
    assert!(
        unknowns
            .iter()
            .all(|unknown| !(unknown["task"] == "review" && unknown["ref"]["model"] == "host-m-a")),
        "{unknowns:?}"
    );
    let review_unknowns: Vec<&Value> = unknowns
        .iter()
        .filter(|unknown| unknown["task"] == "review")
        .collect();
    assert_eq!(review_unknowns.len(), 2);
    for unknown in review_unknowns {
        assert_eq!(unknown["intent"], "primary");
        assert_eq!(unknown["ref"]["model"], "host-m-b");
    }
}

// ---------------------------------------------------------------------------
// Separate override input
// ---------------------------------------------------------------------------

#[test]
fn a_separate_override_document_changes_the_decision_and_is_digested() {
    let plan = base_plan();
    let base = compile(&plan, &preset(&base_preset()), None).unwrap();

    let source = r#"[{"scope":"task","target":"build","pin_primary":"m-b","disable":[],
        "reason":"operator chose the cheaper model","actor":"operator:cli"}]"#;
    let overrides = OverridesDocument::parse(source).unwrap();
    let pinned = compile_with(&plan, &preset(&base_preset()), None, Some(&overrides)).unwrap();
    let value = emitted(&pinned);

    assert_eq!(value["decisions"][0]["primary"]["ref"]["model"], "host-m-b");
    assert_eq!(
        value["decisions"][0]["reason"],
        "override:task:build+route:forge-default"
    );
    assert_eq!(
        value["override_digest"],
        json!(OverridesDocument::parse(source).unwrap().digest())
    );
    assert_eq!(value["override_digest"].as_str().unwrap().len(), 64);
    assert_ne!(base.policy_digest(), pinned.policy_digest());
}

// ---------------------------------------------------------------------------
// Refusal classes (§3.9)
// ---------------------------------------------------------------------------

#[test]
fn refusal_classes_follow_the_documented_exit_codes() {
    for (code, class, exit) in [
        ("routing.preset.invalid", RefusalClass::InvalidInput, 2),
        ("route_uncovered", RefusalClass::InvalidInput, 2),
        (
            "routing.preset.unsupported_version",
            RefusalClass::UnsupportedEdition,
            5,
        ),
        (
            "routing.policy.incompatible_edition",
            RefusalClass::UnsupportedEdition,
            5,
        ),
        (
            "routing.capability.snapshot_missing",
            RefusalClass::HostProbeUnavailable,
            4,
        ),
        ("routing.snapshot.io", RefusalClass::HostProbeUnavailable, 4),
        (
            "routing.capability.unsatisfied",
            RefusalClass::CompileRefusal,
            3,
        ),
        ("routing.spend.cost_tier", RefusalClass::CompileRefusal, 3),
    ] {
        assert_eq!(RefusalClass::for_code(code), class, "{code}");
        assert_eq!(class.exit_code(), exit, "{code}");
    }
}

#[test]
fn every_refusal_carries_a_code_class_and_bounded_message() {
    let mut value = base_preset();
    value["routes"][0]["primary"] = json!("m-missing");
    let error = Preset::parse(&value.to_string()).unwrap_err();
    let refusal = CompileError::from_preset(&error);
    assert_eq!(refusal.code(), "routing.preset.invalid");
    assert_eq!(refusal.class(), RefusalClass::InvalidInput);
    assert!(refusal.message().len() <= 512);
    assert_eq!(refusal.task(), None);
}

#[test]
fn locked_selection_mode_is_recorded_unchanged() {
    let value = json!({
        "preset_version": 1,
        "preset_id": PRESET_ID,
        "selection_mode": "locked",
        "unknown_capability_policy": "allow_unknown",
        "models": [model("m-a", "standard", None)],
        "routes": [route("forge-locked", "implementation", "m-a", &[], None, "identity_only")],
        "fallback": {
            "on_route_failure": "halt",
            "on_attempt_failure": "halt",
            "max_fallbacks": 0,
            "max_escalations": 0,
        },
        "spend": {"max_dispatches": 1, "max_cost_tier": null},
    });
    let preset = preset(&value);
    assert_eq!(preset.selection_mode(), SelectionMode::Locked);
    let policy = compile(&base_plan(), &preset, None).unwrap();
    let value = emitted(&policy);
    assert_eq!(value["selection_mode"], "locked");
    assert_eq!(value["constraints"]["fallback"]["on_route_failure"], "halt");
    assert_eq!(value["decisions"][0]["fallbacks"], json!([]));
}
