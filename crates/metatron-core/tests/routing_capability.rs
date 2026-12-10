//! Host snapshot parsing (§5.1) and chain capability screening (§3.2 and §3.3
//! step 6).
//!
//! These tests freeze the two contracts of this slice: the strict snapshot
//! parser (absence means unknown, `false` is a real observation) and the pure
//! screening transform that removes or keeps each chain entry before
//! independence and spend are evaluated. Independence (§3.3 step 8), spend
//! (step 9), digests and the policy artifact are out of scope here.

use metatron_core::plan::ValidatedPlan;
use metatron_core::routing::capability::{
    AuthStatus, Availability, CODE_CAPABILITY_UNSATISFIED, CODE_CHAIN_INVALID, CODE_CHAIN_SHAPE,
    CODE_FALLBACK_EXHAUSTED, CODE_SNAPSHOT_INVALID, CODE_SNAPSHOT_IO, CODE_SNAPSHOT_MISSING,
    CODE_SNAPSHOT_TOO_LARGE, CODE_SNAPSHOT_UNSUPPORTED_VERSION, Chain, ChainRequirements,
    EntryStatus, HostSnapshot, MAX_SNAPSHOT_BYTES, ScreenedEntry, SnapshotError, UnknownKind,
    evaluate_chain,
};
use metatron_core::routing::preset::{Preset, Requirement, RouteFailure};
use metatron_core::routing::resolve::resolve_routes;
use serde_json::{Value, json};

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

fn full_caps() -> Value {
    json!({
        "context_tokens": 200_000,
        "max_output_tokens": 8_192,
        "tool_calling": true,
        "structured_output": true,
        "streaming": true,
        "vision_input": true,
    })
}

fn model(model_id: &str, availability: &str, capabilities: Value) -> Value {
    json!({
        "model_id": model_id,
        "availability": availability,
        "capabilities": capabilities,
    })
}

/// A one-provider snapshot with a ready `opencode` account.
fn snapshot_doc(catalog: Option<&str>, models: Vec<Value>) -> Value {
    let mut features = serde_json::Map::new();
    if let Some(catalog) = catalog {
        features.insert("catalog_complete".to_string(), json!(catalog));
    }
    json!({
        "snapshot_version": 1,
        "host": { "features": Value::Object(features) },
        "observed_at_unix_s": 1_735_600_000u64,
        "providers": [{
            "provider_id": "opencode",
            "auth_status": "ready",
            "models": models,
        }],
    })
}

fn snapshot_of(catalog: Option<&str>, models: Vec<Value>) -> HostSnapshot {
    let document = snapshot_doc(catalog, models);
    HostSnapshot::parse(&document.to_string()).expect("valid snapshot")
}

fn parse_error(document: &Value) -> SnapshotError {
    HostSnapshot::parse(&document.to_string()).expect_err("snapshot must be refused")
}

fn route() -> Value {
    json!({
        "route_id": "forge",
        "role": "FORGE",
        "primary": "m-a",
        "fallbacks": ["m-b", "m-c"],
        "escalation": "m-d",
    })
}

fn preset_with_policy(
    policy: &str,
    mode: &str,
    on_route: &str,
    on_attempt: &str,
    route: Value,
) -> Preset {
    let models: Vec<Value> = [
        ("m-a", "host-a"),
        ("m-b", "host-b"),
        ("m-c", "host-c"),
        ("m-d", "host-d"),
        ("m-e", "host-e"),
    ]
    .iter()
    .map(|(id, host_model)| {
        json!({
            "id": id,
            "provider": "opencode",
            "model": host_model,
            "cost_tier": "standard",
            "family": null,
        })
    })
    .collect();
    let value = json!({
        "preset_version": 1,
        "preset_id": "community-default",
        "selection_mode": mode,
        "unknown_capability_policy": policy,
        "models": models,
        "routes": [route],
        "fallback": {
            "on_route_failure": on_route,
            "on_attempt_failure": on_attempt,
            "max_fallbacks": 3,
            "max_escalations": 1,
        },
        "spend": { "max_dispatches": 12, "max_cost_tier": "premium" },
        "overrides": [],
    });
    Preset::parse(&value.to_string()).expect("valid preset")
}

fn preset_from_route(mode: &str, on_route: &str, on_attempt: &str, route: Value) -> Preset {
    preset_with_policy("require_known", mode, on_route, on_attempt, route)
}

