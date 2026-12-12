//! Host-shaped public types.
//!
//! Every type here is specific to `opencode serve`. None of them is reused as a
//! Metatron domain type: the adapter layer decides what a host session, a host
//! outcome or a reported cost becomes in the core model.

use std::collections::BTreeMap;
use std::fmt;

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::error::HostError;

/// A host session identifier.
///
/// Probe §6: the host validates the prefix — an id that does not start with
/// `ses` is rejected with `422`-style `InvalidRequestError: Expected a string
/// starting with "ses"`. The rest of the charset is our own tightening so that
/// an id can be interpolated into a path without escaping.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionId(String);

impl SessionId {
    /// Parse and validate an id returned by the host or persisted earlier.
    pub fn parse(value: &str) -> Result<Self, HostError> {
        let valid = value.len() > 3
            && value.starts_with("ses")
            && value.len() <= 128
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'));
        if !valid {
            return Err(HostError::InvalidInput(
                "a host session id must start with `ses` and contain only ASCII alphanumerics, `_` or `-`",
            ));
        }
        Ok(Self(value.to_owned()))
    }

    /// Derive the deterministic id for an identity, so a retried create
    /// addresses the session the first attempt made. Probe §5: create is
    /// idempotent by `id`, and "retries are safe".
    ///
    /// The host accepts any id that starts with `ses`; it does not prove that
    /// this client created it. A derived id is therefore *not* an ownership
    /// token and cannot protect against a host that returns a session with a
    /// different identity — [`crate::OpenCodeHost::create_session`] checks the
    /// returned id and directory, and that check is the real defence.
    ///
    /// Parts are separated by a `0xff` byte, which cannot occur inside UTF-8
    /// text, so `["ab", "c"]` and `["a", "bc"]` differ.
    pub fn derive(parts: &[&str]) -> Self {
        Self(format!("ses_{:032x}", fingerprint(parts)))
    }

    /// Derive the id for a core attempt, so a retry of the same attempt
    /// reattaches to the same host session.
    pub fn for_attempt(attempt: &metatron_core::lifecycle::AttemptId) -> Self {
        Self::derive(&[&attempt.run_id, &attempt.task, &attempt.number.to_string()])
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// SHA-256 over the length-independent part sequence, truncated to 128 bits.
///
/// Truncation keeps the `ses_<32 hex>` shape and is sufficient here: the id only
/// has to be stable across processes and not collide by accident between
/// attempts. Roughly 2^64 ids would be needed for a birthday collision, which a
/// run cannot reach. Not a security boundary: the password protects the host and
/// [`crate::OpenCodeHost::create_session`] verifies the returned identity.
pub(crate) fn fingerprint(parts: &[&str]) -> u128 {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part.as_bytes());
        hasher.update([0xff]);
    }
    let digest = hasher.finalize();
    let mut truncated = [0u8; 16];
    truncated.copy_from_slice(&digest[..16]);
    u128::from_be_bytes(truncated)
}

/// A model choice. The host resolves the same reference for both create and
/// switch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelRef {
    pub id: String,
    pub provider_id: String,
    pub variant: Option<String>,
}

impl ModelRef {
    pub fn new(provider_id: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            provider_id: provider_id.into(),
            variant: None,
        }
    }

    pub fn with_variant(mut self, variant: impl Into<String>) -> Self {
        self.variant = Some(variant.into());
        self
    }
}

/// A session-scoped permission rule (`PermissionV2Ruleset` entry).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionRule {
    pub action: String,
    pub resource: String,
    pub effect: PermissionEffect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionEffect {
    Allow,
    Deny,
    Ask,
}

impl PermissionRule {
    pub fn new(
        action: impl Into<String>,
        resource: impl Into<String>,
        effect: PermissionEffect,
    ) -> Self {
        Self {
            action: action.into(),
            resource: resource.into(),
            effect,
        }
    }

    /// The ruleset the probe used to suppress every permission prompt
    /// (probe §6, row 8): `action:"*"`, `resource:"*"`, `effect:"allow"`.
    pub fn allow_all() -> Self {
        Self::new("*", "*", PermissionEffect::Allow)
    }
}

/// What to create.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSpec {
    pub id: SessionId,
    /// Working directory for the session. Probe §5: free per session, and the
    /// host derives a project id per directory.
    pub directory: String,
    pub model: ModelRef,
    /// Sent explicitly. The probe confirmed an all-`allow` ruleset suppresses
    /// prompts, but the host's default agent ruleset still contains `ask`
    /// entries, so unattended work must install one.
    pub permissions: Vec<PermissionRule>,
    pub title: Option<String>,
    pub agent: Option<String>,
}

