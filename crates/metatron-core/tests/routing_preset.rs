//! Preset schema v1 parser contract: strict wire shape, document-local model,
//! route and reference invariants, and stable refusal codes. Plan-bound
//! decisions (task override targets, dispatch ceilings, capability snapshot
//! selection) are deliberately out of scope here.

use metatron_core::plan::Role;
use metatron_core::routing::preset::{
    AttemptFailure, CODE_INCOMPATIBLE_EDITION, CODE_INVALID, CODE_UNSUPPORTED_VERSION, CostTier,
    IndependenceMode, MAX_PRESET_BYTES, OverrideScope, Preset, PresetError, Requirement,
    RouteFailure, SelectionMode, UnknownCapabilityPolicy,
};
use metatron_core::routing::{ComplexityTier, TaskClass};
use serde_json::{Value, json};

fn valid() -> Value {
    json!({
        "preset_version": 1,
        "preset_id": "community-default",
        "description": "operator note",
        "selection_mode": "preferred",
        "unknown_capability_policy": "require_known",
        "freshness": {
            "capability_ttl_s": 86400,
            "availability_ttl_s": 300
        },
        "models": [
            {
                "id": "m-standard",
                "provider": "opencode",
                "model": "host-standard",
                "cost_tier": "standard",
                "family": { "value": "family-a", "source": "operator_declared" }
            },
            {
                "id": "m-economy",
                "provider": "opencode",
                "model": "host-economy",
                "cost_tier": "economy",
                "family": null
            },
            {
                "id": "m-premium",
                "provider": "opencode",
                "model": "host-premium",
                "cost_tier": "premium",
                "family": { "value": "family-b", "source": "operator_declared" }
            }
        ],
        "routes": [
            {
                "route_id": "forge-default",
                "role": "FORGE",
                "class": "implementation",
                "complexity": ["low", "moderate", "high"],
                "primary": "m-standard",
                "fallbacks": ["m-economy"],
                "escalation": "m-premium",
                "requires": ["tool_calling", "structured_output"],
                "min_context_tokens": 128000,
                "min_max_output_tokens": 8192,
                "independence": "identity_only"
            }
        ],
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
        "conductor": null,
        "overrides": []
    })
}

fn valid_override(scope: &str, target: &str) -> Value {
    json!({
        "scope": scope,
        "target": target,
        "pin_primary": "m-premium",
        "disable": ["m-economy"],
        "reason": "operator accepted higher cost for this task",
        "actor": "operator:cli"
    })
}

fn valid_with_override() -> Value {
    let mut value = valid();
    value["overrides"] = json!([valid_override("task", "T3")]);
    value
}

fn parse(value: &Value) -> Result<Preset, PresetError> {
    Preset::parse(&value.to_string())
}

fn error(value: &Value) -> PresetError {
    parse(value).expect_err("preset should be refused")
}

fn assert_code(value: &Value, expected: &str) {
    let error = error(value);
    assert_eq!(error.code(), expected, "{error}");
}

fn assert_invalid(value: &Value) {
    assert_code(value, CODE_INVALID);
}

fn remove(value: &mut Value, field: &str) {
    value.as_object_mut().unwrap().remove(field);
}