fn preferred() -> Preset {
    preset_from_route("preferred", "next_fallback", "retry_same", route())
}

fn allow_unknown() -> Preset {
    preset_with_policy(
        "allow_unknown",
        "preferred",
        "next_fallback",
        "retry_same",
        route(),
    )
}

fn locked() -> Preset {
    let route = json!({
        "route_id": "forge",
        "role": "FORGE",
        "primary": "m-a",
    });
    preset_from_route("locked", "halt", "halt", route)
}

fn requirements(requirements: Vec<Requirement>) -> ChainRequirements {
    ChainRequirements::new(requirements, None, None)
}

fn ids<T: AsRef<str>>(entries: &[T]) -> Vec<&str> {
    entries.iter().map(|entry| entry.as_ref()).collect()
}

fn entry_ids(entries: &[ScreenedEntry]) -> Vec<&str> {
    entries.iter().map(ScreenedEntry::model).collect()
}

// ---------------------------------------------------------------------------
// §5.1 snapshot parser
// ---------------------------------------------------------------------------

#[test]
fn parses_the_documented_snapshot_shape() {
    let document = json!({
        "snapshot_version": 1,
        "host": {
            "adapter": "opencode",
            "host_version": "2.5.0",
            "probe_contract": "metatron-host-probe/1",
            "features": {
                "explicit_model_selection": true,
                "conductor_model_control": "unknown",
                "per_model_permissions": "unknown",
                "usage_cost": "unknown",
                "availability_events": "unknown",
                "quota_reporting": "unknown",
                "catalog_complete": "unknown",
            },
        },
        "observed_at_unix_s": 1_735_600_000u64,
        "providers": [{
            "provider_id": "opencode",
            "auth_status": "ready",
            "quota": {
                "state": "unknown",
                "remaining_requests": null,
                "reset_at_unix_s": null,
                "source": "host_probe",
                "observed_at_unix_s": 1_735_600_000u64,
            },
            "models": [{
                "model_id": "host-model-id",
                "availability": "available",
                "capabilities": {
                    "context_tokens": 200_000,
                    "max_output_tokens": 8_192,
                    "tool_calling": true,
                    "structured_output": true,
                    "streaming": true,
                    "vision_input": false,
                },
            }],
        }],
    });

    let snapshot = HostSnapshot::parse(&document.to_string()).expect("documented shape parses");
    assert_eq!(snapshot.snapshot_version(), 1);
    assert_eq!(snapshot.observed_at_unix_s(), 1_735_600_000);
    // The wire token `unknown` is one representation of absence, not a value.
    assert_eq!(snapshot.catalog_complete(), None);

    let provider = &snapshot.providers()[0];
    assert_eq!(provider.provider_id(), "opencode");
    assert_eq!(provider.auth_status(), Some(AuthStatus::Ready));

    let observed = &provider.models()[0];
    assert_eq!(observed.model_id(), "host-model-id");
    assert_eq!(observed.availability(), Some(Availability::Available));
    let capabilities = observed.capabilities().expect("capabilities present");
    assert_eq!(capabilities.context_tokens(), Some(200_000));
    assert_eq!(capabilities.max_output_tokens(), Some(8_192));
    assert_eq!(capabilities.tool_calling(), Some(true));
    assert_eq!(capabilities.structured_output(), Some(true));
    assert_eq!(capabilities.streaming(), Some(true));
    // `false` is an observation, not an absence.
    assert_eq!(capabilities.vision_input(), Some(false));
}

#[test]
fn accepts_the_catalog_flag_as_a_json_boolean() {
    for (wire, expected) in [(json!(true), Some(true)), (json!(false), Some(false))] {
        let mut document = snapshot_doc(None, vec![]);
        document["host"]["features"]["catalog_complete"] = wire;
        let snapshot = HostSnapshot::parse(&document.to_string()).expect("catalog boolean parses");
        assert_eq!(snapshot.catalog_complete(), expected);
    }
}