impl SessionSpec {
    pub fn new(
        id: SessionId,
        directory: impl Into<String>,
        model: ModelRef,
        permissions: Vec<PermissionRule>,
    ) -> Self {
        Self {
            id,
            directory: directory.into(),
            model,
            permissions,
            title: None,
            agent: None,
        }
    }
}

/// Prompt delivery mode. The host defaults to `steer` for a busy session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Steer,
    Queue,
}

/// A prompt request.
///
/// There is no model field: the live host's prompt schema is
/// `additionalProperties:false` and model routing is session-scoped
/// (probe §6, row 7). Use [`crate::OpenCodeHost::set_model`] instead.
#[derive(Clone, Debug, PartialEq)]
pub struct Prompt {
    pub text: String,
    pub delivery: Option<Delivery>,
    pub resume: Option<bool>,
    /// Prompt identity, for the host's own duplicate admission handling.
    pub id: Option<String>,
    pub metadata: Option<Value>,
}

impl Prompt {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            delivery: None,
            resume: None,
            id: None,
            metadata: None,
        }
    }
}

/// The host's admission record for a prompt (`SessionInputAdmitted`).
///
/// An admission without an id is not an admission: accepting an empty `data`
/// object would turn a rejected prompt into an apparent success.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Admission {
    pub id: String,
    pub session_id: Option<String>,
    /// `admittedSeq`; an ordering hint only.
    pub seq: Option<u64>,
}

/// The answer to an interrupt request.
///
/// Probe §5: an idle session answers `200 {"interrupted": false}`. The SDK's
/// `204 void` type is wrong. `false` means *nothing was running*, not *the stop
/// succeeded*, so the caller must reconcile via [`crate::OpenCodeHost::state`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InterruptAck {
    pub interrupted: bool,
}

impl InterruptAck {
    /// The host acknowledged that a running turn was interrupted.
    pub fn confirmed(&self) -> bool {
        self.interrupted
    }

    /// The session was already idle; read its terminal state instead of
    /// assuming the interrupt did anything.
    pub fn needs_reconciliation(&self) -> bool {
        !self.interrupted
    }
}

/// How a session turn ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecutionOutcome {
    Succeeded,
    Failed,
    Interrupted,
    /// A value this client does not model. Kept so a newer host does not break
    /// terminal detection.
    Unknown(String),
}

impl ExecutionOutcome {
    pub fn parse(value: &str) -> Self {
        match value {
            "succeeded" => Self::Succeeded,
            "failed" => Self::Failed,
            "interrupted" => Self::Interrupted,
            other => Self::Unknown(other.to_owned()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
            Self::Unknown(other) => other,
        }
    }
}

/// Token counters as the host reports them.
///
/// Probe §6: these are real and granular (`session.step.ended` and
/// `session.usage.updated` carry them), unlike `cost`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TokenUsage {
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl TokenUsage {
    /// Sum of the billed counters: input, output and reasoning.
    ///
    /// Cache read/write are reported separately and are deliberately excluded;
    /// they are not additional billable tokens.
    pub fn total(&self) -> u64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.reasoning)
    }
}

/// A dollar figure the host reported.
///
/// Probe §6: `cost` was `0` for a paid model on `opencode-go`, so a reported
/// number is not actual spend. This type exists so no caller can accidentally
/// treat it as one: there is no `actual()` accessor and the only numeric
/// accessor is named `advisory_amount`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ReportedCost {
    /// The payload carried no cost field.
    #[default]
    Unavailable,
    /// A figure the host reported. Advisory only.
    Advisory { amount: f64 },
}

impl ReportedCost {
    pub fn from_reported(value: Option<f64>) -> Self {
        match value {
            Some(amount) => Self::Advisory { amount },
            None => Self::Unavailable,
        }
    }

    /// The advisory figure, if the host reported one.
    pub fn advisory_amount(&self) -> Option<f64> {
        match self {
            Self::Unavailable => None,
            Self::Advisory { amount } => Some(*amount),
        }
    }

    /// True when the host reported a figure that is not evidence of zero spend.
    pub fn is_reported_zero(&self) -> bool {
        matches!(self, Self::Advisory { amount } if *amount == 0.0)
    }
}