#[test]
fn parses_the_documented_preset() {
    let preset = parse(&valid()).unwrap();

    assert_eq!(preset.preset_version(), 1);
    assert_eq!(preset.preset_id(), "community-default");
    assert_eq!(preset.description(), Some("operator note"));
    assert_eq!(preset.selection_mode(), SelectionMode::Preferred);
    assert_eq!(
        preset.unknown_capability_policy(),
        UnknownCapabilityPolicy::RequireKnown
    );
    assert_eq!(preset.freshness().capability_ttl_s(), 86400);
    assert_eq!(preset.freshness().availability_ttl_s(), 300);

    assert_eq!(preset.models().len(), 3);
    let standard = preset.model("m-standard").unwrap();
    assert_eq!(standard.id(), "m-standard");
    assert_eq!(standard.provider(), "opencode");
    assert_eq!(standard.model(), "host-standard");
    assert_eq!(standard.cost_tier(), CostTier::Standard);
    let family = standard.family().unwrap();
    assert_eq!(family.value(), "family-a");
    assert_eq!(family.source().as_str(), "operator_declared");
    assert!(preset.model("m-economy").unwrap().family().is_none());

    let route = preset.route("forge-default").unwrap();
    assert_eq!(route.route_id(), "forge-default");
    assert_eq!(route.role(), Some(Role::Forge));
    assert_eq!(route.class(), Some(TaskClass::Implementation));
    assert_eq!(
        route.complexity().unwrap(),
        [
            ComplexityTier::Low,
            ComplexityTier::Moderate,
            ComplexityTier::High
        ]
    );
    assert_eq!(route.primary(), "m-standard");
    assert_eq!(route.fallbacks(), ["m-economy"]);
    assert_eq!(route.escalation(), Some("m-premium"));
    assert_eq!(
        route.requires(),
        [Requirement::ToolCalling, Requirement::StructuredOutput]
    );
    assert_eq!(route.min_context_tokens(), Some(128000));
    assert_eq!(route.min_max_output_tokens(), Some(8192));
    assert_eq!(route.independence(), IndependenceMode::IdentityOnly);

    assert_eq!(
        preset.fallback().on_route_failure(),
        RouteFailure::NextFallback
    );
    assert_eq!(
        preset.fallback().on_attempt_failure(),
        AttemptFailure::RetrySame
    );
    assert_eq!(preset.fallback().max_fallbacks(), 2);
    assert_eq!(preset.fallback().max_escalations(), 1);
    assert_eq!(preset.spend().max_dispatches(), Some(12));
    assert_eq!(preset.spend().max_cost_tier(), Some(CostTier::Premium));
    assert_eq!(preset.conductor(), None);
    assert!(preset.overrides().is_empty());
}

#[test]
fn applies_documented_defaults() {
    let mut value = valid();
    for field in [
        "description",
        "unknown_capability_policy",
        "freshness",
        "conductor",
        "overrides",
    ] {
        remove(&mut value, field);
    }
    let preset = parse(&value).unwrap();

    assert_eq!(preset.description(), None);
    assert_eq!(
        preset.unknown_capability_policy(),
        UnknownCapabilityPolicy::RequireKnown
    );
    assert_eq!(preset.freshness().capability_ttl_s(), 86400);
    assert_eq!(preset.freshness().availability_ttl_s(), 300);
    assert_eq!(preset.conductor(), None);
    assert!(preset.overrides().is_empty());

    let mut value = valid();
    value["unknown_capability_policy"] = json!("allow_unknown");
    assert_eq!(
        parse(&value).unwrap().unknown_capability_policy(),
        UnknownCapabilityPolicy::AllowUnknown
    );
}

#[test]
fn requires_an_object_and_the_exact_fields() {
    assert_invalid(&json!([]));
    let mut value = valid();
    value["extra"] = json!(true);
    assert_invalid(&value);

    for field in [
        "preset_version",
        "preset_id",
        "selection_mode",
        "models",
        "routes",
        "fallback",
        "spend",
    ] {
        let mut value = valid();
        remove(&mut value, field);
        assert_invalid(&value);
    }
}

#[test]
fn rejects_unknown_fields_at_every_level() {
    for mutate in [
        |value: &mut Value| value["extra"] = json!(true),
        |value: &mut Value| value["models"][0]["extra"] = json!(true),
        |value: &mut Value| value["models"][0]["family"]["extra"] = json!(true),
        |value: &mut Value| value["routes"][0]["extra"] = json!(true),
        |value: &mut Value| value["freshness"]["extra"] = json!(1),
        |value: &mut Value| value["fallback"]["extra"] = json!(true),
        |value: &mut Value| value["spend"]["extra"] = json!(true),
        |value: &mut Value| {
            value["overrides"] = json!([valid_override("task", "T3")]);
            value["overrides"][0]["extra"] = json!(true);
        },
    ] {
        let mut value = valid();
        mutate(&mut value);
        assert_invalid(&value);
    }
}

#[test]
fn rejects_positional_objects() {
    assert_invalid(&json!([]));

    let mut value = valid();
    value["models"] = json!([["m", "opencode", "host", "standard", null]]);
    assert_invalid(&value);

    let mut value = valid();
    value["routes"] = json!([[
        "forge-default",
        "FORGE",
        "implementation",
        ["low"],
        "m-standard",
        [],
        null,
        [],
        null,
        null,
        "identity_only"
    ]]);
    assert_invalid(&value);

    let mut value = valid();
    value["fallback"] = json!(["next_fallback", "retry_same", 2, 1]);
    assert_invalid(&value);
}

