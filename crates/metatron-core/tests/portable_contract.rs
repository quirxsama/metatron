//! Offline composition only: no worker behavior or host permissions are exercised.

use metatron_core::{plan::ValidatedPlan, prompt};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const PROTOCOL: &str = include_str!("../../../metatron/references/agent-dispatch.md");
const PROFILES: [&str; 6] = [
    include_str!("../../../metatron/agents/scout.md"),
    include_str!("../../../metatron/agents/visionary.md"),
    include_str!("../../../metatron/agents/architect.md"),
    include_str!("../../../metatron/agents/forge.md"),
    include_str!("../../../metatron/agents/oracle.md"),
    include_str!("../../../metatron/agents/sentinel.md"),
];

#[test]
fn native_contract_preserves_portable_rules_profile_assignment_and_handoff() {
    let mut fixture: Value =
        serde_json::from_str(include_str!("../../../metatron/examples/feature.json")).unwrap();
    fixture["approvals"] = json!(["Run approval"]);
    for task in fixture["tasks"].as_array_mut().unwrap() {
        task["non_goals"] = json!(["No deployment"]);
        task["approvals"] = json!(["Task approval"]);
        task["stop_conditions"] = json!(["Stop if scope changes"]);
    }
    let validated = ValidatedPlan::parse(&fixture.to_string()).unwrap();
    let plan = validated.plan();

    // Native carries the portable preamble's opening identity in structured task data.
    let (_, quote) = PROTOCOL.split_once("\n> You are worker ").unwrap();
    let (quote, _) = quote.split_once("\n\n").unwrap();
    let (_, rules) = quote.split_once("\n> ").unwrap();
    let rules = rules.replace("\n> ", "\n");
    let (_, handoff) = PROTOCOL.split_once("## Standard handoff JSON\n").unwrap();

    let mut seen = BTreeSet::new();
    for (index, task) in plan.tasks.iter().enumerate() {
        let expected = &fixture["tasks"][index];
        let role = expected["role"].as_str().unwrap();
        let angel = expected["archangel"].as_str().unwrap();
        let heading = format!("# {role} — {angel}");
        let (text, _) = prompt::compile("feature", task, &plan.approvals).unwrap();
        let (policy, data) = text.split_once("# Task data (JSON)\n").unwrap();
        let (data, report) = data.split_once("## Standard handoff JSON\n").unwrap();

        let profiles: Vec<_> = PROFILES
            .into_iter()
            .filter(|profile| text.contains(profile))
            .collect();
        assert_eq!(profiles.len(), 1, "{role}: expected one portable profile");
        let profile = profiles[0];
        assert_eq!(profile.lines().next(), Some(heading.as_str()));
        assert_eq!(text.matches(profile).count(), 1, "{role}: repeated profile");
        let (preamble, _) = policy.split_once(profile).unwrap();
        assert!(preamble.contains(&rules), "{role}: missing portable rules");
        seen.insert(role);

        let payload: Value =
            serde_json::from_str(data.trim().lines().next_back().unwrap()).unwrap();
        assert_eq!(payload["run_id"], "feature", "{role}");
        assert_eq!(&payload["task"], expected, "{role}");
        assert_eq!(payload["run_approvals"], fixture["approvals"], "{role}");
        assert_eq!(report.trim(), handoff.trim(), "{role}");
    }
    assert_eq!(seen.len(), PROFILES.len());
}