#[test]
fn refuses_unknown_fields() {
    let mut unknown_capability = snapshot_doc(
        Some("true"),
        vec![model("host-a", "available", full_caps())],
    );
    unknown_capability["providers"][0]["models"][0]["capabilities"]["reasoning_effort"] =
        json!(true);
    assert_eq!(
        parse_error(&unknown_capability).code(),
        CODE_SNAPSHOT_INVALID
    );

    let mut unknown_provider_field = snapshot_doc(Some("true"), vec![]);
    unknown_provider_field["providers"][0]["endpoint"] = json!("https://example.invalid");
    assert_eq!(
        parse_error(&unknown_provider_field).code(),
        CODE_SNAPSHOT_INVALID
    );

    let mut unknown_feature = snapshot_doc(Some("true"), vec![]);
    unknown_feature["host"]["features"]["catalog"] = json!(true);
    assert_eq!(parse_error(&unknown_feature).code(), CODE_SNAPSHOT_INVALID);
}

#[test]
fn refuses_duplicate_fields() {
    let source = r#"{
        "snapshot_version": 1,
        "snapshot_version": 1,
        "observed_at_unix_s": 0,
        "providers": []
    }"#;
    assert_eq!(
        HostSnapshot::parse(source)
            .expect_err("duplicate field refused")
            .code(),
        CODE_SNAPSHOT_INVALID
    );
}

#[test]
fn refuses_a_non_object_snapshot() {
    assert_eq!(
        HostSnapshot::parse("[]").expect_err("array refused").code(),
        CODE_SNAPSHOT_INVALID
    );
    assert_eq!(
        HostSnapshot::parse("null")
            .expect_err("null refused")
            .code(),
        CODE_SNAPSHOT_INVALID
    );
}

#[test]
fn refuses_an_unsupported_version() {
    let mut document = snapshot_doc(Some("true"), vec![]);
    document["snapshot_version"] = json!(2);
    let error = parse_error(&document);
    assert_eq!(error.code(), CODE_SNAPSHOT_UNSUPPORTED_VERSION);
    assert!(
        error
            .to_string()
            .contains(CODE_SNAPSHOT_UNSUPPORTED_VERSION)
    );
}

#[test]
fn refuses_an_oversized_snapshot() {
    let oversized = " ".repeat(MAX_SNAPSHOT_BYTES + 1);
    let error = HostSnapshot::parse(&oversized).expect_err("oversized input refused");
    assert_eq!(error.code(), CODE_SNAPSHOT_TOO_LARGE);
}

#[test]
fn normalizes_every_unknown_token_to_absence() {
    let checked_in_but_unknown = snapshot_doc(
        Some("unknown"),
        vec![json!({
            "model_id": "host-a",
            "availability": "unknown",
        })],
    );
    let snapshot = HostSnapshot::parse(&checked_in_but_unknown.to_string()).expect("parses");
    assert_eq!(snapshot.catalog_complete(), None);
    // `auth_status` is required by the fixture; `availability` and the absent
    // capabilities object are both absence.
    assert_eq!(
        snapshot.providers()[0].auth_status(),
        Some(AuthStatus::Ready)
    );
    assert_eq!(snapshot.providers()[0].models()[0].availability(), None);
    assert!(snapshot.providers()[0].models()[0].capabilities().is_none());
}

#[test]
fn refuses_duplicate_providers_and_models() {
    let mut duplicate_provider = snapshot_doc(Some("true"), vec![]);
    duplicate_provider["providers"] = json!([
        { "provider_id": "opencode" },
        { "provider_id": "opencode" },
    ]);
    assert_eq!(
        parse_error(&duplicate_provider).code(),
        CODE_SNAPSHOT_INVALID
    );

    let mut duplicate_model = snapshot_doc(
        Some("true"),
        vec![model("host-a", "available", full_caps())],
    );
    duplicate_model["providers"][0]["models"] = json!([
        { "model_id": "host-a" },
        { "model_id": "host-a" },
    ]);
    assert_eq!(parse_error(&duplicate_model).code(), CODE_SNAPSHOT_INVALID);
}

#[test]
fn refuses_blank_and_oversized_provider_or_model_ids() {
    let mut blank_provider = snapshot_doc(Some("true"), vec![]);
    blank_provider["providers"][0]["provider_id"] = json!(" ");
    assert_eq!(parse_error(&blank_provider).code(), CODE_SNAPSHOT_INVALID);

    let mut blank_model = snapshot_doc(Some("true"), vec![]);
    blank_model["providers"][0]["models"] = json!([{ "model_id": "host\na" }]);
    assert_eq!(parse_error(&blank_model).code(), CODE_SNAPSHOT_INVALID);

    let mut oversized_model = snapshot_doc(Some("true"), vec![]);
    oversized_model["providers"][0]["models"] = json!([{ "model_id": "m".repeat(129) }]);
    assert_eq!(parse_error(&oversized_model).code(), CODE_SNAPSHOT_INVALID);
}