#[test]
fn enforces_the_raw_size_bound() {
    let json = valid().to_string();
    let mut padded = json.clone();
    padded.push_str(&" ".repeat(MAX_PRESET_BYTES - padded.len()));
    assert!(Preset::parse(&padded).is_ok());

    padded.push(' ');
    assert_eq!(
        Preset::parse(&padded).unwrap_err().code(),
        CODE_INVALID,
        "oversized input"
    );
}

#[test]
fn enforces_the_supported_version() {
    for version in [0, 2, 3] {
        let mut value = valid();
        value["preset_version"] = json!(version);
        assert_code(&value, CODE_UNSUPPORTED_VERSION);
    }
    for version in [json!("1"), json!(1.0), json!(null)] {
        let mut value = valid();
        value["preset_version"] = version;
        assert_invalid(&value);
    }
}

#[test]
fn refuses_adaptive_but_accepts_locked_and_preferred() {
    for mode in ["locked", "preferred"] {
        let mut value = valid();
        value["selection_mode"] = json!(mode);
        if mode == "locked" {
            value["routes"][0]["fallbacks"] = json!([]);
            value["routes"][0]["escalation"] = json!(null);
            value["fallback"]["on_route_failure"] = json!("halt");
        }
        assert!(parse(&value).is_ok(), "{mode}");
    }

    let mut value = valid();
    value["selection_mode"] = json!("adaptive");
    assert_code(&value, CODE_INCOMPATIBLE_EDITION);

    for mode in ["bogus", ""] {
        let mut value = valid();
        value["selection_mode"] = json!(mode);
        assert_invalid(&value);
    }
}

#[test]
fn validates_identifiers_and_the_description_bound() {
    for preset_id in ["", "bad id", "é", &"a".repeat(65)] {
        let mut value = valid();
        value["preset_id"] = json!(preset_id);
        assert_invalid(&value);
    }
    let mut value = valid();
    value["preset_id"] = json!("a".repeat(64));
    assert!(parse(&value).is_ok());

    let mut value = valid();
    value["description"] = json!("a".repeat(512));
    assert!(parse(&value).is_ok());

    let mut value = valid();
    value["description"] = json!("a".repeat(513));
    assert_invalid(&value);
}

#[test]
fn caps_model_and_route_counts() {
    let mut value = valid();
    value["models"] = json!(
        (0..129)
            .map(|i| json!({
                "id": format!("m{i}"),
                "provider": "opencode",
                "model": format!("host-{i}"),
                "cost_tier": "standard",
                "family": null
            }))
            .collect::<Vec<_>>()
    );
    assert_invalid(&value);

    let mut value = valid();
    value["routes"] = json!(
        (0..65)
            .map(|i| {
                let mut route = value["routes"][0].clone();
                route["route_id"] = json!(format!("route-{i}"));
                route
            })
            .collect::<Vec<_>>()
    );
    assert_invalid(&value);
}

#[test]
fn validates_model_entries() {
    for id in ["", "bad id", "é", &"a".repeat(65)] {
        let mut value = valid();
        value["models"][0]["id"] = json!(id);
        assert_invalid(&value);
    }

    let mut value = valid();
    value["models"][1]["id"] = json!("m-standard");
    assert_invalid(&value);

    for (field, bad) in [
        ("provider", json!("")),
        ("provider", json!(" lead")),
        ("provider", json!("trail ")),
        ("provider", json!("   ")),
        ("provider", json!("host\u{1}")),
        ("provider", json!("a".repeat(129))),
        ("model", json!("")),
        ("model", json!(" lead")),
        ("model", json!("trail ")),
        ("model", json!("host\u{7f}")),
        ("model", json!("a".repeat(129))),
    ] {
        let mut value = valid();
        value["models"][0][field] = bad;
        assert_invalid(&value);
    }

    let mut value = valid();
    value["models"][0]["provider"] = json!("mødèle");
    value["models"][0]["model"] = json!("mødèle");
    assert!(parse(&value).is_ok());
}

