//! Deterministic execution-policy compiler (`docs/design/routing-mir.md` §3.3
//! steps 6–11, the §3.4 artifact and the §3.9 refusal classes).
//!
//! One call wires the already-written passes over one [`ValidatedPlan`] and one
//! [`Preset`] and returns either the complete canonical policy artifact or a
//! typed refusal. Nothing is written, probed or read: there is no clock, no
//! network, no filesystem and no model call, and identical inputs produce
//! byte-identical output.
//!
//! ```text
//! resolve_routes            (§3.3 steps 4–5)  → one RouteDraft per task
//! evaluate_chain            (§3.3 steps 6–7)  → screened chain, unknowns, diagnostics
//! exclusions + permits      (§3.3 step 8)     → independence-filtered chain
//! spend::validate           (§3.3 step 9)     → ceilings, validated not clamped
//! checked_ttl_deadline      (§3.3 step 10)    → valid_until_unix_s
//! canonical emit            (§3.3 step 11)    → one artifact, else nothing
//! ```
//!
//! # Digests
//!
//! Every digest is produced by [`CanonicalValue::digest`] over
//! [`CanonicalValue::to_canonical_bytes`], never by serialising with
//! `serde_json` (§3.8). The artifact itself is emitted with the same writer, so
//! the bytes on disk *are* the canonical bytes that were hashed.
//!
//! - `policy_digest` hashes the policy object with `policy_digest` **omitted**,
//!   then the field is inserted. The artifact is therefore not a fixed point of
//!   its own hash, and recomputing the digest from the emitted bytes (minus the
//!   field) reproduces the value.
//! - `plan_digest` hashes the canonical form of the validated plan's full v2
//!   wire document — every plan field, every task field, plan task order — and
//!   not a manifest of it. [`plan_value`] mirrors the serialised shape field for
//!   field; a test proves it equal to the canonicalized
//!   `serde_json::to_value(plan.plan())`.
//! - `preset_digest` hashes the canonical form of the parsed preset document
//!   (`preset` domain): all declared fields, defaults materialised by the
//!   parser, family `null` where absent, overrides in declared order. Only the
//!   token order inside a JSON object changes, and canonical key sorting removes
//!   that difference, so a reordered preset source yields the same digest. It
//!   covers the preset *as supplied*; a separately supplied override document is
//!   bound by `override_digest`, not by `preset_digest`.
//! - `capability_snapshot_digest` hashes the interpreted snapshot as a content
//!   digest: providers sorted by `provider_id`, models sorted by `model_id`, and
//!   only observed fields present. A capability snapshot is a set of
//!   observations, so array order carries no meaning.
//! - `approved_models_digest` hashes the preset model set sorted by model id
//!   (§3.4: "covers the preset model set"); `registry_digest` and
//!   `price_book_digest` are null in Community.
//!
//! # Interpretations this slice had to fix
//!
//! 1. §3.4's `requirements` field is **absent** when the matched route declares
//!    no requirement, matching "absent means no capability requirement". An
//!    empty requirement set is therefore never emitted.
//! 2. A chain entry's `capability` is `unknown_allowed` when screening kept it
//!    with a waived unknown, `not_required` when the route declares no
//!    requirement at all, and `satisfied` when requirements exist and every one
//!    was observed and satisfied.
//! 3. `independence.excluded_refs` lists the host refs of the excluded author
//!    models in the exclusion set's own order (sorted by preset model id). Under
//!    `distinct_family` the excluded families are not refs and stay implicit in
//!    the mode; the compiler does not invent a second array.
//! 4. `constraints.fallback.on_route_failure` is the policy the artifact can
//!    actually honor, not the request. §3.3 step 6 requires the compiled policy
//!    to record `halt` when screening removed the last fallback, and the same
//!    reasoning applies when independence removes it; the request is recorded per
//!    task by the diagnostic, never by silently changing behaviour.
//! 5. `constraints.spend.max_dispatches` is the effective dispatch budget:
//!    `spend::validate` has already refused a preset ceiling above the plan, so
//!    this is the preset ceiling when declared and the plan ceiling otherwise.
//! 6. A separately supplied override document is an array of §3.7 override
//!    objects. It is merged into the preset document and re-validated by
//!    [`Preset::parse`], so conflicts, unknown targets and unresolved models are
//!    refused by the same code as preset-declared overrides. The merge is done
//!    through canonical bytes; this slice does not add a second override
//!    implementation.
//! 7. An unknown recorded for an entry the independence pass then removed is not
//!    emitted: the decision no longer contains that entry, and an unknown about
//!    a model the policy will never use is noise. The artifact therefore lists
//!    exactly the waivers that apply to the emitted chains.
//! 8. §3.9 names exit codes but not the refusal that maps to each. The mapping
//!    lives in one table, [`RefusalClass::for_code`]: unsupported versions and
//!    `routing.policy.incompatible_edition` are `5`; a missing snapshot or an
//!    unreadable snapshot artifact is `4` (the probe data is unavailable);
//!    capability, independence, spend and artifact-arithmetic refusals are `3`;
//!    every other preset/plan/chain defect is `2`.
//! 9. Checked arithmetic (§3.8) covers TTL deadlines and artifact integer
//!    conversion. Both refuse with
//!    [`CODE_ARITHMETIC_OVERFLOW`]; the design does not name a code for it.
//! 10. The artifact is bounded to [`MAX_POLICY_BYTES`] (§3.4 "File size ≤
//!     1 MiB"); an artifact above it is refused rather than truncated.
//! 11. `--check` and the file-writing side of §3.9 belong to the CLI. This
//!     module returns the bytes and the digest; it never touches a path.
//! 12. An escalation entry is never promoted into the primary slot. §3.3 step
//!     8 allows excluding entries and promoting a fallback; the escalation is a
//!     post-attempt-failure slot, so a chain whose only permitted entry is the
//!     escalation has no dispatchable primary and is refused as unavailable.

use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;

use serde::Deserialize;
use serde::de::{MapAccess, Visitor, value::MapAccessDeserializer};