#[test]
fn omitting_unknown_fields_survives_a_round_trip() {
    let source = snapshot_doc(
        Some("unknown"),
        vec![json!({
            "model_id": "host-a",
            "capabilities": { "tool_calling": true },
        })],
    )
    .to_string();
    let parsed = HostSnapshot::parse(&source).expect("parses");
    assert_eq!(parsed.catalog_complete(), None);
    assert_eq!(parsed.providers()[0].models()[0].availability(), None);
    assert_eq!(
        parsed.providers()[0].models()[0]
            .capabilities()
            .expect("capabilities present")
            .tool_calling(),
        Some(true)
    );

    let emitted = parsed.to_json().expect("serializes");
    assert!(!emitted.contains("null"), "no null stand-ins: {emitted}");
    assert!(!emitted.contains("unknown"), "no unknown tokens: {emitted}");
    assert_eq!(HostSnapshot::parse(&emitted).expect("reparses"), parsed);
}

#[test]
fn io_code_exists_for_adapter_read_failures() {
    // `parse` never returns this code; the adapter attributes a read failure.
    let error = SnapshotError::io("host snapshot file could not be read");
    assert_eq!(error.code(), CODE_SNAPSHOT_IO);
}

// ---------------------------------------------------------------------------
// §3.2 / §3.3 step 6: boolean requirements
// ---------------------------------------------------------------------------

#[test]
fn boolean_true_satisfies_the_requirement() {
    let chain = Chain::new("m-a").with_requirements(requirements(vec![Requirement::ToolCalling]));
    let snapshot = snapshot_of(
        Some("true"),
        vec![model("host-a", "available", full_caps())],
    );

    let outcome = evaluate_chain(&chain, &preferred(), Some(&snapshot)).expect("compiles");
    assert_eq!(outcome.chain().primary().model(), "m-a");
    assert_eq!(outcome.chain().primary().status(), EntryStatus::Verified);
    assert!(outcome.unknowns().is_empty());
    assert!(outcome.diagnostics().is_empty());
}

#[test]
fn boolean_false_removes_the_primary_and_refuses() {
    let chain = Chain::new("m-a").with_requirements(requirements(vec![Requirement::ToolCalling]));
    let snapshot = snapshot_of(
        Some("true"),
        vec![model(
            "host-a",
            "available",
            json!({ "tool_calling": false }),
        )],
    );

    let error = evaluate_chain(&chain, &preferred(), Some(&snapshot)).expect_err("primary removed");
    assert_eq!(error.code(), CODE_CAPABILITY_UNSATISFIED);
    assert_eq!(error.model(), Some("m-a"));
    assert_eq!(error.task(), None);
}

#[test]
fn boolean_false_removes_a_fallback_and_shortens_the_chain() {
    let chain = Chain::new("m-a")
        .with_fallbacks(vec!["m-b".into(), "m-c".into()])
        .with_requirements(requirements(vec![Requirement::StructuredOutput]));
    let snapshot = snapshot_of(
        Some("true"),
        vec![
            model("host-a", "available", full_caps()),
            model("host-b", "available", json!({ "structured_output": false })),
            model("host-c", "available", full_caps()),
        ],
    );

    let outcome = evaluate_chain(&chain, &preferred(), Some(&snapshot)).expect("compiles");
    assert_eq!(entry_ids(outcome.chain().fallbacks()), ["m-c"]);
    assert_eq!(
        outcome.requested_route_failure(),
        RouteFailure::NextFallback
    );
    assert_eq!(
        outcome.effective_route_failure(),
        RouteFailure::NextFallback
    );
    assert!(outcome.diagnostics().is_empty(), "a fallback remains");
}

#[test]
fn absent_boolean_is_unknown_and_refuses_under_require_known() {
    let chain = Chain::new("m-a").with_requirements(requirements(vec![Requirement::Streaming]));
    let snapshot = snapshot_of(
        Some("true"),
        vec![model(
            "host-a",
            "available",
            json!({ "tool_calling": true }),
        )],
    );

    let error = evaluate_chain(&chain, &preferred(), Some(&snapshot)).expect_err("unknown refuses");
    assert_eq!(error.code(), CODE_CAPABILITY_UNSATISFIED);
    assert_eq!(error.model(), Some("m-a"));
}