#[test]
fn validates_family_declarations() {
    for family in [
        json!({ "value": "", "source": "operator_declared" }),
        json!({ "value": " leading", "source": "operator_declared" }),
        json!({ "value": "trailing ", "source": "operator_declared" }),
        json!({ "value": "bad\u{1}", "source": "operator_declared" }),
        json!({ "value": "a".repeat(129), "source": "operator_declared" }),
        json!({ "value": "family-a", "source": "host_probe" }),
        json!({ "value": "family-a" }),
    ] {
        let mut value = valid();
        value["models"][0]["family"] = family;
        assert_invalid(&value);
    }
}

#[test]
fn validates_route_identity_and_complexity() {
    let mut value = valid();
    value["routes"][0].as_object_mut().unwrap().remove("role");
    value["routes"][0].as_object_mut().unwrap().remove("class");
    assert_invalid(&value);

    let mut value = valid();
    value["routes"][0]["class"] = json!("design");
    assert_invalid(&value);

    let mut value = valid();
    value["routes"][0]["role"] = json!("forge");
    assert_invalid(&value);

    let mut value = valid();
    value["routes"][0]["route_id"] = json!("forge-default");
    let mut second = value["routes"][0].clone();
    second["route_id"] = json!("forge-default");
    value["routes"].as_array_mut().unwrap().push(second);
    assert_invalid(&value);

    for complexity in [
        json!([]),
        json!(["low", "low"]),
        json!(["low", "moderate", "high", "low"]),
        json!(["extreme"]),
    ] {
        let mut value = valid();
        value["routes"][0]["complexity"] = complexity;
        assert_invalid(&value);
    }

    let mut value = valid();
    value["routes"][0]["complexity"] = json!(null);
    assert!(parse(&value).is_ok());
    assert_eq!(
        parse(&value)
            .unwrap()
            .route("forge-default")
            .unwrap()
            .complexity(),
        None
    );
}

#[test]
fn validates_route_references_and_chain_distinctness() {
    for field in ["primary", "fallbacks", "escalation"] {
        let mut value = valid();
        value["routes"][0][field] = if field == "fallbacks" {
            json!(["missing"])
        } else {
            json!("missing")
        };
        assert_invalid(&value);
    }

    let mut value = valid();
    value["routes"][0]["fallbacks"] = json!(["m-standard"]);
    assert_invalid(&value);

    let mut value = valid();
    value["routes"][0]["fallbacks"] = json!(["m-economy", "m-economy"]);
    assert_invalid(&value);

    // Two distinct ids can still name the same provider/model pair; the chain
    // must resolve to distinct models, not merely distinct preset entries.
    let mut value = valid();
    value["models"][2]["provider"] = json!("opencode");
    value["models"][2]["model"] = json!("host-standard");
    assert_invalid(&value);

    let mut value = valid();
    value["routes"][0]["fallbacks"] = json!(["m-economy", "m-premium"]);
    value["routes"][0]["escalation"] = json!(null);
    assert!(parse(&value).is_ok());
}

#[test]
fn refuses_duplicate_route_precedence() {
    let mut value = valid();
    let mut overlapping = value["routes"][0].clone();
    overlapping["route_id"] = json!("forge-merged");
    overlapping["complexity"] = json!(["low", "moderate"]);
    value["routes"].as_array_mut().unwrap().push(overlapping);
    assert_invalid(&value);

    let mut value = valid();
    value["routes"][0]["complexity"] = json!(null);
    let mut overlapping = value["routes"][0].clone();
    overlapping["route_id"] = json!("forge-any");
    value["routes"].as_array_mut().unwrap().push(overlapping);
    assert_invalid(&value);

    // A class-scoped route and a role-scoped route live at different
    // precedences and may both exist.
    let mut value = valid();
    value["routes"][0]["role"] = json!(null);
    let mut role_route = json!({
        "route_id": "forge-role",
        "role": "FORGE",
        "primary": "m-economy"
    });
    value["routes"]
        .as_array_mut()
        .unwrap()
        .push(role_route.clone());
    assert!(parse(&value).is_ok());

    // A role route without complexity sits at the last precedence level, so it
    // does not collide with the complexity tiers of the same role.
    role_route["complexity"] = json!(["low"]);
    role_route["route_id"] = json!("forge-role-tiered");
    value["routes"].as_array_mut().unwrap().push(role_route);
    assert!(parse(&value).is_ok());
}