/// Session timestamps as the host reports them.
///
/// The probe pinned neither the epoch nor the unit; compare them for ordering,
/// do not convert them.
///
/// The probe observed one session going idle after a turn, but **not** the
/// clearing behaviour: whether `busy` or `idle` is reset when a new turn starts
/// is unverified. A stale `idle` timestamp from an earlier turn can therefore
/// survive a newer `busy`, so idleness is derived conservatively (see
/// [`SessionClock::is_idle`]) instead of trusting the mere presence of `idle`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionClock {
    /// When the session was created.
    pub created: Option<i64>,
    pub updated: Option<i64>,
    /// When the session last became busy.
    pub busy: Option<i64>,
    /// When the session last became idle.
    pub idle: Option<i64>,
}

impl SessionClock {
    /// Whether the session is idle.
    ///
    /// A last-idle timestamp alone is not enough. If `busy` is present and newer
    /// than `idle`, the session is treated as running, because a stale `idle`
    /// from a previous turn would otherwise make a live session look settled.
    /// The host's clearing behaviour is unverified, so this conservative rule is
    /// used instead of assuming it.
    pub fn is_idle(&self) -> bool {
        match (self.idle, self.busy) {
            (None, _) => false,
            (Some(idle), Some(busy)) => idle >= busy,
            (Some(_), None) => true,
        }
    }
}

/// A snapshot of one session (`GET /api/session/{id}`).
#[derive(Clone, Debug, PartialEq)]
pub struct SessionState {
    pub id: String,
    pub model: Option<ModelRef>,
    /// Advisory; see [`ReportedCost`].
    pub cost: ReportedCost,
    /// Absent when the host payload had no `tokens` field. A present value is
    /// reported even if every counter is zero, so "unknown" and "zero" stay
    /// distinguishable.
    pub tokens: Option<TokenUsage>,
    /// The host's raw outcome. It is not proof that the turn settled; use
    /// [`SessionState::terminal_outcome`].
    pub outcome: Option<ExecutionOutcome>,
    pub project_id: Option<String>,
    pub directory: Option<String>,
    pub time: SessionClock,
}

impl SessionState {
    pub fn is_idle(&self) -> bool {
        self.time.is_idle()
    }

    /// The terminal outcome, but only when idleness is confirmed by
    /// [`SessionClock::is_idle`].
    ///
    /// A stale `idle` timestamp must not settle a session whose `busy`
    /// timestamp is newer, so an outcome without confirmed idleness returns
    /// `None` and the caller reconciles again instead.
    pub fn terminal_outcome(&self) -> Option<&ExecutionOutcome> {
        if !self.is_idle() {
            return None;
        }
        self.outcome.as_ref()
    }
}

/// One entry of `GET /api/session/{id}/message`.
///
/// Items are heterogeneous (`assistant`, `user`, `idle`, …), so only the
/// envelope fields are typed and the whole item is kept in `raw`.
#[derive(Clone, Debug, PartialEq)]
pub struct HostMessage {
    pub id: String,
    /// The item's `type`, e.g. `assistant` or `idle`.
    pub kind: String,
    pub session_id: Option<String>,
    pub raw: Value,
}

impl HostMessage {
    /// For an `idle` item, the outcome it records (probe §6: an interrupted
    /// turn leaves `{"type":"idle","outcome":"interrupted"}`).
    pub fn outcome(&self) -> Option<ExecutionOutcome> {
        self.raw
            .get("outcome")
            .and_then(Value::as_str)
            .map(ExecutionOutcome::parse)
    }

