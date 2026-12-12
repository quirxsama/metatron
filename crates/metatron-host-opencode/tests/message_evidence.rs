//! Public-surface checks for the per-assistant message evidence view.
//!
//! The evidence type is intentionally opaque: callers receive it from
//! `HostMessage::assistant_evidence` and read it only through its named
//! accessors. These tests use that surface exactly as a downstream consumer
//! would, with hand-built `HostMessage` items rather than a live host.

use metatron_host_opencode::{HostMessage, ModelRef, ReportedCost, SessionId, TokenUsage};
use serde_json::{Value, json};

fn message(raw: Value) -> HostMessage {
    HostMessage {
        id: raw
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        kind: raw
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        session_id: raw
            .get("sessionID")
            .and_then(Value::as_str)
            .map(str::to_owned),
        raw,
    }
}

fn assistant_raw() -> Value {
    json!({
        "id": "msg_1",
        "type": "assistant",
        "sessionID": "ses_0123456789abcdef",
        "agent": "build",
        "model": {"providerID": "opencode-go", "id": "deepseek-v4.1-flash"},
        "tokens": {"input": 10, "output": 20, "reasoning": 3, "cache": {"read": 4, "write": 5}},
        "cost": 0.0,
        "content": []
    })
}

#[test]
fn a_complete_assistant_item_yields_bounded_evidence() {
    let evidence = message(assistant_raw())
        .assistant_evidence()
        .expect("a well-formed assistant item is evidence");

    assert_eq!(evidence.message_id(), "msg_1");
    assert_eq!(
        evidence.session_id().map(SessionId::as_str),
        Some("ses_0123456789abcdef")
    );
    assert_eq!(evidence.agent(), Some("build"));
    assert_eq!(
        evidence.resolved_model(),
        Some(&ModelRef::new("opencode-go", "deepseek-v4.1-flash"))
    );
    assert_eq!(
        evidence.reported_tokens(),
        Some(TokenUsage {
            input: 10,
            output: 20,
            reasoning: 3,
            cache_read: 4,
            cache_write: 5,
        })
    );
    assert_eq!(
        evidence.reported_cost(),
        ReportedCost::Advisory { amount: 0.0 }
    );
    assert_eq!(
        evidence.reported_cost().advisory_amount(),
        Some(0.0),
        "a reported zero stays advisory, never actual spend"
    );
}

#[test]
fn a_nonassistant_item_yields_no_evidence() {
    for kind in ["user", "idle", "assistant.delta"] {
        let raw = json!({
            "id": "msg_1",
            "type": kind,
            "sessionID": "ses_0123456789abcdef",
            "tokens": {"input": 1, "output": 2, "reasoning": 3, "cache": {"read": 4, "write": 5}}
        });
        assert!(
            message(raw).assistant_evidence().is_none(),
            "{kind:?} is not assistant evidence"
        );
    }
}

#[test]
fn bad_counters_are_unknown_not_zero() {
    let invalid = [
        (
            "missing counter",
            json!({"output": 1, "reasoning": 1, "cache": {"read": 1, "write": 1}}),
        ),
        (
            "negative counter",
            json!({"input": -1, "output": 1, "reasoning": 1, "cache": {"read": 1, "write": 1}}),
        ),
        (
            "fractional counter",
            json!({"input": 1.5, "output": 1, "reasoning": 1, "cache": {"read": 1, "write": 1}}),
        ),
        (
            "string counter",
            json!({"input": "1", "output": 1, "reasoning": 1, "cache": {"read": 1, "write": 1}}),
        ),
        (
            "cache missing",
            json!({"input": 1, "output": 1, "reasoning": 1}),
        ),
        (
            "overflowing counter",
            json!({"input": 1e20, "output": 1, "reasoning": 1, "cache": {"read": 1, "write": 1}}),
        ),
    ];

    for (label, tokens) in invalid {
        let mut raw = assistant_raw();
        raw["tokens"] = tokens;
        let evidence = message(raw)
            .assistant_evidence()
            .unwrap_or_else(|| panic!("{label}: the identity should stay usable"));
        assert_eq!(
            evidence.reported_tokens(),
            None,
            "{label}: an unusable report is unknown, never zero"
        );
    }
}

#[test]
fn an_envelope_mismatch_yields_no_evidence() {
    let cases = [
        ("raw id", {
            let mut raw = assistant_raw();
            raw["id"] = json!("msg_2");
            raw
        }),
        ("raw type", {
            let mut raw = assistant_raw();
            raw["type"] = json!("user");
            raw
        }),
        ("raw session", {
            let mut raw = assistant_raw();
            raw["sessionID"] = json!("ses_other");
            raw
        }),
    ];

    for (label, raw) in cases {
        let host_message = HostMessage {
            id: "msg_1".to_owned(),
            kind: "assistant".to_owned(),
            session_id: Some("ses_0123456789abcdef".to_owned()),
            raw,
        };
        assert!(
            host_message.assistant_evidence().is_none(),
            "{label} disagreement must not be turned into evidence"
        );
    }
}

#[test]
fn missing_usage_is_unknown_not_zero() {
    let mut raw = assistant_raw();
    raw.as_object_mut().unwrap().remove("tokens");
    raw.as_object_mut().unwrap().remove("cost");
    let evidence = message(raw)
        .assistant_evidence()
        .expect("the identity is still usable");
    assert_eq!(evidence.reported_tokens(), None);
    assert_eq!(evidence.reported_cost(), ReportedCost::Unavailable);
}