use crate::plan::{Archangel, Mode, Plan, Risk, Role, ValidatedPlan};
use crate::routing::canonical::{self, ArtifactDomain, CanonicalValue};
use crate::routing::capability::{
    self, Chain, ChainRequirements, EntryStatus, HostSnapshot, ModelSnapshot, ProviderSnapshot,
    ScreenedEntry, UnknownEntry,
};
use crate::routing::independence::{self, AuthorChain, TaskExclusions};
use crate::routing::preset::{
    self, CostTier, Family, Model, Override, OverrideScope, Preset, PresetError, Route,
    RouteFailure,
};
use crate::routing::resolve::{self, DraftRequirements, RouteDraft};
use crate::routing::spend;
use crate::routing::{CLASSIFIER_VERSION, Complexity};

/// The only supported execution-policy wire version (§3.4).
pub const POLICY_VERSION: u64 = 1;
/// Artifact provenance for a Community preset compilation (§3.4).
pub const POLICY_ORIGIN: &str = "community_preset";
/// Compiler name recorded in the artifact header.
pub const COMPILER_NAME: &str = "metatron-core";
/// Compiler version recorded in the artifact header.
pub const COMPILER_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Maximum artifact size in bytes (§3.4 "File size ≤ 1 MiB").
pub const MAX_POLICY_BYTES: usize = 1024 * 1024;
/// Maximum byte length of one emitted diagnostic or refusal message.
pub const MAX_MESSAGE_BYTES: usize = 512;
/// Maximum size of a separately supplied override document.
pub const MAX_OVERRIDES_BYTES: usize = 64 * 1024;
/// Maximum number of overrides in one separately supplied document (§3.7).
pub const MAX_OVERRIDE_ENTRIES: usize = 64;

/// Checked arithmetic in the artifact overflowed (§3.8: typed refusal).
pub const CODE_ARITHMETIC_OVERFLOW: &str = "routing.policy.arithmetic_overflow";
/// The emitted artifact exceeds [`MAX_POLICY_BYTES`].
pub const CODE_POLICY_TOO_LARGE: &str = "routing.policy.too_large";
/// A caller tried to use a policy at or after its freshness deadline.
pub const CODE_POLICY_EXPIRED: &str = "routing.policy.expired";
/// The journal's active artifact could not be verified before dispatch.
pub const CODE_EVIDENCE_MISSING: &str = "routing.policy.evidence_missing";
/// A separately supplied override document is malformed.
pub const CODE_OVERRIDE_INVALID: &str = "routing.override.invalid";

/// The `status` value every recorded unknown carries (§3.4).
const UNKNOWN_STATUS: &str = "unknown_allowed";

// ---------------------------------------------------------------------------
// §3.9 refusal classes
// ---------------------------------------------------------------------------

/// The §3.9 exit class of a refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusalClass {
    /// Invalid preset or plan: exit `2`.
    InvalidInput,
    /// Capability, independence or spend refusal: exit `3`.
    CompileRefusal,
    /// The host probe data is unavailable: exit `4`.
    HostProbeUnavailable,
    /// Unsupported edition or version: exit `5`.
    UnsupportedEdition,
}

impl RefusalClass {
    /// Process exit status for this class (§3.9).
    pub fn exit_code(self) -> u8 {
        match self {
            Self::InvalidInput => 2,
            Self::CompileRefusal => 3,
            Self::HostProbeUnavailable => 4,
            Self::UnsupportedEdition => 5,
        }
    }

    /// The single §3.9 code-to-exit table.
    ///
    /// An unrecognised code is an input defect by default: the refusal still has
    /// a stable code, and a new code cannot accidentally claim a compiled-policy
    /// exit class.
    pub fn for_code(code: &str) -> Self {
        match code {
            preset::CODE_UNSUPPORTED_VERSION
            | capability::CODE_SNAPSHOT_UNSUPPORTED_VERSION
            | preset::CODE_INCOMPATIBLE_EDITION => Self::UnsupportedEdition,
            capability::CODE_SNAPSHOT_IO | capability::CODE_SNAPSHOT_MISSING => {
                Self::HostProbeUnavailable
            }
            capability::CODE_CAPABILITY_UNSATISFIED
            | independence::CODE_INDEPENDENCE_UNAVAILABLE
            | independence::CODE_FAMILY_UNKNOWN
            | spend::CODE_SPEND_DISPATCH_CEILING
            | spend::CODE_SPEND_COST_TIER
            | CODE_ARITHMETIC_OVERFLOW
            | CODE_POLICY_EXPIRED
            | CODE_EVIDENCE_MISSING
            | CODE_POLICY_TOO_LARGE => Self::CompileRefusal,
            _ => Self::InvalidInput,
        }
    }
}

/// Stable, task-attributed refusal from the compiler.
///
/// `code` is the originating pass's published code; `task` is present exactly
/// when the originating pass attributed the refusal to a plan task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompileError {
    code: &'static str,
    task: Option<String>,
    message: String,
}

impl CompileError {
    /// Stable machine-readable refusal code.
    pub fn code(&self) -> &'static str {
        self.code
    }

    /// Task this refusal is attributed to, when it is task-specific.
    pub fn task(&self) -> Option<&str> {
        self.task.as_deref()
    }

    /// Bounded human-readable context.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The §3.9 exit class of this refusal.
    pub fn class(&self) -> RefusalClass {
        RefusalClass::for_code(self.code)
    }

    /// Wraps a preset-parser refusal without losing its published code.
    pub fn from_preset(error: &PresetError) -> Self {
        Self::new(error.code(), None, error.message())
    }

    /// Wraps a snapshot-parser refusal without losing its published code.
    pub fn from_snapshot(error: &capability::SnapshotError) -> Self {
        Self::new(error.code(), None, error.message())
    }

    fn new(code: &'static str, task: Option<String>, message: impl Into<String>) -> Self {
        Self {
            code,
            task,
            message: bounded(&message.into()),
        }
    }
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for CompileError {}

impl From<resolve::ResolveError> for CompileError {
    fn from(error: resolve::ResolveError) -> Self {
        Self::new(
            error.code(),
            error.task().map(str::to_owned),
            error.message(),
        )
    }
}

impl From<capability::CapabilityError> for CompileError {
    fn from(error: capability::CapabilityError) -> Self {
        Self::new(
            error.code(),
            error.task().map(str::to_owned),
            error.message(),
        )
    }
}

impl From<independence::IndependenceError> for CompileError {
    fn from(error: independence::IndependenceError) -> Self {
        Self::new(
            error.code(),
            error.task().map(str::to_owned),
            error.message(),
        )
    }
}

impl From<spend::SpendError> for CompileError {
    fn from(error: spend::SpendError) -> Self {
        Self::new(
            error.code(),
            error.task().map(str::to_owned),
            error.message(),
        )
    }
}

