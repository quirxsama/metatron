//! Read-only policy preview (`docs/design/routing-mir.md` §3.4, §3.5, §3.9).
//!
//! One parsed execution-policy artifact plus one validated plan answer the
//! question "what would this frozen policy do, task by task?" without
//! activating it, recompiling it, or touching a checkpoint. Nothing here
//! writes, locks, probes or launches anything: this module reads text that the
//! caller already loaded and returns a report.
//!
//! # What is verified and what is only reported
//!
//! - §3.4: the artifact's `policy_digest` is recomputed from the parsed body
//!   with its own field removed. A body that does not match its claim is a
//!   refusal, never a warning, because the rest of the report would otherwise
//!   present unverified decisions as the policy.
//! - §3.4: `file size ≤ 1 MiB` and §8 (`policy artifacts are parsed as strict,
//!   size-bounded data`) make the parse strict: unknown keys, missing keys and
//!   mistyped keys are all refusals.
//! - `plan_digest` binds the policy to one plan. A policy compiled for another
//!   plan is refused; its decisions are not "approximately" right for this one.
//! - §3.4: expiry is decided by comparing `valid_until_unix_s` against a caller
//!   supplied `now_unix_s`. Compile never reads a clock and neither does this
//!   module; the CLI supplies the wall clock at read time. Expiry is a reported
//!   field, not an exit status, because reading an expired policy is exactly
//!   how an operator sees that recompilation is due.
//! - §3.5: the reported `intent` is the frozen chain slot, not a simulated
//!   route history. A first attempt selects `primary`; `fallback` and
//!   `escalation` are reported because they are part of the compiled decision an
//!   operator is inspecting, and the design defines intent as a chain position.
//!
//! # Interpretations this slice had to fix
//!
//! 1. §3.9 names exit codes for `compile` only. The operator contract for these
//!    read-only commands fixes a plan mismatch at exit `5` (§3.9's "unsupported
//!    ... version" class: this policy's version of the plan is not this run's),
//!    and §3.4's "unsupported policy version" belongs in the same class. Every
//!    exit code still comes from [`RefusalClass`]; this module only chooses the
//!    class and never adds a second numeric table. For every other code the
//!    class is [`RefusalClass::for_code`]'s own answer, which is `2` for an
//!    unrecognised code — the right class for a malformed artifact.
//! 2. The artifact-defect codes are named `routing.policy.*` because they are
//!    properties of the artifact, not of the preview: `routing status` reads the
//!    same archive and reuses the same parser. Only the plan binding is
//!    `routing.preview.*`, because it is the question this command asks.
//! 3. §3.4 says the artifact has one `reason` per decision. Preview repeats it
//!    on every chain entry of that task rather than inventing a per-entry reason.
//! 4. §3.4's decisions are in plan order. Preview walks the plan and refuses an
//!    artifact that does not decide exactly the plan's tasks, so the report can
//!    never silently omit a task.
//! 5. `plan_digest` is re-derived here from the validated plan's wire document,
//!    which is the same preimage the compiler hashes (§3.4, and the compiler's
//!    own `plan_digest_covers_the_canonical_serde_form_of_the_whole_plan`
//!    test). The compiler's plan builder is not part of the API this reader may
//!    rely on, so this module converts the serialised plan with its own
//!    canonical JSON v1 conversion; a test proves the two agree by comparing
//!    against a compiled artifact's recorded digest. If the compiler later
//!    exposes its own builder, this local conversion should be deleted rather
//!    than maintained in parallel.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::Deserialize;
use serde_json::Value;

use crate::plan::ValidatedPlan;
use crate::routing::canonical::{ArtifactDomain, CanonicalValue};
use crate::routing::compile::{self, RefusalClass};

/// The only execution-policy wire version this reader accepts (§3.4).
pub const POLICY_VERSION: u64 = 1;
/// Maximum artifact size in bytes (§3.4 "File size ≤ 1 MiB").
pub const MAX_ARTIFACT_BYTES: usize = compile::MAX_POLICY_BYTES;

/// The artifact is not a readable, strictly formed execution policy.
pub const CODE_INVALID: &str = "routing.policy.invalid";
/// The artifact's `policy_version` is not [`POLICY_VERSION`].
pub const CODE_UNSUPPORTED_VERSION: &str = "routing.policy.unsupported_version";
/// The artifact's body does not hash to its recorded `policy_digest`.
pub const CODE_DIGEST_MISMATCH: &str = "routing.policy.digest_mismatch";
/// The policy was compiled for a different plan than the one supplied.
pub const CODE_PLAN_MISMATCH: &str = "routing.preview.plan_mismatch";