#[test]
fn absent_boolean_is_unknown_allowed_under_allow_unknown() {
    let chain = Chain::new("m-a")
        .with_task("T1")
        .with_requirements(requirements(vec![Requirement::VisionInput]));
    let snapshot = snapshot_of(
        Some("true"),
        vec![model(
            "host-a",
            "available",
            json!({ "tool_calling": true }),
        )],
    );

    let outcome = evaluate_chain(&chain, &allow_unknown(), Some(&snapshot)).expect("compiles");
    assert_eq!(
        outcome.chain().primary().status(),
        EntryStatus::UnknownAllowed
    );
    assert_eq!(outcome.unknowns().len(), 1);
    assert_eq!(outcome.unknowns()[0].task(), Some("T1"));
    assert_eq!(outcome.unknowns()[0].model(), "m-a");
    assert_eq!(
        outcome.unknowns()[0].kind(),
        UnknownKind::Requirement(Requirement::VisionInput)
    );
}

// ---------------------------------------------------------------------------
// §3.2: numeric minimums
// ---------------------------------------------------------------------------

#[test]
fn numeric_minimum_is_inclusive() {
    let chain = Chain::new("m-a").with_requirements(ChainRequirements::new(
        vec![],
        Some(128_000),
        Some(8_192),
    ));
    let snapshot = snapshot_of(
        Some("true"),
        vec![model(
            "host-a",
            "available",
            json!({ "context_tokens": 128_000, "max_output_tokens": 8_192 }),
        )],
    );

    let outcome = evaluate_chain(&chain, &preferred(), Some(&snapshot)).expect("equal satisfies");
    assert_eq!(outcome.chain().primary().status(), EntryStatus::Verified);
    assert!(outcome.unknowns().is_empty());
}

#[test]
fn one_below_the_numeric_minimum_is_unsatisfied() {
    let context =
        Chain::new("m-a").with_requirements(ChainRequirements::new(vec![], Some(128_000), None));
    let snapshot = snapshot_of(
        Some("true"),
        vec![model(
            "host-a",
            "available",
            json!({ "context_tokens": 127_999 }),
        )],
    );
    assert_eq!(
        evaluate_chain(&context, &preferred(), Some(&snapshot))
            .expect_err("context short")
            .code(),
        CODE_CAPABILITY_UNSATISFIED
    );

    let output =
        Chain::new("m-a").with_requirements(ChainRequirements::new(vec![], None, Some(8_192)));
    let snapshot = snapshot_of(
        Some("true"),
        vec![model(
            "host-a",
            "available",
            json!({ "max_output_tokens": 8_191 }),
        )],
    );
    assert_eq!(
        evaluate_chain(&output, &preferred(), Some(&snapshot))
            .expect_err("output short")
            .code(),
        CODE_CAPABILITY_UNSATISFIED
    );
}

#[test]
fn absent_numeric_value_is_unknown() {
    let chain =
        Chain::new("m-a").with_requirements(ChainRequirements::new(vec![], Some(128_000), None));
    let snapshot = snapshot_of(
        Some("true"),
        vec![model(
            "host-a",
            "available",
            json!({ "tool_calling": true }),
        )],
    );

    assert_eq!(
        evaluate_chain(&chain, &preferred(), Some(&snapshot))
            .expect_err("unknown refuses")
            .code(),
        CODE_CAPABILITY_UNSATISFIED
    );

    let outcome = evaluate_chain(&chain, &allow_unknown(), Some(&snapshot)).expect("compiles");
    assert_eq!(
        outcome.chain().primary().status(),
        EntryStatus::UnknownAllowed
    );
    assert_eq!(outcome.unknowns()[0].kind(), UnknownKind::MinContextTokens);
}

// ---------------------------------------------------------------------------
// §3.3 steps 3 and 6: snapshot absence, availability and auth
// ---------------------------------------------------------------------------

#[test]
fn absent_snapshot_with_requirements_refuses_under_require_known() {
    let chain = Chain::new("m-a").with_requirements(requirements(vec![Requirement::ToolCalling]));
    let error = evaluate_chain(&chain, &preferred(), None).expect_err("refused");
    assert_eq!(error.code(), CODE_SNAPSHOT_MISSING);
    assert_eq!(error.model(), Some("m-a"));
}