/// Canonical digest of a validated plan under the `plan` artifact domain.
///
/// This is exactly the value [`compile`] writes into a policy artifact's
/// `plan_digest` field. It is public so a reader can verify that an artifact
/// belongs to a plan without reimplementing the canonical form; a second
/// implementation would be free to drift from the writer.
pub fn plan_digest(plan: &ValidatedPlan) -> Result<String, CompileError> {
    Ok(plan_value(plan.plan())?.digest(ArtifactDomain::Plan))
}

/// Truncates a diagnostic or refusal message to [`MAX_MESSAGE_BYTES`] on a
/// character boundary, so emitted strings stay bounded (§3.4).
pub fn bounded(message: &str) -> String {
    if message.len() <= MAX_MESSAGE_BYTES {
        return message.to_owned();
    }
    let mut end = MAX_MESSAGE_BYTES;
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    message[..end].to_owned()
}

fn arithmetic() -> CompileError {
    CompileError::new(
        CODE_ARITHMETIC_OVERFLOW,
        None,
        "checked arithmetic in the execution policy overflowed",
    )
}

// ---------------------------------------------------------------------------
// Separately supplied overrides (§3.7)
// ---------------------------------------------------------------------------

/// One §3.7 override document supplied separately from the preset.
///
/// The document is the JSON array of override objects. Its entries are merged
/// into the preset document and re-validated by [`Preset::parse`], so this type
/// only decodes the structure; every semantic rule stays in one place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverridesDocument {
    entries: Vec<CanonicalValue>,
    digest: String,
}

impl OverridesDocument {
    /// Parses one bounded override array.
    pub fn parse(source: &str) -> Result<Self, CompileError> {
        if source.len() > MAX_OVERRIDES_BYTES {
            return Err(CompileError::new(
                CODE_OVERRIDE_INVALID,
                None,
                format!(
                    "override input is {} bytes; the maximum is {MAX_OVERRIDES_BYTES}",
                    source.len()
                ),
            ));
        }
        let wire: Vec<Object<WireOverride>> = serde_json::from_str(source).map_err(|error| {
            CompileError::new(
                CODE_OVERRIDE_INVALID,
                None,
                format!("invalid override JSON: {error}"),
            )
        })?;
        if wire.len() > MAX_OVERRIDE_ENTRIES {
            return Err(CompileError::new(
                CODE_OVERRIDE_INVALID,
                None,
                format!("expected at most {MAX_OVERRIDE_ENTRIES} override entries"),
            ));
        }
        let entries: Vec<CanonicalValue> = wire
            .into_iter()
            .map(|Object(entry)| {
                object(vec![
                    ("scope", text(entry.scope.as_str())),
                    ("target", text(&entry.target)),
                    ("pin_primary", optional_text(entry.pin_primary.as_deref())),
                    (
                        "disable",
                        array_of(entry.disable.iter().map(|id| text(id)).collect()),
                    ),
                    ("reason", text(&entry.reason)),
                    ("actor", text(&entry.actor)),
                ])
            })
            .collect();
        let digest = CanonicalValue::Array(entries.clone()).digest(ArtifactDomain::Override);
        Ok(Self { entries, digest })
    }

    /// Digest of this document under the `override` domain (§3.8).
    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// Merges this document into `preset` and re-validates the result.
    ///
    /// The merge medium is the canonical preset document itself, so the merged
    /// preset is exactly what [`Preset::parse`] accepts from a single JSON text.
    fn merge(&self, preset: &Preset) -> Result<Preset, CompileError> {
        // `preset_value` already appends `extra`, so the base document is built
        // without them and the append happens exactly once.
        let CanonicalValue::Object(mut document) = preset_value(preset, &[])? else {
            return Err(CompileError::new(
                CODE_OVERRIDE_INVALID,
                None,
                "preset document is not an object",
            ));
        };
        let overrides = match document.remove("overrides") {
            Some(CanonicalValue::Array(existing)) => existing,
            Some(_) | None => Vec::new(),
        };
        let mut merged = overrides;
        merged.extend(self.entries.iter().cloned());
        document.insert("overrides".to_owned(), CanonicalValue::Array(merged));

        Preset::parse(&CanonicalValue::Object(document).to_canonical_json())
            .map_err(|error| CompileError::from_preset(&error))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireOverride {
    scope: OverrideScope,
    target: String,
    #[serde(default)]
    pin_primary: Option<String>,
    #[serde(default)]
    disable: Vec<String>,
    reason: String,
    actor: String,
}

// ---------------------------------------------------------------------------
// Compiled artifact
// ---------------------------------------------------------------------------

/// One compiled, canonical execution policy.
///
/// [`Self::canonical_bytes`] is the artifact; it is already canonical JSON v1
/// (§3.8), so a writer adds no formatting of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledPolicy {
    bytes: Vec<u8>,
    digest: String,
    valid_until_unix_s: Option<u64>,
    decisions: usize,
    unknowns: usize,
    diagnostics: usize,
}

impl CompiledPolicy {
    /// Canonical artifact bytes, exactly as hashed and as archived.
    pub fn canonical_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The artifact as a canonical JSON string (valid UTF-8 by construction).
    pub fn canonical_json(&self) -> String {
        String::from_utf8(self.bytes.clone()).expect("canonical JSON v1 emits UTF-8")
    }

    /// The emitted `policy_digest`.
    pub fn policy_digest(&self) -> &str {
        &self.digest
    }

    /// Emitted `valid_until_unix_s`; `None` means no freshness expiry.
    pub fn valid_until_unix_s(&self) -> Option<u64> {
        self.valid_until_unix_s
    }

    /// Number of emitted decisions (one per plan task).
    pub fn decisions(&self) -> usize {
        self.decisions
    }

    /// Number of emitted unknown records.
    pub fn unknowns(&self) -> usize {
        self.unknowns
    }