#[test]
fn tiered_and_untiered_routes_coexist_at_sibling_precedences() {
    // §3.3 step 4 puts `route(class + complexity)` and `route(class)` at
    // different precedences, and `route(role + complexity)` and `route(role)`
    // likewise. A route that omits the tier is the lower level, not a
    // duplicate of a tiered route.
    let mut value = valid();
    let mut class_any = json!({
        "route_id": "forge-any",
        "role": "FORGE",
        "class": "implementation",
        "primary": "m-economy"
    });
    value["routes"]
        .as_array_mut()
        .unwrap()
        .push(class_any.clone());
    assert!(parse(&value).is_ok());

    // Two untiered routes for one class are a genuine duplicate.
    class_any["route_id"] = json!("forge-any-two");
    value["routes"].as_array_mut().unwrap().push(class_any);
    assert_invalid(&value);

    let mut value = valid();
    value["routes"][0]["role"] = json!(null);
    value["routes"][0]["complexity"] = json!(["low"]);
    let mut role_any = json!({
        "route_id": "forge-role-any",
        "role": "FORGE",
        "complexity": ["high"],
        "primary": "m-economy"
    });
    value["routes"]
        .as_array_mut()
        .unwrap()
        .push(role_any.clone());
    assert!(parse(&value).is_ok());

    role_any["complexity"] = json!(null);
    role_any["route_id"] = json!("forge-role-flat");
    value["routes"].as_array_mut().unwrap().push(role_any);
    assert!(parse(&value).is_ok());
}

#[test]
fn validates_requirements_and_numeric_minimums() {
    for requires in [
        json!(["tool_calling", "tool_calling"]),
        json!(["telepathy"]),
    ] {
        let mut value = valid();
        value["routes"][0]["requires"] = requires;
        assert_invalid(&value);
    }

    for (field, bad) in [
        ("min_context_tokens", json!(0)),
        ("min_max_output_tokens", json!(0)),
        ("min_context_tokens", json!(-1)),
        ("min_context_tokens", json!("128000")),
    ] {
        let mut value = valid();
        value["routes"][0][field] = bad;
        assert_invalid(&value);
    }
}

#[test]
fn enforces_independence_family_declarations_locally() {
    let mut value = valid();
    value["routes"][0]["independence"] = json!("distinct_model");
    assert!(parse(&value).is_ok());

    let mut value = valid();
    value["routes"][0]["independence"] = json!("distinct_family");
    assert_invalid(&value);

    let mut value = valid();
    value["models"][1]["family"] = json!({ "value": "family-c", "source": "operator_declared" });
    value["routes"][0]["independence"] = json!("distinct_family");
    assert!(parse(&value).is_ok());
}

#[test]
fn enforces_locked_chain_shape() {
    let mut value = valid();
    value["selection_mode"] = json!("locked");
    assert_invalid(&value);

    let mut value = valid();
    value["selection_mode"] = json!("locked");
    value["routes"][0]["fallbacks"] = json!([]);
    value["routes"][0]["escalation"] = json!(null);
    value["fallback"]["on_route_failure"] = json!("halt");
    assert!(parse(&value).is_ok());

    value["fallback"]["on_route_failure"] = json!("next_fallback");
    assert_invalid(&value);
}

#[test]
fn validates_fallback_caps() {
    for (field, bad) in [("max_fallbacks", -1), ("max_fallbacks", 4)] {
        let mut value = valid();
        value["fallback"][field] = json!(bad);
        assert_invalid(&value);
    }
    for (field, bad) in [("max_escalations", -1), ("max_escalations", 2)] {
        let mut value = valid();
        value["fallback"][field] = json!(bad);
        assert_invalid(&value);
    }

    let mut value = valid();
    value["fallback"]["max_fallbacks"] = json!(3);
    value["fallback"]["max_escalations"] = json!(1);
    assert!(parse(&value).is_ok());
}

#[test]
fn validates_spend_shape_and_leaves_ceilings_to_the_compiler() {
    for bad in [json!(0), json!(-1)] {
        let mut value = valid();
        value["spend"]["max_dispatches"] = bad;
        assert_invalid(&value);
    }

    let mut value = valid();
    value["spend"]["max_dispatches"] = json!(null);
    assert!(parse(&value).is_ok());
    assert_eq!(parse(&value).unwrap().spend().max_dispatches(), None);

    // The effective chain may lose entries during capability screening, so the
    // compiler owns the cost-tier and plan/mode dispatch ceilings (§3.3 step 9).
    let mut value = valid();
    value["spend"]["max_cost_tier"] = json!("economy");
    assert!(parse(&value).is_ok());

    let mut value = valid();
    value["spend"]["max_cost_tier"] = json!("bogus");
    assert_invalid(&value);
}

