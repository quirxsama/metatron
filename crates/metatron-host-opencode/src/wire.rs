//! Wire shapes.
//!
//! These are private: the host's field names (`providerID`, `sessionID`,
//! `admittedSeq`, …) stop at the crate boundary. Decoding is deliberately
//! lenient — no `deny_unknown_fields` anywhere, so a newer host that adds
//! fields keeps working.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::HostError;
use crate::types::{
    Admission, ExecutionOutcome, HostMessage, ModelRef, PermissionEffect, PermissionRule, Prompt,
    ReportedCost, SessionClock, SessionSpec, SessionState, TokenUsage,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct WireModelRef {
    pub(crate) id: String,
    #[serde(rename = "providerID")]
    pub(crate) provider_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) variant: Option<String>,
}

impl From<&ModelRef> for WireModelRef {
    fn from(model: &ModelRef) -> Self {
        Self {
            id: model.id.clone(),
            provider_id: model.provider_id.clone(),
            variant: model.variant.clone(),
        }
    }
}

impl From<WireModelRef> for ModelRef {
    fn from(model: WireModelRef) -> Self {
        Self {
            id: model.id,
            provider_id: model.provider_id,
            variant: model.variant,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct WireLocation {
    pub(crate) directory: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WireEffect {
    Allow,
    Deny,
    Ask,
}

impl From<PermissionEffect> for WireEffect {
    fn from(effect: PermissionEffect) -> Self {
        match effect {
            PermissionEffect::Allow => Self::Allow,
            PermissionEffect::Deny => Self::Deny,
            PermissionEffect::Ask => Self::Ask,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct WireRule {
    pub(crate) action: String,
    pub(crate) resource: String,
    pub(crate) effect: WireEffect,
}

impl From<&PermissionRule> for WireRule {
    fn from(rule: &PermissionRule) -> Self {
        Self {
            action: rule.action.clone(),
            resource: rule.resource.clone(),
            effect: rule.effect.into(),
        }
    }
}

/// `POST /api/session`. Every field except the optionals is sent explicitly.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct WireCreate {
    pub(crate) id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) agent: Option<String>,
    pub(crate) model: WireModelRef,
    pub(crate) location: WireLocation,
    pub(crate) permissions: Vec<WireRule>,
}

impl From<&SessionSpec> for WireCreate {
    fn from(spec: &SessionSpec) -> Self {
        Self {
            id: spec.id.as_str().to_owned(),
            title: spec.title.clone(),
            agent: spec.agent.clone(),
            model: (&spec.model).into(),
            location: WireLocation {
                directory: spec.directory.clone(),
            },
            permissions: spec.permissions.iter().map(WireRule::from).collect(),
        }
    }
}

/// `POST /api/session/{id}/prompt`.
///
/// There is no `model` field on purpose: the live schema is
/// `additionalProperties:false` (probe §6, row 7).
#[derive(Clone, Debug, Serialize)]
pub(crate) struct WirePrompt<'a> {
    pub(crate) text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) delivery: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) resume: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) metadata: Option<&'a Value>,
}

impl<'a> From<&'a Prompt> for WirePrompt<'a> {
    fn from(prompt: &'a Prompt) -> Self {
        Self {
            text: &prompt.text,
            delivery: prompt.delivery.map(|delivery| match delivery {
                crate::types::Delivery::Steer => "steer",
                crate::types::Delivery::Queue => "queue",
            }),
            resume: prompt.resume,
            id: prompt.id.as_deref(),
            metadata: prompt.metadata.as_ref(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct WireSetModel {
    pub(crate) model: WireModelRef,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct WireAdmission {
    /// Required: an admission without an identity is not a success.
    pub(crate) id: String,
    #[serde(default, rename = "sessionID")]
    pub(crate) session_id: Option<String>,
    #[serde(default, rename = "admittedSeq")]
    pub(crate) seq: Option<u64>,
}

impl From<WireAdmission> for Admission {
    fn from(admission: WireAdmission) -> Self {
        Self {
            id: admission.id,
            session_id: admission.session_id,
            seq: admission.seq,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
pub(crate) struct WireInterrupt {
    pub(crate) interrupted: bool,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub(crate) struct WireCache {
    #[serde(default)]
    pub(crate) read: u64,
    #[serde(default)]
    pub(crate) write: u64,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub(crate) struct WireTokens {
    #[serde(default)]
    pub(crate) input: u64,
    #[serde(default)]
    pub(crate) output: u64,
    #[serde(default)]
    pub(crate) reasoning: u64,
    #[serde(default)]
    pub(crate) cache: WireCache,
}

impl From<WireTokens> for TokenUsage {
    fn from(tokens: WireTokens) -> Self {
        Self {
            input: tokens.input,
            output: tokens.output,
            reasoning: tokens.reasoning,
            cache_read: tokens.cache.read,
            cache_write: tokens.cache.write,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub(crate) struct WireClock {
    #[serde(default)]
    pub(crate) created: Option<i64>,
    #[serde(default)]
    pub(crate) updated: Option<i64>,
    #[serde(default)]
    pub(crate) busy: Option<i64>,
    #[serde(default)]
    pub(crate) idle: Option<i64>,
}

/// `data` of `GET /api/session/{id}` and of `POST /api/session`.
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct WireSession {
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) model: Option<WireModelRef>,
    #[serde(default)]
    pub(crate) cost: Option<f64>,
    #[serde(default)]
    pub(crate) tokens: Option<WireTokens>,
    #[serde(default)]
    pub(crate) outcome: Option<Value>,
    #[serde(default, rename = "projectID")]
    pub(crate) project_id: Option<String>,
    #[serde(default)]
    pub(crate) location: Option<WireLocation>,
    #[serde(default)]
    pub(crate) time: Option<WireClock>,
}

impl From<WireSession> for SessionState {
    fn from(session: WireSession) -> Self {
        let time = session.time.unwrap_or_default();
        Self {
            id: session.id,
            model: session.model.map(ModelRef::from),
            cost: ReportedCost::from_reported(session.cost),
            tokens: session.tokens.map(TokenUsage::from),
            outcome: session
                .outcome
                .as_ref()
                .and_then(Value::as_str)
                .map(ExecutionOutcome::parse),
            project_id: session.project_id,
            directory: session.location.map(|location| location.directory),
            time: SessionClock {
                created: time.created,
                updated: time.updated,
                busy: time.busy,
                idle: time.idle,
            },
        }
    }
}

/// One `/api/event` frame.
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct WireEventEnvelope {
    pub(crate) id: String,
    #[serde(rename = "type")]
    pub(crate) kind: String,
    /// Kept untyped: it is an ordering hint, not something to fail over.
    #[serde(default)]
    pub(crate) created: Option<Value>,
    #[serde(default)]
    pub(crate) data: Option<Value>,
    #[serde(default)]
    pub(crate) durable: Option<WireDurable>,
    /// `reason` sits inside `data` in the probed payload; guarding the top
    /// level too costs nothing and keeps an interrupt reason from being lost if
    /// the host ever hoists it.
    #[serde(default)]
    pub(crate) reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct WireDurable {
    #[serde(default)]
    pub(crate) seq: Option<Value>,
}

impl WireEventEnvelope {
    pub(crate) fn created_millis(&self) -> Option<i64> {
        self.created.as_ref().and_then(Value::as_i64)
    }

    pub(crate) fn seq(&self) -> Option<u64> {
        self.durable
            .as_ref()
            .and_then(|durable| durable.seq.as_ref())
            .and_then(Value::as_u64)
    }

    pub(crate) fn payload(&self) -> &Value {
        static NULL: &Value = &Value::Null;
        self.data.as_ref().unwrap_or(NULL)
    }
}

/// `GET /api/info`. Unlike the session endpoints this payload is flat, not
/// wrapped in `data`; `version` is required so an empty object cannot pass as a
/// successful connectivity check.
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct WireInfo {
    pub(crate) version: String,
    #[serde(default)]
    pub(crate) pid: Option<u32>,
    #[serde(default)]
    pub(crate) hostname: Option<String>,
    #[serde(default)]
    pub(crate) urls: Option<Value>,
    #[serde(default)]
    pub(crate) paths: Option<Value>,
    #[serde(default)]
    pub(crate) capabilities: std::collections::BTreeMap<String, Value>,
}

impl From<WireInfo> for crate::types::HostInfo {
    fn from(info: WireInfo) -> Self {
        Self {
            version: info.version,
            pid: info.pid,
            hostname: info.hostname,
            urls: info.urls,
            paths: info.paths,
            capabilities: info.capabilities,
        }
    }
}

/// Strip the `{ "data": … }` envelope the session endpoints use.
pub(crate) fn envelope_data(value: Value) -> Result<Value, HostError> {
    match value {
        Value::Object(mut fields) => fields
            .remove("data")
            .ok_or_else(|| HostError::protocol("response has no `data` field")),
        _ => Err(HostError::protocol("response is not a JSON object")),
    }
}

/// Decode one message item. Item shapes are heterogeneous, so the envelope is
/// extracted by hand and everything else is preserved in `raw`.
///
/// A message without a string `id` or `type` is a protocol error for that item
/// instead of a fabricated placeholder that would look like a real message.
pub(crate) fn host_message(value: Value) -> Result<HostMessage, HostError> {
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| HostError::protocol("message item has no string `id`"))?
        .to_owned();
    let kind = value
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| HostError::protocol("message item has no string `type`"))?
        .to_owned();
    let session_id = value
        .get("sessionID")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Ok(HostMessage {
        id,
        kind,
        session_id,
        raw: value,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_body_matches_the_probed_session_schema() {
        let spec = SessionSpec::new(
            crate::types::SessionId::derive(&["t"]),
            "/tmp/work",
            ModelRef::new("opencode-go", "deepseek-v4.1-flash"),
            vec![PermissionRule::allow_all()],
        );
        let value = serde_json::to_value(WireCreate::from(&spec)).unwrap();
        assert_eq!(value["id"], spec.id.as_str());
        assert_eq!(value["model"]["providerID"], "opencode-go");
        assert_eq!(value["model"]["id"], "deepseek-v4.1-flash");
        assert!(value["model"].get("variant").is_none());
        assert_eq!(value["location"]["directory"], "/tmp/work");
        assert_eq!(value["permissions"][0]["effect"], "allow");
        assert!(value.get("title").is_none());
        assert!(value.get("agent").is_none());
    }

    #[test]
    fn prompt_body_never_carries_a_model_field() {
        let prompt = Prompt::text("do the thing");
        let value = serde_json::to_value(WirePrompt::from(&prompt)).unwrap();
        assert_eq!(value["text"], "do the thing");
        assert!(value.get("model").is_none());
        assert_eq!(value.as_object().unwrap().len(), 1);
    }

    #[test]
    fn session_decoding_keeps_unknown_fields_out_of_the_way() {
        let wire: WireSession = serde_json::from_value(serde_json::json!({
            "id": "ses_1",
            "cost": 0,
            "tokens": {"input": 10, "output": 4, "reasoning": 2, "cache": {"read": 1, "write": 3}},
            "outcome": "interrupted",
            "projectID": "prj_1",
            "location": {"directory": "/w", "workspaceID": "ws"},
            "time": {"created": 1, "updated": 2, "busy": 3, "idle": 4},
            "futureField": {"nested": true}
        }))
        .unwrap();
        let state = SessionState::from(wire);
        assert_eq!(state.cost, ReportedCost::Advisory { amount: 0.0 });
        assert_eq!(state.tokens.map(|tokens| tokens.total()), Some(16));
        assert_eq!(state.tokens.map(|tokens| tokens.cache_write), Some(3));
        assert_eq!(state.outcome, Some(ExecutionOutcome::Interrupted));
        assert_eq!(state.directory.as_deref(), Some("/w"));
        assert!(state.is_idle());
        assert_eq!(
            state.terminal_outcome(),
            Some(&ExecutionOutcome::Interrupted)
        );
    }

    #[test]
    fn absent_cost_and_tokens_are_unavailable_not_zero() {
        let wire: WireSession = serde_json::from_value(serde_json::json!({"id": "ses_1"})).unwrap();
        let state = SessionState::from(wire);
        assert_eq!(state.cost, ReportedCost::Unavailable);
        assert_eq!(state.cost.advisory_amount(), None);
        assert_eq!(state.tokens, None, "an absent token block is unknown");
        assert!(!state.is_idle());
        assert_eq!(state.outcome, None);
    }

    #[test]
    fn a_present_zero_token_block_is_some_zero() {
        let wire: WireSession = serde_json::from_value(serde_json::json!({
            "id": "ses_1",
            "tokens": {"input": 0, "output": 0, "reasoning": 0, "cache": {"read": 0, "write": 0}}
        }))
        .unwrap();
        let state = SessionState::from(wire);
        assert_eq!(state.tokens, Some(TokenUsage::default()));
        assert_eq!(state.tokens.map(|tokens| tokens.total()), Some(0));
    }

    #[test]
    fn message_items_keep_their_payload_and_idle_outcome() {
        let message = host_message(serde_json::json!({
            "id": "msg_1",
            "type": "idle",
            "sessionID": "ses_1",
            "outcome": "interrupted",
            "extra": 1
        }))
        .expect("message");
        assert_eq!(message.kind, "idle");
        assert_eq!(message.session_id.as_deref(), Some("ses_1"));
        assert_eq!(message.outcome(), Some(ExecutionOutcome::Interrupted));
        assert_eq!(message.raw["extra"], 1);
    }

    #[test]
    fn a_message_without_identity_is_a_protocol_error() {
        for broken in [
            serde_json::json!({"type": "assistant"}),
            serde_json::json!({"id": "msg_1"}),
            serde_json::json!({"id": 7, "type": "assistant"}),
        ] {
            assert!(
                matches!(host_message(broken), Err(HostError::Protocol { .. })),
                "a message without a string id and type must not be fabricated"
            );
        }
    }

    #[test]
    fn an_admission_without_an_id_is_not_accepted() {
        assert!(
            serde_json::from_value::<WireAdmission>(serde_json::json!({})).is_err(),
            "empty admission data must not look like success"
        );
        let admission: WireAdmission =
            serde_json::from_value(serde_json::json!({"id": "in_1", "admittedSeq": 3})).unwrap();
        let admission = Admission::from(admission);
        assert_eq!(admission.id, "in_1");
        assert_eq!(admission.seq, Some(3));
    }

    #[test]
    fn envelope_requires_data() {
        assert!(matches!(
            envelope_data(serde_json::json!({"data": {"id": "ses_1"}})),
            Ok(value) if value["id"] == "ses_1"
        ));
        assert!(matches!(
            envelope_data(serde_json::json!({"items": []})),
            Err(HostError::Protocol { .. })
        ));
        assert!(matches!(
            envelope_data(serde_json::json!([1, 2])),
            Err(HostError::Protocol { .. })
        ));
    }
}