#[test]
fn absent_snapshot_with_requirements_keeps_every_entry_under_allow_unknown() {
    let chain = Chain::new("m-a")
        .with_fallbacks(vec!["m-b".into()])
        .with_escalation("m-d")
        .with_requirements(requirements(vec![Requirement::ToolCalling]));

    let outcome = evaluate_chain(&chain, &allow_unknown(), None).expect("compiles");
    for entry in std::iter::once(outcome.chain().primary())
        .chain(outcome.chain().fallbacks().iter())
        .chain(outcome.chain().escalation())
    {
        assert_eq!(entry.status(), EntryStatus::UnknownAllowed);
    }
    assert_eq!(entry_ids(outcome.chain().fallbacks()), ["m-b"]);
    assert_eq!(
        outcome.chain().escalation().map(|entry| entry.model()),
        Some("m-d")
    );
    // Availability and auth are unobserved too, so they are recorded.
    assert!(
        outcome
            .unknowns()
            .iter()
            .any(|unknown| unknown.kind() == UnknownKind::Availability)
    );
    assert!(
        outcome
            .unknowns()
            .iter()
            .any(|unknown| unknown.kind() == UnknownKind::Auth)
    );
    assert_eq!(
        outcome.effective_route_failure(),
        RouteFailure::NextFallback
    );
}

#[test]
fn absent_model_in_a_complete_catalog_is_known_unavailable() {
    let chain = Chain::new("m-a").with_fallbacks(vec!["m-b".into()]);
    let snapshot = snapshot_of(
        Some("true"),
        vec![model("host-b", "available", full_caps())],
    );

    let error = evaluate_chain(&chain, &preferred(), Some(&snapshot))
        .expect_err("complete catalog makes absence known");
    assert_eq!(error.code(), CODE_CAPABILITY_UNSATISFIED);
    assert_eq!(error.model(), Some("m-a"));
}

#[test]
fn absent_model_without_a_complete_catalog_is_unknown() {
    let chain = Chain::new("m-a").with_task("T1");
    let snapshot = snapshot_of(
        Some("false"),
        vec![model("host-b", "available", full_caps())],
    );
    assert_eq!(
        evaluate_chain(&chain, &preferred(), Some(&snapshot))
            .expect_err("unknown refuses")
            .code(),
        CODE_CAPABILITY_UNSATISFIED
    );

    let outcome = evaluate_chain(&chain, &allow_unknown(), Some(&snapshot)).expect("compiles");
    assert_eq!(
        outcome.chain().primary().status(),
        EntryStatus::UnknownAllowed
    );
    assert_eq!(outcome.unknowns()[0].kind(), UnknownKind::Availability);
}

#[test]
fn absent_catalog_flag_leaves_an_absent_model_unknown() {
    let chain = Chain::new("m-a");
    let snapshot = snapshot_of(None, vec![]);

    // No requirement is declared, but unknown availability still refuses under
    // the conservative default (§5.1: availability/auth is a routing gate).
    assert_eq!(
        evaluate_chain(&chain, &preferred(), Some(&snapshot))
            .expect_err("unknown availability refuses")
            .code(),
        CODE_CAPABILITY_UNSATISFIED
    );
    let outcome = evaluate_chain(&chain, &allow_unknown(), Some(&snapshot)).expect("compiles");
    assert_eq!(
        outcome.chain().primary().status(),
        EntryStatus::UnknownAllowed
    );
}

#[test]
fn unavailable_availability_removes_a_fallback() {
    let chain = Chain::new("m-a").with_fallbacks(vec!["m-b".into(), "m-c".into()]);
    let snapshot = snapshot_of(
        Some("true"),
        vec![
            model("host-a", "available", full_caps()),
            model("host-b", "unavailable", full_caps()),
            model("host-c", "available", full_caps()),
        ],
    );

    let outcome = evaluate_chain(&chain, &preferred(), Some(&snapshot)).expect("compiles");
    assert_eq!(entry_ids(outcome.chain().fallbacks()), ["m-c"]);
}

#[test]
fn degraded_availability_stays_in_the_chain() {
    let chain = Chain::new("m-a");
    let snapshot = snapshot_of(Some("true"), vec![model("host-a", "degraded", full_caps())]);

    let outcome = evaluate_chain(&chain, &preferred(), Some(&snapshot)).expect("compiles");
    assert_eq!(outcome.chain().primary().status(), EntryStatus::Verified);
}