    /// Number of emitted diagnostics.
    pub fn diagnostics(&self) -> usize {
        self.diagnostics
    }
}

/// Compiles one policy without a separate override document.
pub fn compile(
    plan: &ValidatedPlan,
    preset: &Preset,
    snapshot: Option<&HostSnapshot>,
) -> Result<CompiledPolicy, CompileError> {
    compile_with(plan, preset, snapshot, None)
}

/// Compiles one policy, optionally merging a separately supplied override
/// document (§3.7).
///
/// The order is exactly §3.3: resolve, screen capabilities, enforce
/// independence, validate spend, derive validity, emit. A refusal is
/// all-or-nothing; no partial artifact is returned.
pub fn compile_with(
    plan: &ValidatedPlan,
    preset: &Preset,
    snapshot: Option<&HostSnapshot>,
    overrides: Option<&OverridesDocument>,
) -> Result<CompiledPolicy, CompileError> {
    let merged = match overrides {
        Some(document) => Some(document.merge(preset)?),
        None => None,
    };
    let preset = merged.as_ref().unwrap_or(preset);

    // Steps 4–5: one draft chain per task, in plan order.
    let drafts = resolve::resolve_routes(plan, preset)?;

    // Steps 6–7: capability screening and chain shape.
    let mut tasks = Vec::with_capacity(drafts.len());
    for draft in &drafts {
        let chain = Chain::from_draft(draft);
        let outcome = capability::evaluate_chain(&chain, preset, snapshot)?;
        tasks.push(TaskCompilation {
            draft,
            chain: FinalChain::from_screened(outcome.chain()),
            effective_route_failure: outcome.effective_route_failure(),
            unknowns: outcome.unknowns().to_vec(),
            diagnostics: outcome
                .diagnostics()
                .iter()
                .map(PolicyDiagnostic::from_capability)
                .collect(),
            removed_fallbacks: 0,
            exclusions: None,
        });
    }

    // Step 8: dependency-closure independence over the resolved author chains.
    let author_chains: Vec<AuthorChain> = drafts.iter().map(AuthorChain::from_draft).collect();
    let exclusions = independence::exclusions(plan, preset, &author_chains)?;
    for task in &mut tasks {
        let exclusion = exclusions
            .iter()
            .find(|exclusion| exclusion.task() == task.draft.task())
            .ok_or_else(|| {
                CompileError::new(
                    independence::CODE_CHAIN_MISSING,
                    Some(task.draft.task().to_owned()),
                    format!(
                        "task {:?} has no computed independence exclusion set",
                        task.draft.task()
                    ),
                )
            })?;
        let (chain, removed_fallbacks) =
            apply_independence(task.draft.task(), &task.chain, exclusion, preset)?;
        task.chain = chain;
        task.removed_fallbacks = removed_fallbacks;
        task.exclusions = Some(exclusion.clone());
    }

    // Step 9: spend ceilings, validated against the resolved (not screened)
    // drafts, exactly as §3.3 orders it.
    let spend = spend::validate(plan, preset, &drafts)?;

    // Step 10: validity is a function of observation time and TTLs only.
    let capability_ttl_used = drafts
        .iter()
        .any(|draft| ChainRequirements::from(draft.requirements()).has_requirements());
    let valid_until = match snapshot {
        None => None,
        Some(snapshot) => {
            let observed_at = snapshot.observed_at_unix_s();
            let mut deadline = canonical::checked_ttl_deadline(
                observed_at,
                preset.freshness().availability_ttl_s(),
            )
            .map_err(|_| arithmetic())?;
            if capability_ttl_used {
                let capability = canonical::checked_ttl_deadline(
                    observed_at,
                    preset.freshness().capability_ttl_s(),
                )
                .map_err(|_| arithmetic())?;
                deadline = deadline.min(capability);
            }
            Some(deadline)
        }
    };

    // The effective failure policy is the narrowest one any task can honor.
    let requested_route_failure = preset.fallback().on_route_failure();
    let mut effective_route_failure = requested_route_failure;
    for task in &mut tasks {
        if task.effective_route_failure == RouteFailure::Halt {
            effective_route_failure = RouteFailure::Halt;
        }
        // Order-independent: a task is judged by its own request and its own
        // removals, not by whatever an earlier task already decided.
        if requested_route_failure == RouteFailure::NextFallback
            && task.removed_fallbacks > 0
            && task.chain.fallbacks().is_empty()
        {
            effective_route_failure = RouteFailure::Halt;
            let already_diagnosed = task
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code() == capability::CODE_FALLBACK_EXHAUSTED);
            if !already_diagnosed {
                task.diagnostics.push(PolicyDiagnostic::warning(
                    capability::CODE_FALLBACK_EXHAUSTED,
                    Some(task.draft.task().to_owned()),
                    format!(
                        "independence screening removed all {} fallback(s); the requested \
                         on_route_failure \"next_fallback\" has no eligible entry and the \
                         effective policy halts after the primary",
                        task.removed_fallbacks
                    ),
                ));
            }
        }
    }

    // Step 11: emit canonical decisions, then unknowns and diagnostics.
    let decisions = tasks
        .iter()
        .map(|task| decision_value(task, preset))
        .collect::<Result<Vec<_>, _>>()?;
    let mut unknown_rows = unknown_rows(&tasks, preset);
    unknown_rows.sort_by(|left, right| left.key.cmp(&right.key));
    let unknown_count = unknown_rows.len();
    let mut diagnostic_rows = diagnostic_rows(&tasks);
    diagnostic_rows.sort_by(|left, right| left.key.cmp(&right.key));
    let diagnostic_count = diagnostic_rows.len();

    let snapshot_digest = match snapshot {
        Some(snapshot) => Some(snapshot_value(snapshot)?.digest(ArtifactDomain::Snapshot)),
        None => None,
    };
    let preset_digest = preset_value(preset, &[])?.digest(ArtifactDomain::Preset);
    let plan_digest = plan_digest(plan)?;
    let approved_models_digest =
        approved_models_value(preset)?.digest(ArtifactDomain::ApprovedModels);

    let effective_dispatch_limit = spend.dispatch_limit().unwrap_or(plan.plan().max_dispatches);
    let constraints = object(vec![
        (
            "unknown_capability_policy",
            text(preset.unknown_capability_policy().as_str()),
        ),
        (
            "fallback",
            object(vec![
                ("on_route_failure", text(effective_route_failure.as_str())),
                (
                    "on_attempt_failure",
                    text(preset.fallback().on_attempt_failure().as_str()),
                ),
                (
                    "max_fallbacks",
                    uint(preset.fallback().max_fallbacks() as u64)?,
                ),
                (
                    "max_escalations",
                    uint(preset.fallback().max_escalations() as u64)?,
                ),
            ]),
        ),
        (
            "spend",
            object(vec![
                ("max_dispatches", uint(effective_dispatch_limit as u64)?),
                (
                    "max_cost_tier",
                    optional_text(preset.spend().max_cost_tier().map(CostTier::as_str)),
                ),
                ("monetary_ceiling_micros", CanonicalValue::Null),
                ("currency", CanonicalValue::Null),
                ("max_unknown_cost_attempts", uint(0)?),
            ]),
        ),
    ]);