/// One chain slot of a frozen decision (§3.5's `RouteIntent` vocabulary).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewIntent {
    Primary,
    Fallback,
    Escalation,
}

impl PreviewIntent {
    /// Stable wire value used in the `unknowns[]` and event records (§3.4).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Fallback => "fallback",
            Self::Escalation => "escalation",
        }
    }
}

/// One reported chain entry: the task, its frozen slot and the model ref.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewDecision {
    task: String,
    intent: PreviewIntent,
    /// Position inside the intent's own chain: the primary is `0`, the
    /// fallbacks are `1..`, and the escalation is `0` because it is a chain of
    /// one. The intent plus this index names one entry unambiguously.
    chain_index: u8,
    provider: String,
    model: String,
    reason: String,
}

impl PreviewDecision {
    pub fn task(&self) -> &str {
        &self.task
    }

    pub fn intent(&self) -> PreviewIntent {
        self.intent
    }

    /// The entry's position in the chain its intent names (§3.5).
    pub fn chain_index(&self) -> u8 {
        self.chain_index
    }

    pub fn provider(&self) -> &str {
        &self.provider
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    /// The reason string the artifact already carries for this task.
    pub fn reason(&self) -> &str {
        &self.reason
    }
}

/// The read-only projection of one artifact over one plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewReport {
    policy_digest: String,
    plan_digest: String,
    valid_until_unix_s: Option<u64>,
    expired: bool,
    decisions: Vec<PreviewDecision>,
}

impl PreviewReport {
    pub fn policy_digest(&self) -> &str {
        &self.policy_digest
    }

    /// The verified `plan_digest` this report was produced against.
    pub fn plan_digest(&self) -> &str {
        &self.plan_digest
    }

    /// Emitted `valid_until_unix_s`; `None` means the policy records no deadline.
    pub fn valid_until_unix_s(&self) -> Option<u64> {
        self.valid_until_unix_s
    }

    /// Whether the deadline had been reached at the supplied read time.
    pub fn expired(&self) -> bool {
        self.expired
    }

    /// One entry per frozen chain slot, task by task in plan order.
    pub fn decisions(&self) -> &[PreviewDecision] {
        &self.decisions
    }
}

/// A parsed, digest-verified execution policy.
///
/// Parsing verifies the artifact's own digest and version; it says nothing
/// about any plan. [`Self::preview`] binds it to one validated plan.
#[derive(Clone, Debug)]
pub struct PolicyArtifact {
    policy_digest: String,
    plan_digest: String,
    valid_until_unix_s: Option<u64>,
    decisions: Vec<WireDecision>,
}

impl PolicyArtifact {
    /// Parses one bounded artifact and verifies its recorded digest.
    pub fn parse(source: &str) -> Result<Self, PreviewError> {
        if source.len() > MAX_ARTIFACT_BYTES {
            return Err(PreviewError::invalid(format!(
                "execution policy is {} bytes; the maximum is {MAX_ARTIFACT_BYTES}",
                source.len()
            )));
        }
        let value: Value = serde_json::from_str(source)
            .map_err(|error| PreviewError::invalid(format!("invalid policy JSON: {error}")))?;
        if !value.is_object() {
            return Err(PreviewError::invalid(
                "execution policy must be one JSON object",
            ));
        }
        // The typed decode pins §3.4's key set: a missing, mistyped or extra key
        // is refused instead of being ignored by a partial reader.
        let wire: WirePolicy = serde_json::from_value(value.clone()).map_err(|error| {
            PreviewError::invalid(format!("execution policy does not match v1: {error}"))
        })?;
        if wire.policy_version != POLICY_VERSION {
            return Err(PreviewError::new(
                CODE_UNSUPPORTED_VERSION,
                format!(
                    "policy_version {} is not {POLICY_VERSION}",
                    wire.policy_version
                ),
            ));
        }
        let recomputed = body_digest(&value).ok_or_else(|| {
            PreviewError::invalid(
                "execution policy body is not canonical JSON v1 and cannot be hashed",
            )
        })?;
        if recomputed != wire.policy_digest {
            return Err(PreviewError::new(
                CODE_DIGEST_MISMATCH,
                "the policy body does not hash to its recorded policy_digest",
            ));
        }
        Ok(Self {
            policy_digest: wire.policy_digest.clone(),
            plan_digest: wire.plan_digest.clone(),
            valid_until_unix_s: wire.valid_until_unix_s,
            decisions: wire.decisions,
        })
    }