#[test]
fn missing_auth_removes_the_primary() {
    let chain = Chain::new("m-a");
    let mut document = snapshot_doc(
        Some("true"),
        vec![model("host-a", "available", full_caps())],
    );
    document["providers"][0]["auth_status"] = json!("missing");
    let snapshot = HostSnapshot::parse(&document.to_string()).expect("parses");

    let error = evaluate_chain(&chain, &preferred(), Some(&snapshot)).expect_err("refused");
    assert_eq!(error.code(), CODE_CAPABILITY_UNSATISFIED);
    assert_eq!(error.model(), Some("m-a"));
}

// ---------------------------------------------------------------------------
// §3.3 step 6: escalation and chain-shape interaction
// ---------------------------------------------------------------------------

#[test]
fn removing_the_required_escalation_refuses() {
    let preset = preset_from_route("preferred", "next_fallback", "escalate_once", route());
    let chain = Chain::new("m-a").with_escalation("m-d");
    let snapshot = snapshot_of(
        Some("true"),
        vec![
            model("host-a", "available", full_caps()),
            model("host-d", "unavailable", full_caps()),
        ],
    );

    let error = evaluate_chain(&chain, &preset, Some(&snapshot)).expect_err("escalation removed");
    assert_eq!(error.code(), CODE_CAPABILITY_UNSATISFIED);
    assert_eq!(error.model(), Some("m-d"));
}

#[test]
fn removing_an_optional_escalation_shortens_the_chain() {
    let chain = Chain::new("m-a").with_escalation("m-d");
    let snapshot = snapshot_of(
        Some("true"),
        vec![
            model("host-a", "available", full_caps()),
            model("host-d", "unavailable", full_caps()),
        ],
    );

    let outcome = evaluate_chain(&chain, &preferred(), Some(&snapshot)).expect("compiles");
    assert!(outcome.chain().escalation().is_none());
}

#[test]
fn removing_the_last_fallback_records_halt_with_a_diagnostic() {
    let chain = Chain::new("m-a")
        .with_task("T1")
        .with_fallbacks(vec!["m-b".into()])
        .with_requirements(requirements(vec![Requirement::ToolCalling]));
    let snapshot = snapshot_of(
        Some("true"),
        vec![
            model("host-a", "available", full_caps()),
            model("host-b", "available", json!({ "tool_calling": false })),
        ],
    );

    let outcome = evaluate_chain(&chain, &preferred(), Some(&snapshot)).expect("compiles");
    assert!(outcome.chain().fallbacks().is_empty());
    assert_eq!(
        outcome.requested_route_failure(),
        RouteFailure::NextFallback
    );
    assert_eq!(outcome.effective_route_failure(), RouteFailure::Halt);
    assert_eq!(outcome.diagnostics().len(), 1);
    assert_eq!(outcome.diagnostics()[0].code(), CODE_FALLBACK_EXHAUSTED);
    assert_eq!(outcome.diagnostics()[0].task(), Some("T1"));
}

#[test]
fn an_already_halted_chain_gets_no_downgrade_diagnostic() {
    let preset = preset_from_route("preferred", "halt", "retry_same", route());
    let chain = Chain::new("m-a").with_fallbacks(vec!["m-b".into()]);
    let snapshot = snapshot_of(
        Some("true"),
        vec![
            model("host-a", "available", full_caps()),
            model("host-b", "unavailable", full_caps()),
        ],
    );

    let outcome = evaluate_chain(&chain, &preset, Some(&snapshot)).expect("compiles");
    assert!(outcome.chain().fallbacks().is_empty());
    assert_eq!(outcome.effective_route_failure(), RouteFailure::Halt);
    assert!(outcome.diagnostics().is_empty(), "halt was requested");
}

#[test]
fn locked_chain_with_a_fallback_is_refused() {
    let chain = Chain::new("m-a").with_fallbacks(vec!["m-b".into()]);
    let error = evaluate_chain(&chain, &locked(), None).expect_err("locked shape");
    assert_eq!(error.code(), CODE_CHAIN_SHAPE);
}

#[test]
fn locked_chain_with_an_escalation_is_refused() {
    let chain = Chain::new("m-a").with_escalation("m-d");
    let error = evaluate_chain(&chain, &locked(), None).expect_err("locked shape");
    assert_eq!(error.code(), CODE_CHAIN_SHAPE);
}

