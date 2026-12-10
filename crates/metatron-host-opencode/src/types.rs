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
}