    /// The bounded identity and usage evidence this item carries when it is a
    /// well-formed `assistant` item.
    ///
    /// Returns `None` for a non-assistant item and for an assistant item whose
    /// envelope and raw payload disagree, whose message id or session id is
    /// malformed, or whose id exceeds the evidence bound. An assistant item can
    /// therefore be checked as `kind == "assistant"` followed by this method:
    /// `None` then means "assistant, but not usable evidence".
    ///
    /// Every value is read from `raw`; nothing is reconstructed from the
    /// envelope. Fields the item does not report stay unknown:
    ///
    /// * a missing, malformed or overflowing token counter makes the whole
    ///   token report `None`, never a partial sum or a saturated one;
    /// * a missing or malformed cost is [`ReportedCost::Unavailable`];
    /// * a missing or malformed model is `None`;
    /// * a missing or malformed agent is `None`.
    ///
    /// The probe exposes a resolved model, not a requested-versus-served pair
    /// (probe §2), and reports `cost` as `0` for a paid provider (probe §6), so
    /// the result is named and typed to keep both limits visible.
    pub fn assistant_evidence(&self) -> Option<AssistantMessageEvidence> {
        if self.kind != "assistant" {
            return None;
        }
        let raw = self.raw.as_object()?;

        // The envelope was derived from the same item by `wire::host_message`.
        // If a caller supplied a different envelope, the item cannot be
        // attributed to one identity, so no evidence is claimed.
        if raw.get("id").and_then(Value::as_str) != Some(self.id.as_str()) {
            return None;
        }
        if raw.get("type").and_then(Value::as_str) != Some(self.kind.as_str()) {
            return None;
        }

        let raw_session = match raw.get("sessionID") {
            None => None,
            Some(value) => Some(value.as_str()?),
        };
        if raw_session != self.session_id.as_deref() {
            return None;
        }
        let session_id = match raw_session {
            None => None,
            Some(value) => Some(SessionId::parse(value).ok()?),
        };

        let message_id = bounded_evidence_identifier(&self.id)?.to_owned();
        let agent = raw
            .get("agent")
            .and_then(Value::as_str)
            .and_then(bounded_evidence_identifier)
            .map(str::to_owned);
        let resolved_model = model_from_evidence(raw.get("model"));
        let reported_tokens = tokens_from_evidence(raw.get("tokens"));
        let reported_cost = cost_from_evidence(raw.get("cost"));

        Some(AssistantMessageEvidence {
            message_id,
            session_id,
            agent,
            resolved_model,
            reported_tokens,
            reported_cost,
        })
    }
}

/// The longest identifier accepted in [`AssistantMessageEvidence`], in bytes.
///
/// The same bound the telemetry sidecar uses for its identifiers, so an
/// identity that survives here can be recorded there without a second rule.
const MAX_EVIDENCE_ID_BYTES: usize = 128;

/// A non-empty, bounded, control-character-free identifier.
fn bounded_evidence_identifier(value: &str) -> Option<&str> {
    if value.is_empty()
        || value.len() > MAX_EVIDENCE_ID_BYTES
        || value.chars().any(char::is_control)
    {
        return None;
    }
    Some(value)
}

/// The model the host resolved for a message, or `None` when it is absent or
/// malformed.
///
/// Only the probe-pinned shape is read: `id` and `providerID` strings and an
/// optional `variant` string. A model with any of those malformed is unknown
/// rather than partially reported.
fn model_from_evidence(value: Option<&Value>) -> Option<ModelRef> {
    let model = value?.as_object()?;
    let id = bounded_evidence_identifier(model.get("id")?.as_str()?)?;
    let provider_id = bounded_evidence_identifier(model.get("providerID")?.as_str()?)?;
    let variant = match model.get("variant") {
        None => None,
        Some(value) => Some(bounded_evidence_identifier(value.as_str()?).map(str::to_owned)?),
    };
    Some(ModelRef {
        id: id.to_owned(),
        provider_id: provider_id.to_owned(),
        variant,
    })
}

/// A complete token report, or `None` when any counter is missing, malformed or
/// outside `u64`.
///
/// All five counters the probe pins are required. A partial block is not summed
/// and an out-of-range counter is not saturated: either would present a number
/// the host did not report as if it were evidence.
fn tokens_from_evidence(value: Option<&Value>) -> Option<TokenUsage> {
    let tokens = value?.as_object()?;
    let cache = tokens.get("cache")?.as_object()?;
    Some(TokenUsage {
        input: tokens.get("input")?.as_u64()?,
        output: tokens.get("output")?.as_u64()?,
        reasoning: tokens.get("reasoning")?.as_u64()?,
        cache_read: cache.get("read")?.as_u64()?,
        cache_write: cache.get("write")?.as_u64()?,
    })
}

/// A reported cost, or [`ReportedCost::Unavailable`] when it is absent or not a
/// finite, non-negative number.
///
/// A negative or non-numeric figure is a malformed observation, not a cost of
/// zero, so it is unknown. A reported zero stays a reported zero and is still
/// only advisory (probe §6).
fn cost_from_evidence(value: Option<&Value>) -> ReportedCost {
    match value.and_then(Value::as_f64) {
        Some(amount) if amount.is_finite() && amount >= 0.0 => ReportedCost::Advisory { amount },
        _ => ReportedCost::Unavailable,
    }
}