    pub fn policy_digest(&self) -> &str {
        &self.policy_digest
    }

    /// The `plan_digest` the policy records; [`Self::preview`] verifies it.
    pub fn plan_digest(&self) -> &str {
        &self.plan_digest
    }

    pub fn valid_until_unix_s(&self) -> Option<u64> {
        self.valid_until_unix_s
    }

    /// Whether the recorded deadline had been reached at `now_unix_s`.
    ///
    /// §3.4 rejects a policy at/past its validity, so the deadline itself is
    /// already expired. A policy with no recorded deadline never expires here.
    pub fn is_expired(&self, now_unix_s: u64) -> bool {
        self.valid_until_unix_s
            .is_some_and(|deadline| now_unix_s >= deadline)
    }

    /// Projects the frozen decisions over `plan` in plan order.
    pub fn preview(
        &self,
        plan: &ValidatedPlan,
        now_unix_s: u64,
    ) -> Result<PreviewReport, PreviewError> {
        let plan_digest = plan_digest(plan);
        if plan_digest != self.plan_digest {
            return Err(PreviewError::new(
                CODE_PLAN_MISMATCH,
                "the policy was compiled for a different plan",
            ));
        }

        let mut by_task: BTreeMap<&str, &WireDecision> = BTreeMap::new();
        for decision in &self.decisions {
            if by_task.insert(&decision.task, decision).is_some() {
                return Err(PreviewError::invalid(format!(
                    "the policy decides task {:?} more than once",
                    decision.task
                )));
            }
        }

        let mut decisions = Vec::with_capacity(self.decisions.len() * 2);
        let mut planned = BTreeSet::new();
        for task in &plan.plan().tasks {
            planned.insert(task.id.as_str());
            let decision = by_task.get(task.id.as_str()).ok_or_else(|| {
                PreviewError::invalid(format!(
                    "the policy has no decision for plan task {:?}",
                    task.id
                ))
            })?;
            let mut push = |entry: &WireEntry, intent: PreviewIntent, chain_index: u8| {
                decisions.push(PreviewDecision {
                    task: decision.task.clone(),
                    intent,
                    chain_index,
                    provider: entry.model.provider.clone(),
                    model: entry.model.model.clone(),
                    reason: decision.reason.clone(),
                });
            };
            push(&decision.primary, PreviewIntent::Primary, 0);
            for (offset, fallback) in decision.fallbacks.iter().enumerate() {
                let chain_index = u8::try_from(offset + 1).map_err(|_| {
                    PreviewError::invalid(
                        "the policy's fallback chain is deeper than one byte can index",
                    )
                })?;
                push(fallback, PreviewIntent::Fallback, chain_index);
            }
            if let Some(escalation) = &decision.escalation {
                push(escalation, PreviewIntent::Escalation, 0);
            }
        }

        for task in by_task.keys() {
            if !planned.contains(task) {
                return Err(PreviewError::invalid(format!(
                    "the policy decides task {task:?}, which the plan does not contain"
                )));
            }
        }

        Ok(PreviewReport {
            policy_digest: self.policy_digest.clone(),
            plan_digest,
            valid_until_unix_s: self.valid_until_unix_s,
            expired: self.is_expired(now_unix_s),
            decisions,
        })
    }
}

/// A preview refusal: a stable code, a bounded message and its §3.9 exit class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewError {
    code: &'static str,
    message: String,
}

impl PreviewError {
    pub fn code(&self) -> &'static str {
        self.code
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    /// §3.9 exit class of this refusal.
    ///
    /// Every exit code is [`RefusalClass::exit_code`]'s. Only the two codes this
    /// module must place in §3.9's unsupported-input class are named here; every
    /// other code keeps [`RefusalClass::for_code`]'s own answer.
    pub fn class(&self) -> RefusalClass {
        match self.code {
            CODE_UNSUPPORTED_VERSION | CODE_PLAN_MISMATCH => RefusalClass::UnsupportedEdition,
            code => RefusalClass::for_code(code),
        }
    }

    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: compile::bounded(&message.into()),
        }
    }

    fn invalid(message: impl Into<String>) -> Self {
        Self::new(CODE_INVALID, message)
    }
}