    let mut document = map(vec![
        ("policy_version", uint(POLICY_VERSION)?),
        ("origin", text(POLICY_ORIGIN)),
        ("preset_id", text(preset.preset_id())),
        ("preset_digest", text(&preset_digest)),
        (
            "override_digest",
            optional_text(overrides.map(OverridesDocument::digest)),
        ),
        (
            "compiler",
            object(vec![
                ("name", text(COMPILER_NAME)),
                ("version", text(COMPILER_VERSION)),
            ]),
        ),
        ("classifier_version", uint(u64::from(CLASSIFIER_VERSION))?),
        ("selection_mode", text(preset.selection_mode().as_str())),
        ("plan_digest", text(&plan_digest)),
        (
            "capability_snapshot_digest",
            optional_text(snapshot_digest.as_deref()),
        ),
        ("approved_models_digest", text(&approved_models_digest)),
        ("registry_digest", CanonicalValue::Null),
        ("price_book_digest", CanonicalValue::Null),
        (
            "valid_until_unix_s",
            match valid_until {
                Some(value) => uint(value)?,
                None => CanonicalValue::Null,
            },
        ),
        ("conductor", optional_text(preset.conductor())),
        ("constraints", constraints),
        ("decisions", array_of(decisions)),
        (
            "unknowns",
            array_of(unknown_rows.into_iter().map(|row| row.value).collect()),
        ),
        (
            "diagnostics",
            array_of(diagnostic_rows.into_iter().map(|row| row.value).collect()),
        ),
    ]);

    // `policy_digest` is computed with the digest field omitted, then inserted,
    // so the emitted artifact is never a fixed point of its own hash.
    let digest = CanonicalValue::Object(document.clone()).digest(ArtifactDomain::Policy);
    document.insert("policy_digest".to_owned(), text(&digest));
    let bytes = CanonicalValue::Object(document).to_canonical_bytes();
    if bytes.len() > MAX_POLICY_BYTES {
        return Err(CompileError::new(
            CODE_POLICY_TOO_LARGE,
            None,
            format!(
                "compiled policy is {} bytes; the maximum is {MAX_POLICY_BYTES}",
                bytes.len()
            ),
        ));
    }

    Ok(CompiledPolicy {
        bytes,
        digest,
        valid_until_unix_s: valid_until,
        decisions: tasks.len(),
        unknowns: unknown_count,
        diagnostics: diagnostic_count,
    })
}

// ---------------------------------------------------------------------------
// Per-task compilation state
// ---------------------------------------------------------------------------

/// The screened chain after the independence pass.
///
/// `capability::ScreenedChain` has no public constructor, and reshaping a chain
/// is the compiler's §3.3 step 8 decision, so the filtered form lives here.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FinalChain {
    primary: ScreenedEntry,
    fallbacks: Vec<ScreenedEntry>,
    escalation: Option<ScreenedEntry>,
}

impl FinalChain {
    fn from_screened(chain: &capability::ScreenedChain) -> Self {
        Self {
            primary: chain.primary().clone(),
            fallbacks: chain.fallbacks().to_vec(),
            escalation: chain.escalation().cloned(),
        }
    }

    fn fallbacks(&self) -> &[ScreenedEntry] {
        &self.fallbacks
    }

    fn intent_of(&self, model: &str) -> Option<Intent> {
        if self.primary.model() == model {
            return Some(Intent::Primary);
        }
        if self.fallbacks.iter().any(|entry| entry.model() == model) {
            return Some(Intent::Fallback);
        }
        if self
            .escalation
            .as_ref()
            .is_some_and(|entry| entry.model() == model)
        {
            return Some(Intent::Escalation);
        }
        None
    }
}

struct TaskCompilation<'a> {
    draft: &'a RouteDraft,
    chain: FinalChain,
    effective_route_failure: RouteFailure,
    unknowns: Vec<UnknownEntry>,
    diagnostics: Vec<PolicyDiagnostic>,
    removed_fallbacks: usize,
    exclusions: Option<TaskExclusions>,
}

/// Chain position of one entry, used by the `unknowns[]` record (§3.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Intent {
    Primary,
    Fallback,
    Escalation,
}

impl Intent {
    fn as_str(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Fallback => "fallback",
            Self::Escalation => "escalation",
        }
    }
}

/// Diagnostic severity vocabulary (§3.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Info,
    Warning,
    Refusal,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Refusal => "refusal",
        }
    }
}

/// One emitted diagnostic (§3.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyDiagnostic {
    code: &'static str,
    severity: Severity,
    task: Option<String>,
    message: String,
}

impl PolicyDiagnostic {
    pub fn code(&self) -> &'static str {
        self.code
    }

    pub fn severity(&self) -> Severity {
        self.severity
    }

    pub fn task(&self) -> Option<&str> {
        self.task.as_deref()
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    fn warning(code: &'static str, task: Option<String>, message: impl Into<String>) -> Self {
        Self {
            code,
            severity: Severity::Warning,
            task,
            message: bounded(&message.into()),
        }
    }

    fn from_capability(diagnostic: &capability::Diagnostic) -> Self {
        Self::warning(
            diagnostic.code(),
            diagnostic.task().map(str::to_owned),
            diagnostic.message(),
        )
    }
}

// ---------------------------------------------------------------------------
// §3.3 step 8: independence filtering
// ---------------------------------------------------------------------------