/// Bounded identity and usage evidence for one assistant message.
///
/// Built only by [`HostMessage::assistant_evidence`] from the item's own raw
/// payload. The view retains no unbounded value: the message id, session id,
/// agent and model identifiers are each at most 128 bytes with no control
/// characters, token counters are five `u64`s, and the cost is one advisory
/// number.
///
/// Three limits are deliberate and are carried in the names:
///
/// * [`Self::resolved_model`] is the model the host resolved for the message,
///   not proof of the model that served the turn (probe §2);
/// * [`Self::reported_cost`] is advisory; a zero is not evidence of zero spend
///   (probe §6);
/// * [`Self::reported_tokens`] is `None` unless every counter was reported as an
///   in-range integer, so unknown is never rendered as zero.
#[derive(Clone, Debug, PartialEq)]
pub struct AssistantMessageEvidence {
    message_id: String,
    session_id: Option<SessionId>,
    agent: Option<String>,
    resolved_model: Option<ModelRef>,
    reported_tokens: Option<TokenUsage>,
    reported_cost: ReportedCost,
}

impl AssistantMessageEvidence {
    /// The message's bounded id. This identifies the evidence; it is not a
    /// capacity claim or an ownership token.
    pub fn message_id(&self) -> &str {
        &self.message_id
    }

    /// The session the item named, when it named a well-formed one.
    pub fn session_id(&self) -> Option<&SessionId> {
        self.session_id.as_ref()
    }

    /// The agent name the item reported, when it was a well-formed string.
    ///
    /// This is the reported name, not proof of which agent served the turn.
    pub fn agent(&self) -> Option<&str> {
        self.agent.as_deref()
    }

    /// The model the host resolved for this message.
    ///
    /// `None` means the item did not carry a well-formed model. A present value
    /// is not the served model: the probe exposes no requested-versus-served
    /// pair.
    pub fn resolved_model(&self) -> Option<&ModelRef> {
        self.resolved_model.as_ref()
    }

    /// The complete token report, or `None` when it is unknown.
    ///
    /// Zero counters are reported as `Some(TokenUsage::default())`; a missing,
    /// malformed or out-of-range counter is `None`.
    pub fn reported_tokens(&self) -> Option<TokenUsage> {
        self.reported_tokens
    }

    /// The cost the item reported. Advisory only; see [`ReportedCost`].
    pub fn reported_cost(&self) -> ReportedCost {
        self.reported_cost
    }
}

