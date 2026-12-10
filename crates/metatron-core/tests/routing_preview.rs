//! Read-only policy preview: the §3.4 artifact as an input, the §3.5 selection
//! vocabulary as the reported intent, and §3.9's refusal classes.
//!
//! These tests compile a real artifact with the offline compiler and then only
//! read it. The clock is an explicit parameter, never a syscall, so an expiry
//! assertion is deterministic. Digests are re-derived from the artifact bytes
//! with an independent `serde_json::Value` → canonical conversion so a refusal
//! assertion never trusts the code under test.

use metatron_core::plan::ValidatedPlan;
use metatron_core::routing::canonical::{ArtifactDomain, CanonicalValue};
use metatron_core::routing::capability::HostSnapshot;
use metatron_core::routing::compile::{RefusalClass, compile};
use metatron_core::routing::preset::Preset;
use metatron_core::routing::preview::{
    CODE_DIGEST_MISMATCH, CODE_INVALID, CODE_PLAN_MISMATCH, CODE_UNSUPPORTED_VERSION,
    MAX_ARTIFACT_BYTES, PolicyArtifact, PreviewIntent,
};
use serde_json::{Value, json};

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

const OBSERVED_AT: u64 = 1_700_000_000;
const AVAILABILITY_TTL_S: u64 = 300;
const DEADLINE: u64 = OBSERVED_AT + AVAILABILITY_TTL_S;

fn model(id: &str, tier: &str) -> Value {
    json!({
        "id": id,
        "provider": "opencode",
        "model": format!("host-{id}"),
        "cost_tier": tier,
        "family": null,
    })
}

fn preset() -> Preset {
    let value = json!({
        "preset_version": 1,
        "preset_id": "community-default",
        "selection_mode": "preferred",
        "unknown_capability_policy": "allow_unknown",
        "freshness": { "capability_ttl_s": 86_400, "availability_ttl_s": AVAILABILITY_TTL_S },
        "models": [
            model("m-a", "standard"),
            model("m-b", "economy"),
            model("m-c", "premium"),
        ],
        "routes": [{
            "route_id": "forge-default",
            "class": "implementation",
            "primary": "m-a",
            "fallbacks": ["m-b"],
            "escalation": "m-c",
        }],
        "fallback": {
            "on_route_failure": "next_fallback",
            "on_attempt_failure": "escalate_once",
            "max_fallbacks": 2,
            "max_escalations": 1,
        },
        "spend": { "max_dispatches": 12, "max_cost_tier": "premium" },
    });
    Preset::parse(&value.to_string()).expect("preset")
}

fn task(id: &str) -> Value {
    json!({
        "id": id,
        "role": "FORGE",
        "archangel": "MICHAEL",
        "goal": format!("goal {id}"),
        "depends_on": [],
        "reads": [],
        "writes": [format!("src/{id}.rs")],
        "checks": ["tests"],
        "skills": [],
    })
}

fn plan(ids: &[&str]) -> ValidatedPlan {
    let value = json!({
        "plan_version": 2,
        "mode": "Standard",
        "run_id": "run",
        "max_parallel": 2,
        "max_dispatches": 12,
        "tasks": ids.iter().map(|id| task(id)).collect::<Vec<_>>(),
    });
    ValidatedPlan::parse(&value.to_string()).expect("plan")
}

fn snapshot() -> HostSnapshot {
    let value = json!({
        "snapshot_version": 1,
        "observed_at_unix_s": OBSERVED_AT,
        "host": { "features": { "catalog_complete": true } },
        "providers": [{
            "provider_id": "opencode",
            "auth_status": "ready",
            "models": [
                {"model_id": "host-m-a", "availability": "available"},
                {"model_id": "host-m-b", "availability": "available"},
                {"model_id": "host-m-c", "availability": "available"},
            ],
        }],
    });
    HostSnapshot::parse(&value.to_string()).expect("snapshot")
}

fn artifact(plan: &ValidatedPlan, with_snapshot: bool) -> String {
    let snapshot = with_snapshot.then(snapshot);
    compile(plan, &preset(), snapshot.as_ref())
        .expect("compile")
        .canonical_json()
}