/// Applies one task's exclusion set to its screened chain.
///
/// §3.3 step 8: a non-permitted entry leaves the chain; if the primary leaves,
/// the next permitted fallback is promoted and the remainder stay in declared
/// order; if the escalation leaves, the slot empties. If nothing permitted
/// remains, the task has no eligible reviewer model and compilation refuses.
fn apply_independence(
    task: &str,
    chain: &FinalChain,
    exclusions: &TaskExclusions,
    preset: &Preset,
) -> Result<(FinalChain, usize), CompileError> {
    let permits = |entry: &ScreenedEntry| {
        let family = preset
            .model(entry.model())
            .and_then(Model::family)
            .map(Family::value);
        exclusions.permits(entry.model(), family)
    };

    let mut removed = 0usize;
    let mut permitted_fallbacks = Vec::with_capacity(chain.fallbacks.len());
    for entry in &chain.fallbacks {
        if permits(entry) {
            permitted_fallbacks.push(entry.clone());
        } else {
            removed += 1;
        }
    }
    let escalation = match &chain.escalation {
        Some(entry) if permits(entry) => Some(entry.clone()),
        Some(_) => {
            removed += 1;
            None
        }
        None => None,
    };

    let primary = if permits(&chain.primary) {
        chain.primary.clone()
    } else {
        removed += 1;
        if permitted_fallbacks.is_empty() {
            return Err(CompileError::new(
                independence::CODE_INDEPENDENCE_UNAVAILABLE,
                Some(task.to_owned()),
                format!(
                    "every chain entry of task {task:?} is excluded by the independence \
                     obligation of its author closure; no eligible reviewer model remains"
                ),
            ));
        }
        permitted_fallbacks.remove(0)
    };

    Ok((
        FinalChain {
            primary,
            fallbacks: permitted_fallbacks,
            escalation,
        },
        removed,
    ))
}

// ---------------------------------------------------------------------------
// Canonical builders
// ---------------------------------------------------------------------------

fn text(value: &str) -> CanonicalValue {
    CanonicalValue::Str(value.to_owned())
}

fn optional_text(value: Option<&str>) -> CanonicalValue {
    value.map_or(CanonicalValue::Null, text)
}

fn uint(value: u64) -> Result<CanonicalValue, CompileError> {
    CanonicalValue::from_u64(value).map_err(|_| arithmetic())
}