/// `GET /api/info`, the connectivity and auth check.
///
/// Probe §6 only observed `version`, `pid` and `capabilities.persistentPty`;
/// `hostname`, `urls` and `paths` were not present. Those stay untyped rather
/// than encoding a guessed shape.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostInfo {
    pub version: String,
    pub pid: Option<u32>,
    pub hostname: Option<String>,
    pub urls: Option<Value>,
    pub paths: Option<Value>,
    /// Capability flags exactly as advertised, so unknown ones survive.
    pub capabilities: BTreeMap<String, Value>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_id_requires_the_prefix_and_a_safe_charset() {
        assert!(SessionId::parse("ses_0123abcd").is_ok());
        assert!(SessionId::parse("ses-1").is_ok());
        for bad in ["", "ses", "ses/../x", "ses x", "ses?\n"] {
            assert!(
                matches!(SessionId::parse(bad), Err(HostError::InvalidInput(_))),
                "{bad:?} should be rejected"
            );
        }
    }

    #[test]
    fn derived_ids_are_stable_and_separated() {
        let first = SessionId::derive(&["run-1", "task-a", "1"]);
        assert_eq!(first, SessionId::derive(&["run-1", "task-a", "1"]));
        assert!(first.as_str().starts_with("ses_"));
        assert_eq!(first.as_str().len(), 4 + 32);
        assert!(first.as_str()[4..].bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(first, SessionId::derive(&["run-1", "task-a", "2"]));
        assert_ne!(
            SessionId::derive(&["ab", "c"]),
            SessionId::derive(&["a", "bc"])
        );
        assert_ne!(first, SessionId::derive(&["run-2", "task-a", "1"]));
    }

    #[test]
    fn an_attempt_id_is_stable_across_reopens_and_separated_between_runs() {
        let attempt = metatron_core::lifecycle::AttemptId {
            run_id: "run-1".to_owned(),
            task: "build".to_owned(),
            number: 2,
        };
        // A reopen round-trips the attempt id through the checkpoint; the host
        // session must be the same session the first process addressed.
        let encoded = serde_json::to_string(&attempt).expect("encode");
        let reopened: metatron_core::lifecycle::AttemptId =
            serde_json::from_str(&encoded).expect("decode");
        assert_eq!(
            SessionId::for_attempt(&attempt),
            SessionId::for_attempt(&reopened)
        );

        // Two runs never share a session, even for the same task and number.
        for other in [
            metatron_core::lifecycle::AttemptId {
                run_id: "run-2".to_owned(),
                ..attempt.clone()
            },
            metatron_core::lifecycle::AttemptId {
                task: "review".to_owned(),
                ..attempt.clone()
            },
        ] {
            assert_ne!(
                SessionId::for_attempt(&attempt),
                SessionId::for_attempt(&other)
            );
        }
    }

    #[test]
    fn attempt_ids_derive_deterministically() {
        let attempt = metatron_core::lifecycle::AttemptId {
            run_id: "run-1".to_owned(),
            task: "build".to_owned(),
            number: 2,
        };
        assert_eq!(
            SessionId::for_attempt(&attempt),
            SessionId::for_attempt(&attempt.clone())
        );
        assert_ne!(
            SessionId::for_attempt(&attempt),
            SessionId::for_attempt(&metatron_core::lifecycle::AttemptId {
                number: 3,
                ..attempt
            })
        );
    }

    #[test]
    fn idle_requires_the_idle_stamp_not_to_precede_busy() {
        // A stale idle stamp from an earlier turn must not settle a running
        // session.
        let stale = SessionClock {
            busy: Some(2_000),
            idle: Some(1_000),
            ..SessionClock::default()
        };
        assert!(!stale.is_idle());

        // A genuinely idle session: the last idle is at least as new as busy.
        let idle = SessionClock {
            busy: Some(1_000),
            idle: Some(2_000),
            ..SessionClock::default()
        };
        assert!(idle.is_idle());

        let same_instant = SessionClock {
            busy: Some(2_000),
            idle: Some(2_000),
            ..SessionClock::default()
        };
        assert!(same_instant.is_idle());

        // No idle stamp at all is never idle, with or without a busy stamp.
        assert!(
            !SessionClock {
                busy: Some(1_000),
                ..SessionClock::default()
            }
            .is_idle()
        );
        assert!(!SessionClock::default().is_idle());
    }

    #[test]
    fn terminal_outcome_requires_confirmed_idleness() {
        let running = SessionState {
            id: "ses_1".to_owned(),
            model: None,
            cost: ReportedCost::Unavailable,
            tokens: None,
            outcome: Some(ExecutionOutcome::Succeeded),
            project_id: None,
            directory: None,
            time: SessionClock {
                busy: Some(2_000),
                idle: Some(1_000),
                ..SessionClock::default()
            },
        };
        assert_eq!(running.terminal_outcome(), None);

        let settled = SessionState {
            time: SessionClock {
                busy: Some(1_000),
                idle: Some(2_000),
                ..SessionClock::default()
            },
            ..running
        };
        assert_eq!(
            settled.terminal_outcome(),
            Some(&ExecutionOutcome::Succeeded)
        );
    }

    #[test]
    fn allow_all_matches_the_probed_ruleset() {
        let rule = PermissionRule::allow_all();
        assert_eq!(rule.action, "*");
        assert_eq!(rule.resource, "*");
        assert_eq!(rule.effect, PermissionEffect::Allow);
    }

    #[test]
    fn reported_cost_has_no_actual_spend_accessor() {
        let zero = ReportedCost::from_reported(Some(0.0));
        assert_eq!(zero.advisory_amount(), Some(0.0));
        assert!(zero.is_reported_zero());
        assert_eq!(ReportedCost::from_reported(None), ReportedCost::Unavailable);
        assert_eq!(ReportedCost::Unavailable.advisory_amount(), None);
    }

    #[test]
    fn execution_outcome_round_trips_and_keeps_unknown_values() {
        for (text, expected) in [
            ("succeeded", ExecutionOutcome::Succeeded),
            ("failed", ExecutionOutcome::Failed),
            ("interrupted", ExecutionOutcome::Interrupted),
        ] {
            assert_eq!(ExecutionOutcome::parse(text), expected);
            assert_eq!(expected.as_str(), text);
        }
        assert_eq!(
            ExecutionOutcome::parse("paused"),
            ExecutionOutcome::Unknown("paused".to_owned())
        );
    }

    #[test]
    fn token_total_saturates() {
        let usage = TokenUsage {
            input: u64::MAX,
            output: 1,
            ..TokenUsage::default()
        };
        assert_eq!(usage.total(), u64::MAX);
    }

    fn evidence_message(raw: Value) -> HostMessage {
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
        serde_json::json!({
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
    fn assistant_evidence_reads_identity_and_reported_usage() {
        let evidence = evidence_message(assistant_raw())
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
        assert_eq!(evidence.reported_cost().advisory_amount(), Some(0.0));
    }

    #[test]
    fn a_variant_is_carried_when_it_is_a_well_formed_string() {
        let mut raw = assistant_raw();
        raw["model"]["variant"] = serde_json::json!("thinking");
        assert_eq!(
            evidence_message(raw)
                .assistant_evidence()
                .and_then(|evidence| evidence.resolved_model().cloned()),
            Some(ModelRef::new("opencode-go", "deepseek-v4.1-flash").with_variant("thinking"))
        );
    }

    #[test]
    fn nonassistant_items_supply_no_evidence() {
        for kind in ["user", "idle", "assistant.delta"] {
            let raw = serde_json::json!({
                "id": "msg_1",
                "type": kind,
                "sessionID": "ses_0123456789abcdef",
                "tokens": {"input": 1, "output": 2, "reasoning": 3, "cache": {"read": 4, "write": 5}}
            });
            assert!(
                evidence_message(raw).assistant_evidence().is_none(),
                "{kind:?} must not produce assistant evidence"
            );
        }
    }

    #[test]
    fn missing_usage_stays_unknown_not_zero() {
        let mut raw = assistant_raw();
        raw.as_object_mut().unwrap().remove("tokens");
        raw.as_object_mut().unwrap().remove("cost");
        let evidence = evidence_message(raw)
            .assistant_evidence()
            .expect("identity is still usable");
        assert_eq!(evidence.reported_tokens(), None);
        assert_eq!(evidence.reported_cost(), ReportedCost::Unavailable);
        assert_eq!(evidence.reported_cost().advisory_amount(), None);
    }

    #[test]
    fn a_reported_zero_token_block_is_zero_not_unknown() {
        let mut raw = assistant_raw();
        raw["tokens"] = serde_json::json!({
            "input": 0, "output": 0, "reasoning": 0, "cache": {"read": 0, "write": 0}
        });
        assert_eq!(
            evidence_message(raw)
                .assistant_evidence()
                .and_then(|evidence| evidence.reported_tokens()),
            Some(TokenUsage::default())
        );
    }

    #[test]
    fn malformed_or_overflowing_counters_make_tokens_unknown() {
        let invalid = [
            (
                "missing input",
                serde_json::json!({"output": 1, "reasoning": 1, "cache": {"read": 1, "write": 1}}),
            ),
            (
                "negative input",
                serde_json::json!({"input": -1, "output": 1, "reasoning": 1, "cache": {"read": 1, "write": 1}}),
            ),
            (
                "fractional input",
                serde_json::json!({"input": 1.5, "output": 1, "reasoning": 1, "cache": {"read": 1, "write": 1}}),
            ),
            (
                "string input",
                serde_json::json!({"input": "1", "output": 1, "reasoning": 1, "cache": {"read": 1, "write": 1}}),
            ),
            (
                "null input",
                serde_json::json!({"input": null, "output": 1, "reasoning": 1, "cache": {"read": 1, "write": 1}}),
            ),
            (
                "missing cache",
                serde_json::json!({"input": 1, "output": 1, "reasoning": 1}),
            ),
            (
                "cache is not an object",
                serde_json::json!({"input": 1, "output": 1, "reasoning": 1, "cache": []}),
            ),
            (
                "missing cache write",
                serde_json::json!({"input": 1, "output": 1, "reasoning": 1, "cache": {"read": 1}}),
            ),
            (
                "tokens is not an object",
                serde_json::json!([1, 2, 3, 4, 5]),
            ),
        ];
        for (label, tokens) in invalid {
            let mut raw = assistant_raw();
            raw["tokens"] = tokens;
            let evidence = evidence_message(raw)
                .assistant_evidence()
                .unwrap_or_else(|| panic!("{label}: identity should remain usable"));
            assert_eq!(
                evidence.reported_tokens(),
                None,
                "{label}: an incomplete report must be unknown, not zero"
            );
        }

        let mut raw = assistant_raw();
        raw["tokens"]["input"] =
            serde_json::from_str("18446744073709551616").expect("a JSON integer");
        assert_eq!(
            evidence_message(raw)
                .assistant_evidence()
                .and_then(|evidence| evidence.reported_tokens()),
            None,
            "an out-of-range counter must be unknown, not saturated"
        );
    }

    #[test]
    fn malformed_cost_is_unknown_not_zero() {
        for bad in [
            serde_json::json!("0"),
            serde_json::json!(-1),
            serde_json::json!(null),
            serde_json::json!(true),
            serde_json::json!([]),
        ] {
            let mut raw = assistant_raw();
            raw["cost"] = bad.clone();
            assert_eq!(
                evidence_message(raw)
                    .assistant_evidence()
                    .map(|evidence| evidence.reported_cost()),
                Some(ReportedCost::Unavailable),
                "{bad} must not be read as a cost"
            );
        }
    }

    #[test]
    fn malformed_model_is_unknown_not_partially_reported() {
        for bad in [
            serde_json::json!({"id": "m"}),
            serde_json::json!({"providerID": "p"}),
            serde_json::json!({"providerID": "p", "id": 5}),
            serde_json::json!({"providerID": "p", "id": "m", "variant": 5}),
            serde_json::json!([]),
        ] {
            let mut raw = assistant_raw();
            raw["model"] = bad.clone();
            assert_eq!(
                evidence_message(raw)
                    .assistant_evidence()
                    .and_then(|evidence| evidence.resolved_model().cloned()),
                None,
                "{bad} must not produce a model"
            );
        }
    }

    #[test]
    fn malformed_agent_is_unknown_without_losing_the_rest() {
        for bad in [serde_json::json!(5), serde_json::json!("")] {
            let mut raw = assistant_raw();
            raw["agent"] = bad;
            let evidence = evidence_message(raw)
                .assistant_evidence()
                .expect("the identity is still usable");
            assert_eq!(evidence.agent(), None);
            assert_eq!(evidence.message_id(), "msg_1");
        }
    }

    #[test]
    fn identity_or_envelope_mismatch_supplies_no_evidence() {
        let cases = [
            ("raw id differs", {
                let mut raw = assistant_raw();
                raw["id"] = serde_json::json!("msg_2");
                HostMessage {
                    id: "msg_1".to_owned(),
                    kind: "assistant".to_owned(),
                    session_id: Some("ses_0123456789abcdef".to_owned()),
                    raw,
                }
            }),
            ("raw type differs", {
                let mut raw = assistant_raw();
                raw["type"] = serde_json::json!("user");
                HostMessage {
                    id: "msg_1".to_owned(),
                    kind: "assistant".to_owned(),
                    session_id: Some("ses_0123456789abcdef".to_owned()),
                    raw,
                }
            }),
            ("raw session differs", {
                let mut raw = assistant_raw();
                raw["sessionID"] = serde_json::json!("ses_other");
                HostMessage {
                    id: "msg_1".to_owned(),
                    kind: "assistant".to_owned(),
                    session_id: Some("ses_0123456789abcdef".to_owned()),
                    raw,
                }
            }),
            ("raw id missing", {
                let mut raw = assistant_raw();
                raw.as_object_mut().unwrap().remove("id");
                HostMessage {
                    id: "msg_1".to_owned(),
                    kind: "assistant".to_owned(),
                    session_id: Some("ses_0123456789abcdef".to_owned()),
                    raw,
                }
            }),
            ("raw type missing", {
                let mut raw = assistant_raw();
                raw.as_object_mut().unwrap().remove("type");
                HostMessage {
                    id: "msg_1".to_owned(),
                    kind: "assistant".to_owned(),
                    session_id: Some("ses_0123456789abcdef".to_owned()),
                    raw,
                }
            }),
            ("envelope session but no raw session", {
                let mut raw = assistant_raw();
                raw.as_object_mut().unwrap().remove("sessionID");
                HostMessage {
                    id: "msg_1".to_owned(),
                    kind: "assistant".to_owned(),
                    session_id: Some("ses_0123456789abcdef".to_owned()),
                    raw,
                }
            }),
            ("raw session is malformed", {
                let mut raw = assistant_raw();
                raw["sessionID"] = serde_json::json!("ses/../x");
                evidence_message(raw)
            }),
            (
                "raw is not an object",
                HostMessage {
                    id: "msg_1".to_owned(),
                    kind: "assistant".to_owned(),
                    session_id: None,
                    raw: serde_json::json!("assistant"),
                },
            ),
        ];
        for (label, message) in cases {
            assert!(
                message.assistant_evidence().is_none(),
                "{label}: a disagreement must not be turned into evidence"
            );
        }
    }

    #[test]
    fn identity_is_bounded_and_control_free() {
        let long = "m".repeat(128);
        let mut raw = assistant_raw();
        raw["id"] = serde_json::json!(long);
        assert!(
            evidence_message(raw).assistant_evidence().is_some(),
            "128 bytes is inside the bound"
        );

        for bad in ["m".repeat(129), "msg\n1".to_owned(), String::new()] {
            let mut raw = assistant_raw();
            raw["id"] = serde_json::json!(bad);
            assert!(
                evidence_message(raw).assistant_evidence().is_none(),
                "{bad:?} must not be accepted as an identity"
            );
        }
    }
}