#[test]
fn locked_chain_with_a_single_primary_is_accepted() {
    let snapshot = snapshot_of(
        Some("true"),
        vec![model("host-a", "available", full_caps())],
    );
    let outcome =
        evaluate_chain(&Chain::new("m-a"), &locked(), Some(&snapshot)).expect("locked chain");
    assert_eq!(outcome.chain().primary().model(), "m-a");
    assert!(outcome.chain().fallbacks().is_empty());
    assert!(outcome.chain().escalation().is_none());
}

#[test]
fn a_chain_outside_the_preset_model_table_is_refused() {
    let chain = Chain::new("m-unknown");
    let error = evaluate_chain(&chain, &preferred(), None).expect_err("undeclared model");
    assert_eq!(error.code(), CODE_CHAIN_INVALID);
}

#[test]
fn a_chain_with_duplicate_models_is_refused() {
    let chain = Chain::new("m-a").with_fallbacks(vec!["m-a".into()]);
    let error = evaluate_chain(&chain, &preferred(), None).expect_err("duplicate model");
    assert_eq!(error.code(), CODE_CHAIN_INVALID);
}

#[test]
fn a_chain_with_four_fallbacks_is_refused() {
    let chain = Chain::new("m-a").with_fallbacks(vec![
        "m-b".into(),
        "m-c".into(),
        "m-d".into(),
        "m-e".into(),
    ]);
    let error = evaluate_chain(&chain, &preferred(), None).expect_err("too many fallbacks");
    assert_eq!(error.code(), CODE_CHAIN_INVALID);
}

// ---------------------------------------------------------------------------
// §3.2: no requirement means no capability claim
// ---------------------------------------------------------------------------

#[test]
fn a_chain_without_requirements_compiles_without_a_snapshot_under_allow_unknown() {
    let outcome = evaluate_chain(&Chain::new("m-a"), &allow_unknown(), None).expect("compiles");
    assert_eq!(
        outcome.chain().primary().status(),
        EntryStatus::UnknownAllowed
    );
    assert_eq!(
        outcome.effective_route_failure(),
        RouteFailure::NextFallback
    );
}

#[test]
fn a_chain_without_requirements_refuses_unknown_availability_under_require_known() {
    let error = evaluate_chain(&Chain::new("m-a"), &preferred(), None).expect_err("refused");
    assert_eq!(error.code(), CODE_CAPABILITY_UNSATISFIED);
}

// ---------------------------------------------------------------------------
// Compiler wiring: capability consumes the resolve slice's draft
// ---------------------------------------------------------------------------

fn plan() -> ValidatedPlan {
    let value = json!({
        "mode": "Standard",
        "max_parallel": 4,
        "max_dispatches": 12,
        "tasks": [{
            "id": "T1",
            "role": "FORGE",
            "archangel": "MICHAEL",
            "goal": "goal",
            "depends_on": [],
            "reads": [],
            "writes": [],
            "checks": ["check"],
            "skills": [],
        }],
    });
    ValidatedPlan::parse(&value.to_string()).expect("valid plan")
}

#[test]
fn a_draft_chain_reuses_the_resolve_slice() {
    let route = json!({
        "route_id": "forge",
        "role": "FORGE",
        "primary": "m-a",
        "fallbacks": ["m-b"],
        "escalation": "m-d",
        "requires": ["tool_calling", "vision_input"],
        "min_context_tokens": 128_000,
    });
    let preset = preset_from_route("preferred", "next_fallback", "retry_same", route);
    let drafts = resolve_routes(&plan(), &preset).expect("drafts");
    let chain = Chain::from_draft(&drafts[0]);

    assert_eq!(chain.task(), Some("T1"));
    assert_eq!(chain.primary(), "m-a");
    assert_eq!(ids(chain.fallbacks()), ["m-b"]);
    assert_eq!(chain.escalation(), Some("m-d"));
    assert_eq!(
        chain.requirements().requires(),
        [Requirement::ToolCalling, Requirement::VisionInput]
    );
    assert_eq!(chain.requirements().min_context_tokens(), Some(128_000));

    let snapshot = snapshot_of(
        Some("true"),
        vec![model(
            "host-a",
            "available",
            json!({
                "context_tokens": 200_000,
                "tool_calling": true,
                "vision_input": true,
            }),
        )],
    );
    let outcome = evaluate_chain(&chain, &preset, Some(&snapshot)).expect("compiles");
    assert_eq!(outcome.chain().primary().status(), EntryStatus::Verified);
}