fn map(fields: Vec<(&str, CanonicalValue)>) -> BTreeMap<String, CanonicalValue> {
    fields
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

fn object(fields: Vec<(&str, CanonicalValue)>) -> CanonicalValue {
    CanonicalValue::Object(map(fields))
}

fn array_of(items: Vec<CanonicalValue>) -> CanonicalValue {
    CanonicalValue::Array(items)
}

fn string_array(items: &[String]) -> CanonicalValue {
    array_of(items.iter().map(|item| text(item)).collect())
}

fn family_value(family: Option<&Family>) -> CanonicalValue {
    match family {
        Some(family) => object(vec![
            ("value", text(family.value())),
            ("source", text(family.source().as_str())),
        ]),
        None => CanonicalValue::Null,
    }
}

fn ref_value(model: &Model) -> CanonicalValue {
    object(vec![
        ("provider", text(model.provider())),
        ("model", text(model.model())),
    ])
}

fn model_value(model: &Model) -> CanonicalValue {
    object(vec![
        ("id", text(model.id())),
        ("provider", text(model.provider())),
        ("model", text(model.model())),
        ("cost_tier", text(model.cost_tier().as_str())),
        ("family", family_value(model.family())),
    ])
}

fn route_value(route: &Route) -> Result<CanonicalValue, CompileError> {
    let mut fields = vec![
        ("route_id", text(route.route_id())),
        ("primary", text(route.primary())),
        ("fallbacks", string_array(route.fallbacks())),
        (
            "requires",
            array_of(
                route
                    .requires()
                    .iter()
                    .map(|requirement| text(requirement.as_str()))
                    .collect(),
            ),
        ),
        ("independence", text(route.independence().as_str())),
    ];
    if let Some(role) = route.role() {
        fields.push(("role", text(role_str(role))));
    }
    if let Some(class) = route.class() {
        fields.push(("class", text(class.as_str())));
    }
    if let Some(tiers) = route.complexity() {
        fields.push((
            "complexity",
            array_of(tiers.iter().map(|tier| text(tier.as_str())).collect()),
        ));
    }
    if let Some(escalation) = route.escalation() {
        fields.push(("escalation", text(escalation)));
    }
    if let Some(minimum) = route.min_context_tokens() {
        fields.push(("min_context_tokens", uint(minimum)?));
    }
    if let Some(minimum) = route.min_max_output_tokens() {
        fields.push(("min_max_output_tokens", uint(minimum)?));
    }
    Ok(object(fields))
}

fn override_value(override_: &Override) -> CanonicalValue {
    object(vec![
        ("scope", text(override_.scope().as_str())),
        ("target", text(override_.target())),
        ("pin_primary", optional_text(override_.pin_primary())),
        ("disable", string_array(override_.disable())),
        ("reason", text(override_.reason())),
        ("actor", text(override_.actor())),
    ])
}

/// The canonical preset document (§3.1 wire shape) with `extra` overrides
/// appended in declared order.
///
/// This is the digest preimage for `preset_digest` *and* the merge medium for a
/// separately supplied override document: one builder, so a merge cannot drift
/// from the digest.
fn preset_value(preset: &Preset, extra: &[CanonicalValue]) -> Result<CanonicalValue, CompileError> {
    let mut overrides: Vec<CanonicalValue> =
        preset.overrides().iter().map(override_value).collect();
    overrides.extend(extra.iter().cloned());

    let mut fields = vec![
        ("preset_version", uint(preset.preset_version())?),
        ("preset_id", text(preset.preset_id())),
        ("selection_mode", text(preset.selection_mode().as_str())),
        (
            "unknown_capability_policy",
            text(preset.unknown_capability_policy().as_str()),
        ),
        (
            "freshness",
            object(vec![
                (
                    "capability_ttl_s",
                    uint(preset.freshness().capability_ttl_s())?,
                ),
                (
                    "availability_ttl_s",
                    uint(preset.freshness().availability_ttl_s())?,
                ),
            ]),
        ),
        (
            "models",
            array_of(preset.models().iter().map(model_value).collect()),
        ),
        (
            "routes",
            array_of(
                preset
                    .routes()
                    .iter()
                    .map(route_value)
                    .collect::<Result<Vec<_>, _>>()?,
            ),
        ),
        (
            "fallback",
            object(vec![
                (
                    "on_route_failure",
                    text(preset.fallback().on_route_failure().as_str()),
                ),
                (
                    "on_attempt_failure",
                    text(preset.fallback().on_attempt_failure().as_str()),
                ),
                (
                    "max_fallbacks",
                    uint(preset.fallback().max_fallbacks() as u64)?,
                ),
                (
                    "max_escalations",
                    uint(preset.fallback().max_escalations() as u64)?,
                ),
            ]),
        ),
        (
            "spend",
            object(vec![
                (
                    "max_dispatches",
                    match preset.spend().max_dispatches() {
                        Some(limit) => uint(limit as u64)?,
                        None => CanonicalValue::Null,
                    },
                ),
                (
                    "max_cost_tier",
                    optional_text(preset.spend().max_cost_tier().map(CostTier::as_str)),
                ),
            ]),
        ),
        ("conductor", optional_text(preset.conductor())),
        ("overrides", array_of(overrides)),
    ];
    if let Some(description) = preset.description() {
        fields.push(("description", text(description)));
    }
    Ok(object(fields))
}

/// The canonical plan document: every field of the validated plan's v2 wire
/// form, with plan task order preserved.
fn plan_value(plan: &Plan) -> Result<CanonicalValue, CompileError> {
    let tasks = plan
        .tasks
        .iter()
        .map(|task| {
            Ok(object(vec![
                ("id", text(&task.id)),
                ("role", text(role_str(task.role))),
                ("archangel", text(archangel_str(task.archangel))),
                ("goal", text(&task.goal)),
                ("non_goals", string_array(&task.non_goals)),
                ("depends_on", string_array(&task.depends_on)),
                ("reads", string_array(&task.reads)),
                ("writes", string_array(&task.writes)),
                ("checks", string_array(&task.checks)),
                ("skills", string_array(&task.skills)),
                ("approvals", string_array(&task.approvals)),
                ("stop_conditions", string_array(&task.stop_conditions)),
            ]))
        })
        .collect::<Result<Vec<_>, CompileError>>()?;

    let mut fields = vec![
        ("plan_version", uint(plan.plan_version)?),
        ("approvals", string_array(&plan.approvals)),
        ("notes", string_array(&plan.notes)),
        ("mode", text(mode_str(plan.mode))),
        ("max_parallel", uint(plan.max_parallel as u64)?),
        ("max_dispatches", uint(plan.max_dispatches as u64)?),
        ("tasks", array_of(tasks)),
    ];
    if let Some(run_id) = &plan.run_id {
        fields.push(("run_id", text(run_id)));
    }
    if let Some(objective) = &plan.objective {
        fields.push(("objective", text(objective)));
    }
    if let Some(risk) = plan.risk {
        fields.push(("risk", text(risk_str(risk))));
    }
    Ok(object(fields))
}

fn snapshot_value(snapshot: &HostSnapshot) -> Result<CanonicalValue, CompileError> {
    let mut providers: Vec<&ProviderSnapshot> = snapshot.providers().iter().collect();
    providers.sort_by(|left, right| {
        left.provider_id()
            .as_bytes()
            .cmp(right.provider_id().as_bytes())
    });

    let mut provider_values = Vec::with_capacity(providers.len());
    for provider in providers {
        let mut models: Vec<&ModelSnapshot> = provider.models().iter().collect();
        models.sort_by(|left, right| left.model_id().as_bytes().cmp(right.model_id().as_bytes()));
        provider_values.push(object(vec![
            ("provider_id", text(provider.provider_id())),
            (
                "auth_status",
                optional_text(provider.auth_status().map(|status| status.as_str())),
            ),
            (
                "models",
                array_of(
                    models
                        .into_iter()
                        .map(model_snapshot_value)
                        .collect::<Result<Vec<_>, _>>()?,
                ),
            ),
        ]));
    }

    Ok(object(vec![
        ("snapshot_version", uint(snapshot.snapshot_version())?),
        ("observed_at_unix_s", uint(snapshot.observed_at_unix_s())?),
        (
            "catalog_complete",
            match snapshot.catalog_complete() {
                Some(value) => CanonicalValue::Bool(value),
                None => CanonicalValue::Null,
            },
        ),
        ("providers", array_of(provider_values)),
    ]))
}

fn model_snapshot_value(model: &ModelSnapshot) -> Result<CanonicalValue, CompileError> {
    let capabilities = match model.capabilities() {
        Some(capabilities) => object(vec![
            (
                "context_tokens",
                match capabilities.context_tokens() {
                    Some(value) => uint(value)?,
                    None => CanonicalValue::Null,
                },
            ),
            (
                "max_output_tokens",
                match capabilities.max_output_tokens() {
                    Some(value) => uint(value)?,
                    None => CanonicalValue::Null,
                },
            ),
            ("tool_calling", boolean(capabilities.tool_calling())),
            (
                "structured_output",
                boolean(capabilities.structured_output()),
            ),
            ("streaming", boolean(capabilities.streaming())),
            ("vision_input", boolean(capabilities.vision_input())),
        ]),
        None => CanonicalValue::Null,
    };
    Ok(object(vec![
        ("model_id", text(model.model_id())),
        (
            "availability",
            optional_text(
                model
                    .availability()
                    .map(|availability| availability.as_str()),
            ),
        ),
        ("capabilities", capabilities),
    ]))
}

fn boolean(value: Option<bool>) -> CanonicalValue {
    match value {
        Some(value) => CanonicalValue::Bool(value),
        None => CanonicalValue::Null,
    }
}

fn approved_models_value(preset: &Preset) -> Result<CanonicalValue, CompileError> {
    let mut models: Vec<&Model> = preset.models().iter().collect();
    models.sort_by(|left, right| left.id().as_bytes().cmp(right.id().as_bytes()));
    Ok(array_of(models.into_iter().map(model_value).collect()))
}

fn complexity_value(complexity: &Complexity) -> CanonicalValue {
    object(vec![
        ("tier", text(complexity.tier().as_str())),
        (
            "basis",
            array_of(
                complexity
                    .basis()
                    .iter()
                    .map(|basis| text(basis.as_str()))
                    .collect(),
            ),
        ),
    ])
}

fn requirements_value(requirements: &DraftRequirements) -> Result<CanonicalValue, CompileError> {
    Ok(object(vec![
        (
            "requires",
            array_of(
                requirements
                    .requires()
                    .iter()
                    .map(|requirement| text(requirement.as_str()))
                    .collect(),
            ),
        ),
        (
            "min_context_tokens",
            match requirements.min_context_tokens() {
                Some(minimum) => uint(minimum)?,
                None => CanonicalValue::Null,
            },
        ),
        (
            "min_max_output_tokens",
            match requirements.min_max_output_tokens() {
                Some(minimum) => uint(minimum)?,
                None => CanonicalValue::Null,
            },
        ),
    ]))
}

fn entry_capability(status: EntryStatus, has_requirements: bool) -> &'static str {
    match status {
        EntryStatus::UnknownAllowed => UNKNOWN_STATUS,
        EntryStatus::Verified if has_requirements => "satisfied",
        EntryStatus::Verified => "not_required",
    }
}