#[test]
fn validates_the_conductor_reference() {
    let mut value = valid();
    value["conductor"] = json!("m-premium");
    assert_eq!(parse(&value).unwrap().conductor(), Some("m-premium"));

    let mut value = valid();
    value["conductor"] = json!("missing");
    assert_invalid(&value);
}

#[test]
fn validates_document_local_override_invariants() {
    let preset = parse(&valid_with_override()).unwrap();
    let over = &preset.overrides()[0];
    assert_eq!(over.scope(), OverrideScope::Task);
    assert_eq!(over.target(), "T3");
    assert_eq!(over.pin_primary(), Some("m-premium"));
    assert_eq!(over.disable(), ["m-economy"]);
    assert_eq!(over.reason(), "operator accepted higher cost for this task");
    assert_eq!(over.actor(), "operator:cli");

    for (scope, target) in [("class", "implementation"), ("role", "FORGE")] {
        let mut value = valid();
        value["overrides"] = json!([valid_override(scope, target)]);
        assert!(parse(&value).is_ok(), "{scope}");
    }

    for (scope, target) in [("task", "bad id"), ("class", "nope"), ("role", "forge")] {
        let mut value = valid();
        value["overrides"] = json!([valid_override(scope, target)]);
        assert_invalid(&value);
    }

    let mut value = valid();
    value["overrides"] = json!([valid_override("bogus", "T3")]);
    assert_invalid(&value);

    let mut value = valid();
    value["overrides"] = json!([valid_override("task", "T3")]);
    value["overrides"][0]["pin_primary"] = json!("missing");
    assert_invalid(&value);

    let mut value = valid();
    value["overrides"] = json!([valid_override("task", "T3")]);
    value["overrides"][0]["disable"] = json!(["missing"]);
    assert_invalid(&value);

    let mut value = valid();
    value["overrides"] = json!([valid_override("task", "T3")]);
    value["overrides"][0]["disable"] = json!(["m-economy", "m-economy"]);
    assert_invalid(&value);

    let mut value = valid();
    value["overrides"] = json!([valid_override("task", "T3")]);
    value["overrides"][0]["pin_primary"] = json!("m-economy");
    value["overrides"][0]["disable"] = json!(["m-economy"]);
    assert_invalid(&value);

    let mut value = valid();
    value["overrides"] = json!([valid_override("task", "T3"), valid_override("task", "T3")]);
    assert_invalid(&value);

    for field in ["reason", "actor"] {
        let mut value = valid();
        value["overrides"] = json!([valid_override("task", "T3")]);
        value["overrides"][0][field] = json!("   ");
        assert_invalid(&value);
    }
}

#[test]
fn caps_overrides_and_bounds_their_text() {
    let mut value = valid();
    value["overrides"] = json!(
        (0..65)
            .map(|i| valid_override("task", &format!("T{i}")))
            .collect::<Vec<_>>()
    );
    assert_invalid(&value);

    let mut value = valid();
    value["overrides"] = json!([valid_override("task", "T3")]);
    value["overrides"][0]["reason"] = json!("a".repeat(512));
    value["overrides"][0]["actor"] = json!("a".repeat(128));
    assert!(parse(&value).is_ok());

    let mut value = valid();
    value["overrides"] = json!([valid_override("task", "T3")]);
    value["overrides"][0]["reason"] = json!("a".repeat(513));
    assert_invalid(&value);

    let mut value = valid();
    value["overrides"] = json!([valid_override("task", "T3")]);
    value["overrides"][0]["actor"] = json!("a".repeat(129));
    assert_invalid(&value);
}

#[test]
fn accepts_an_absent_or_empty_override_list() {
    let mut value = valid();
    remove(&mut value, "overrides");
    assert!(parse(&value).unwrap().overrides().is_empty());

    let mut value = valid();
    value["overrides"] = json!([]);
    assert!(parse(&value).unwrap().overrides().is_empty());
}

#[test]
fn cost_tiers_are_ordered() {
    assert!(CostTier::Economy < CostTier::Standard);
    assert!(CostTier::Standard < CostTier::Premium);
}