// ---------------------------------------------------------------------------
// Independent canonical helpers (§3.8), never the preview module's builders
// ---------------------------------------------------------------------------

fn canonical(value: &Value) -> CanonicalValue {
    match value {
        Value::Null => CanonicalValue::Null,
        Value::Bool(flag) => CanonicalValue::Bool(*flag),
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

/// Re-signs a mutated artifact so a structural assertion is tested against a
/// body whose digest honestly matches it.
fn resign(value: &mut Value) {
    value.as_object_mut().unwrap().remove("policy_digest");
    let digest = canonical(value).digest(ArtifactDomain::Policy);
    value["policy_digest"] = json!(digest);
}

// ---------------------------------------------------------------------------
// Reporting
// ---------------------------------------------------------------------------

#[test]
fn preview_reports_the_frozen_chain_per_task_in_plan_order() {
    let plan = plan(&["build", "harden"]);
    let source = artifact(&plan, true);
    let policy: Value = serde_json::from_str(&source).expect("artifact JSON");
    let artifact = PolicyArtifact::parse(&source).expect("parse");
    let report = artifact.preview(&plan, OBSERVED_AT + 60).expect("preview");

    assert_eq!(report.policy_digest(), artifact.policy_digest());
    assert_eq!(
        report.policy_digest(),
        policy["policy_digest"].as_str().unwrap()
    );
    assert_eq!(
        report.plan_digest(),
        policy["plan_digest"].as_str().unwrap()
    );
    assert_eq!(report.valid_until_unix_s(), Some(DEADLINE));
    assert!(!report.expired());

    let decisions = report.decisions();
    assert_eq!(decisions.len(), 6, "one entry per chain slot per task");
    let shape: Vec<(&str, PreviewIntent, &str, &str)> = decisions
        .iter()
        .map(|decision| {
            (
                decision.task(),
                decision.intent(),
                decision.provider(),
                decision.model(),
            )
        })
        .collect();
    assert_eq!(
        shape,
        vec![
            ("build", PreviewIntent::Primary, "opencode", "host-m-a"),
            ("build", PreviewIntent::Fallback, "opencode", "host-m-b"),
            ("build", PreviewIntent::Escalation, "opencode", "host-m-c"),
            ("harden", PreviewIntent::Primary, "opencode", "host-m-a"),
            ("harden", PreviewIntent::Fallback, "opencode", "host-m-b"),
            ("harden", PreviewIntent::Escalation, "opencode", "host-m-c"),
        ]
    );
    assert!(
        decisions
            .iter()
            .all(|decision| decision.reason() == "route:forge-default")
    );
    assert_eq!(PreviewIntent::Primary.as_str(), "primary");
    assert_eq!(PreviewIntent::Fallback.as_str(), "fallback");
    assert_eq!(PreviewIntent::Escalation.as_str(), "escalation");
}

#[test]
fn preview_refuses_a_policy_compiled_for_a_different_plan() {
    let source = artifact(&plan(&["build"]), true);
    let error = PolicyArtifact::parse(&source)
        .expect("parse")
        .preview(&plan(&["other"]), OBSERVED_AT)
        .expect_err("a foreign plan must be refused");
    assert_eq!(error.code(), CODE_PLAN_MISMATCH);
    assert_eq!(error.class(), RefusalClass::UnsupportedEdition);
    assert_eq!(error.class().exit_code(), 5);
}

// ---------------------------------------------------------------------------
// Expiry is reported, never inferred from a process exit status
// ---------------------------------------------------------------------------

#[test]
fn preview_reports_expiry_exactly_at_the_computed_deadline() {
    let plan = plan(&["build"]);
    let source = artifact(&plan, true);

    let before = PolicyArtifact::parse(&source)
        .unwrap()
        .preview(&plan, DEADLINE - 1)
        .expect("one second before the deadline");
    assert!(!before.expired());
    assert_eq!(before.valid_until_unix_s(), Some(DEADLINE));

    // §3.4: activation and reservation reject a policy at/past its validity.
    let at = PolicyArtifact::parse(&source)
        .unwrap()
        .preview(&plan, DEADLINE)
        .expect("expiry is a report, not a refusal");
    assert!(at.expired());
    assert_eq!(
        at.decisions().len(),
        3,
        "an expired policy stays reportable"
    );

    let past = PolicyArtifact::parse(&source)
        .unwrap()
        .preview(&plan, u64::MAX)
        .expect("expiry is a report, not a refusal");
    assert!(past.expired());
}

#[test]
fn preview_without_a_recorded_deadline_never_expires() {
    let plan = plan(&["build"]);
    let source = artifact(&plan, false);
    let report = PolicyArtifact::parse(&source)
        .unwrap()
        .preview(&plan, u64::MAX)
        .expect("preview");
    assert_eq!(report.valid_until_unix_s(), None);
    assert!(!report.expired());
}

// ---------------------------------------------------------------------------
// Refusals (§3.9 classes)
// ---------------------------------------------------------------------------

#[test]
fn preview_refuses_a_malformed_artifact_with_a_stable_code() {
    let plan = plan(&["build"]);
    for source in [
        String::new(),
        "{".to_owned(),
        "[]".to_owned(),
        "{}".to_owned(),
        json!({"policy_version": 1}).to_string(),
        // A known field of the wrong kind is refused, not coerced.
        json!({
            "policy_version": "1",
            "policy_digest": "0".repeat(64),
            "plan_digest": "0".repeat(64),
        })
        .to_string(),
    ] {
        let error = PolicyArtifact::parse(&source)
            .expect_err(&format!("accepted a malformed artifact: {source:?}"));
        assert_eq!(error.code(), CODE_INVALID, "{source:?}");
        assert_eq!(error.class(), RefusalClass::InvalidInput);
        assert_eq!(error.class().exit_code(), 2);
    }

    let mut value: Value = serde_json::from_str(&artifact(&plan, false)).unwrap();
    value["unexpected"] = json!(true);
    let error = PolicyArtifact::parse(&value.to_string());
    assert_eq!(
        error.expect_err("unknown fields are refused").code(),
        CODE_INVALID
    );
}

#[test]
fn preview_refuses_an_artifact_over_the_size_bound() {
    let source = " ".repeat(MAX_ARTIFACT_BYTES + 1);
    let error = PolicyArtifact::parse(&source).expect_err("oversized artifact");
    assert_eq!(error.code(), CODE_INVALID);
}

#[test]
fn preview_refuses_an_unsupported_policy_version() {
    let plan = plan(&["build"]);
    let mut value: Value = serde_json::from_str(&artifact(&plan, false)).unwrap();
    value["policy_version"] = json!(2);
    let error = PolicyArtifact::parse(&value.to_string()).expect_err("version 2");
    assert_eq!(error.code(), CODE_UNSUPPORTED_VERSION);
    assert_eq!(error.class(), RefusalClass::UnsupportedEdition);
    assert_eq!(error.class().exit_code(), 5);
}

#[test]
fn preview_refuses_a_body_that_does_not_match_its_digest() {
    let plan = plan(&["build"]);
    let mut value: Value = serde_json::from_str(&artifact(&plan, false)).unwrap();
    value["decisions"][0]["primary"]["ref"]["model"] = json!("host-substituted");
    let error = PolicyArtifact::parse(&value.to_string()).expect_err("tampered body");
    assert_eq!(error.code(), CODE_DIGEST_MISMATCH);
    assert_eq!(error.class(), RefusalClass::InvalidInput);
    assert_eq!(error.class().exit_code(), 2);
}

#[test]
fn preview_refuses_a_policy_without_a_decision_for_a_plan_task() {
    let plan = plan(&["build"]);
    let mut value: Value = serde_json::from_str(&artifact(&plan, false)).unwrap();
    value["decisions"] = json!([]);
    resign(&mut value);
    let error = PolicyArtifact::parse(&value.to_string())
        .expect("a re-signed artifact parses")
        .preview(&plan, OBSERVED_AT)
        .expect_err("a missing decision is a structural refusal");
    assert_eq!(error.code(), CODE_INVALID);
}