fn entry_value(
    entry: &ScreenedEntry,
    has_requirements: bool,
    preset: &Preset,
) -> Result<CanonicalValue, CompileError> {
    let model = preset.model(entry.model()).ok_or_else(|| {
        CompileError::new(
            capability::CODE_CHAIN_INVALID,
            None,
            format!(
                "decision references model {:?}, which the preset does not declare",
                entry.model()
            ),
        )
    })?;
    Ok(object(vec![
        ("ref", ref_value(model)),
        (
            "capability",
            text(entry_capability(entry.status(), has_requirements)),
        ),
        ("cost_tier", text(model.cost_tier().as_str())),
        ("family", family_value(model.family())),
    ]))
}

fn decision_value(
    task: &TaskCompilation<'_>,
    preset: &Preset,
) -> Result<CanonicalValue, CompileError> {
    let draft = task.draft;
    let has_requirements = ChainRequirements::from(draft.requirements()).has_requirements();

    let fallbacks = task
        .chain
        .fallbacks()
        .iter()
        .map(|entry| entry_value(entry, has_requirements, preset))
        .collect::<Result<Vec<_>, _>>()?;
    let escalation = match &task.chain.escalation {
        Some(entry) => entry_value(entry, has_requirements, preset)?,
        None => CanonicalValue::Null,
    };

    let excluded_refs = task
        .exclusions
        .as_ref()
        .map(|exclusions| {
            array_of(
                exclusions
                    .excluded_models()
                    .filter_map(|model_id| preset.model(model_id))
                    .map(ref_value)
                    .collect(),
            )
        })
        .unwrap_or_else(|| array_of(Vec::new()));

    let mut fields = vec![
        ("task", text(draft.task())),
        ("role", text(role_str(draft.role()))),
        ("class", text(draft.class().as_str())),
        ("complexity", complexity_value(draft.complexity())),
        (
            "primary",
            entry_value(&task.chain.primary, has_requirements, preset)?,
        ),
        ("fallbacks", array_of(fallbacks)),
        ("escalation", escalation),
        (
            "independence",
            object(vec![
                ("mode", text(draft.independence().as_str())),
                ("excluded_refs", excluded_refs),
            ]),
        ),
        ("estimate", CanonicalValue::Null),
        ("reason", text(&draft.reason())),
        ("evidence", array_of(Vec::new())),
    ];
    if has_requirements {
        fields.push(("requirements", requirements_value(draft.requirements())?));
    }
    Ok(object(fields))
}

// ---------------------------------------------------------------------------
// Unknowns and diagnostics, in a stable documented order
// ---------------------------------------------------------------------------

struct Row {
    key: (String, String, String, String, String),
    value: CanonicalValue,
}

struct DiagnosticRow {
    key: (String, String, String),
    value: CanonicalValue,
}

/// Sorted by `(task, intent, provider, model, requirement)`: task order is
/// semantic, everything inside one task is not, so it is sorted bytewise.
fn unknown_rows(tasks: &[TaskCompilation<'_>], preset: &Preset) -> Vec<Row> {
    let mut rows = Vec::new();
    for task in tasks {
        for unknown in &task.unknowns {
            let Some(intent) = task.chain.intent_of(unknown.model()) else {
                // Independence removed the entry, so its waiver no longer
                // applies to anything the policy can dispatch.
                continue;
            };
            let Some(model) = preset.model(unknown.model()) else {
                continue;
            };
            let requirement = unknown.kind().as_str();
            rows.push(Row {
                key: (
                    task.draft.task().to_owned(),
                    intent.as_str().to_owned(),
                    model.provider().to_owned(),
                    model.model().to_owned(),
                    requirement.to_owned(),
                ),
                value: object(vec![
                    ("task", text(task.draft.task())),
                    ("intent", text(intent.as_str())),
                    ("ref", ref_value(model)),
                    ("requirement", text(requirement)),
                    ("status", text(UNKNOWN_STATUS)),
                ]),
            });
        }
    }
    rows
}

/// Sorted by `(task, code, message)`; a task-wide diagnostic sorts first.
fn diagnostic_rows(tasks: &[TaskCompilation<'_>]) -> Vec<DiagnosticRow> {
    let mut rows = Vec::new();
    for task in tasks {
        for diagnostic in &task.diagnostics {
            let task_id = diagnostic.task().unwrap_or_default().to_owned();
            rows.push(DiagnosticRow {
                key: (
                    task_id,
                    diagnostic.code().to_owned(),
                    diagnostic.message().to_owned(),
                ),
                value: object(vec![
                    ("code", text(diagnostic.code())),
                    ("severity", text(diagnostic.severity().as_str())),
                    ("task", optional_text(diagnostic.task())),
                    ("message", text(diagnostic.message())),
                ]),
            });
        }
    }
    rows
}

// ---------------------------------------------------------------------------
// Wire vocabulary without an accessor elsewhere
// ---------------------------------------------------------------------------

fn role_str(role: Role) -> &'static str {
    match role {
        Role::Scout => "SCOUT",
        Role::Visionary => "VISIONARY",
        Role::Architect => "ARCHITECT",
        Role::Forge => "FORGE",
        Role::Oracle => "ORACLE",
        Role::Sentinel => "SENTINEL",
    }
}

fn archangel_str(archangel: Archangel) -> &'static str {
    match archangel {
        Archangel::Uriel => "URIEL",
        Archangel::Jophiel => "JOPHIEL",
        Archangel::Raziel => "RAZIEL",
        Archangel::Michael => "MICHAEL",
        Archangel::Gabriel => "GABRIEL",
        Archangel::Raphael => "RAPHAEL",
    }
}

fn mode_str(mode: Mode) -> &'static str {
    match mode {
        Mode::Lite => "Lite",
        Mode::Standard => "Standard",
        Mode::Orchestra => "Orchestra",
    }
}

fn risk_str(risk: Risk) -> &'static str {
    match risk {
        Risk::Low => "low",
        Risk::Medium => "medium",
        Risk::High => "high",
        Risk::Critical => "critical",
    }
}

// Every object in an override document must be a JSON object, matching the
// preset and plan wire contracts.
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct Map<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for Map<T> {
            type Value = Object<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }

        de.deserialize_map(Map(PhantomData))
    }
}