impl fmt::Display for PreviewError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for PreviewError {}

// ---------------------------------------------------------------------------
// The plan preimage and the artifact's own digest
// ---------------------------------------------------------------------------

/// `sha256("metatron/routing/v1/plan\0" || canonical_bytes(plan))` (§3.4).
///
/// The validated plan serialises to integers, strings, arrays, objects and
/// nulls only, so the canonical conversion cannot fail for a plan that passed
/// [`ValidatedPlan::parse`]; a float would mean the plan schema changed shape
/// without this reader, which is not a runtime condition to paper over.
fn plan_digest(plan: &ValidatedPlan) -> String {
    // The writer's own helper, so a compiled artifact and this reader can never
    // disagree about what a plan digest covers.
    compile::plan_digest(plan).expect("a validated plan has a canonical wire form")
}

/// The artifact's digest with its own `policy_digest` field removed (§3.4).
fn body_digest(value: &Value) -> Option<String> {
    let mut body = value.clone();
    body.as_object_mut()?.remove("policy_digest")?;
    Some(canonical_value(&body)?.digest(ArtifactDomain::Policy))
}

/// Converts one parsed JSON document to canonical JSON v1.
///
/// `None` means the document cannot be canonical JSON v1: a float, or an
/// integer outside the signed 64-bit range the writer supports. The compiler
/// never emits either, so such a file is not this compiler's artifact.
fn canonical_value(value: &Value) -> Option<CanonicalValue> {
    Some(match value {
        Value::Null => CanonicalValue::Null,
        Value::Bool(flag) => CanonicalValue::Bool(*flag),
        Value::Number(number) => CanonicalValue::Int(number.as_i64()?),
        Value::String(text) => CanonicalValue::Str(text.clone()),
        Value::Array(items) => CanonicalValue::Array(
            items
                .iter()
                .map(canonical_value)
                .collect::<Option<Vec<_>>>()?,
        ),
        Value::Object(entries) => CanonicalValue::Object(
            entries
                .iter()
                .map(|(key, value)| Some((key.clone(), canonical_value(value)?)))
                .collect::<Option<BTreeMap<_, _>>>()?,
        ),
    })
}

// ---------------------------------------------------------------------------
// §3.4 wire shape
// ---------------------------------------------------------------------------

/// The decoded artifact.
///
/// `deny_unknown_fields` is what makes the parse strict; several fields are
/// decoded only to pin the shape preview does not report.
#[allow(dead_code)]
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WirePolicy {
    policy_version: u64,
    policy_digest: String,
    origin: String,
    preset_id: Option<String>,
    preset_digest: String,
    override_digest: Option<String>,
    compiler: WireCompiler,
    classifier_version: u64,
    selection_mode: String,
    plan_digest: String,
    capability_snapshot_digest: Option<String>,
    approved_models_digest: String,
    registry_digest: Option<String>,
    price_book_digest: Option<String>,
    valid_until_unix_s: Option<u64>,
    conductor: Option<String>,
    constraints: WireConstraints,
    decisions: Vec<WireDecision>,
    unknowns: Vec<WireUnknown>,
    diagnostics: Vec<WireDiagnostic>,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireCompiler {
    name: String,
    version: String,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireConstraints {
    unknown_capability_policy: String,
    fallback: WireFallback,
    spend: WireSpend,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireFallback {
    on_route_failure: String,
    on_attempt_failure: String,
    max_fallbacks: u64,
    max_escalations: u64,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireSpend {
    max_dispatches: u64,
    max_cost_tier: Option<String>,
    monetary_ceiling_micros: Option<u64>,
    currency: Option<String>,
    max_unknown_cost_attempts: u64,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireDecision {
    task: String,
    role: String,
    class: String,
    complexity: Value,
    requirements: Option<Value>,
    primary: WireEntry,
    fallbacks: Vec<WireEntry>,
    escalation: Option<WireEntry>,
    independence: Value,
    estimate: Option<Value>,
    reason: String,
    evidence: Vec<Value>,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireEntry {
    #[serde(rename = "ref")]
    model: WireRef,
    capability: String,
    cost_tier: String,
    family: Option<Value>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireRef {
    provider: String,
    model: String,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireUnknown {
    task: String,
    intent: String,
    #[serde(rename = "ref")]
    model: WireRef,
    requirement: String,
    status: String,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireDiagnostic {
    code: String,
    severity: String,
    task: Option<String>,
    message: String,
}
