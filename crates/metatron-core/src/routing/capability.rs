//! Host snapshot parsing and chain capability screening.
//!
//! This module implements the document-local boundary type of
//! `docs/design/routing-mir.md` §5.1 and the capability evaluation of §3.2 with
//! §3.3 steps 3 and 6. It is a pure data transform: no I/O, clock, network,
//! model call or filesystem access. Identical inputs produce an equal result.
//!
//! Two halves:
//!
//! 1. [`HostSnapshot::parse`] strictly decodes the host's reported state:
//!    bounded input, closed vocabularies, unknown fields refused at every object
//!    level, and absence as the single representation of "not observed".
//! 2. [`evaluate_chain`] screens one resolved chain against that snapshot and
//!    the preset's policy knobs, returning a filtered chain with diagnostics and
//!    recorded unknowns, or a typed refusal.
//!
//! Independence (§3.3 step 8), spend ceilings (step 9), `valid_until` (step 10)
//! and every digest/artifact concern (step 11, §3.4) are owned by later slices
//! and are deliberately absent. A compiler calls resolve → capability →
//! independence → spend → emit; this slice is only the second call.
//!
//! # Refusal codes
//!
//! Snapshot parsing returns a [`SnapshotError`] whose `code` is one of:
//!
//! - `routing.snapshot.invalid` — malformed shape, unknown field, bad identifier,
//!   duplicate provider/model id or another document-local violation.
//! - `routing.snapshot.unsupported_version` — `snapshot_version` is not `1`.
//! - `routing.snapshot.too_large` — input exceeds [`MAX_SNAPSHOT_BYTES`].
//! - `routing.snapshot.io` — never returned by [`HostSnapshot::parse`]; the
//!   adapter uses [`SnapshotError::io`] when it cannot read the host data.
//!
//! Chain screening returns a [`CapabilityError`] whose `code` is one of:
//!
//! - `routing.capability.unsatisfied` — an entry is known-unsatisfied, or
//!   unknown under `require_known`, and it is the primary or the required
//!   escalation (§3.3 step 6).
//! - `routing.capability.snapshot_missing` — no snapshot was supplied while the
//!   chain declares a requirement, under `require_known` (§3.3 step 6).
//! - `routing.chain.shape` — the chain contradicts its own selection mode
//!   (§3.3 step 7).
//! - `routing.chain.invalid` — the chain is not a legal chain at all: more than
//!   [`MAX_ROUTE_FALLBACKS`] fallbacks, a repeated model ref, or a model the
//!   preset does not declare.
//! - `routing.policy.incompatible_edition` — reused with its existing §3.1
//!   meaning (`adaptive` is not a Community mode) for a defensively reached
//!   adaptive preset.
//!
//! The one diagnostic code this slice can emit is
//! `routing.chain.fallback_exhausted`: screening removed the last fallback while
//! the preset requested `on_route_failure = next_fallback`, so the outcome
//! records the effective policy as `halt` together with that diagnostic. The
//! behavior is never changed silently (§3.3 step 6).
//!
//! # Unknown is absence, everywhere
//!
//! §5.1 requires the adapter to omit anything it did not observe and forbids
//! `false`, `0` or a default as a stand-in for unknown. This module therefore
//! models every optional observation as [`Option`] and accepts the wire token
//! `"unknown"` for `catalog_complete`, `auth_status` and `availability`, then
//! normalizes it to [`None`]. There is exactly one representation of unknown,
//! so `Some(false)` is a real host observation and is never confused with
//! absence. [`HostSnapshot::to_json`] re-emits only observed fields, so
//! omit-when-unknown survives a round trip.
//!
//! # Interpretations this slice had to fix
//!
//! The design states the rules but not every consequence. These choices are
//! explicit and conservative:
//!
//! 1. Only the §5.1 fields capability evaluation needs are interpreted:
//!    `snapshot_version`, `observed_at_unix_s`, `host.features.catalog_complete`,
//!    and each provider's `provider_id`, `auth_status`, `models[].model_id`,
//!    `availability` and `capabilities`. The remaining documented §5.1 fields
//!    (`host.adapter`, `host_version`, `probe_contract`, the other host features,
//!    `provider.quota`) are accepted so that the documented example parses, but
//!    they are not interpreted and are not re-emitted. Undocumented keys are
//!    still refused everywhere.
//! 2. `host`, `host.features` and `providers` may be absent; absence of any
//!    observation is unknown, never a default. `observed_at_unix_s` is required
//!    because it is the probe's own timestamp, not an observation.
//! 3. Provider and model ids reuse the §2.1 ref rule already in `preset.rs`
//!    (`1..=128` UTF-8 bytes, no control characters, no edge whitespace).
//!    Duplicate provider ids, or duplicate model ids within one provider, are
//!    refused because the §5.1 lookup would otherwise be ambiguous.
//! 4. `catalog_complete = false` means the host reports its catalog is
//!    incomplete, so an absent model stays unknown, not unavailable. Only
//!    `Some(true)` turns absence into a known-unavailable observation (§5.1).
//! 5. `availability = degraded` is usable; only `unavailable` removes an entry.
//!    §5.1 defines no "degraded is unusable" rule, so removing it would add a
//!    claim the snapshot does not make.
//! 6. Availability and auth are one gate (the §5.1 table row "Availability/auth
//!    | Yes | Unknown; `require_known` refuses"). Unknown auth removes an entry
//!    under `require_known` even when availability is `available`.
//! 7. [`Chain`] is the screening input rather than `resolve::RouteDraft`:
//!    `RouteDraft`'s fields are private and it has no public constructor outside
//!    `resolve.rs`, so a compiler-facing transform that could only be tested
//!    through a full plan would be untestable in isolation. [`Chain::from_draft`]
//!    adapts a draft without copying any resolve logic; a draft's task,
//!    requirements, primary, fallbacks and escalation all carry over.
//! 8. The escalation is "required" (§3.3 step 6) only when the preset declares
//!    `on_attempt_failure = escalate_once` and allows at least one escalation.
//!    Otherwise a removed escalation shortens the chain instead of refusing.
//! 9. The chain shape is validated on the drafted chain before screening, not
//!    on the filtered result: `preset.rs` already refuses a locked chain with
//!    fallbacks at parse time (§3.3 step 7), and a later pass must not launder a
//!    contradictory declaration by removing the offending entry. The
//!    `locked` + `next_fallback` check is unreachable through `Preset::parse`
//!    and exists as a defensive invariant.
//! 10. `preferred` adds no shape rule beyond "at most [`MAX_ROUTE_FALLBACKS`]
//!     fallbacks, distinct model refs": §3.3 step 7 only says it "may carry an
//!     ordered chain".
//! 11. The `halt` downgrade diagnostic fires only when screening actually
//!     removed at least one fallback and none remain. A chain that never had a
//!     fallback is not a screening-induced downgrade, so no diagnostic is
//!     invented for it.
//! 12. A chain with no `requires` and no numeric minimum needs no snapshot
//!     (§3.2's last bullet). Under `require_known` it still refuses with
//!     `routing.capability.unsatisfied` because availability/auth are unknown
//!     (§5.1's gate table), not with `snapshot_missing`, which §3.3 step 6
//!     reserves for "missing snapshot with any `requires`/minimum".

use std::collections::HashSet;
use std::fmt;
use std::marker::PhantomData;

use serde::de::{self, MapAccess, Unexpected, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::routing::preset::{
    AttemptFailure, CODE_INCOMPATIBLE_EDITION, MAX_REF_BYTES, MAX_ROUTE_FALLBACKS, Preset,
    Requirement, RouteFailure, SelectionMode, UnknownCapabilityPolicy,
};
use crate::routing::resolve::{DraftRequirements, RouteDraft};

/// The only supported host snapshot wire version.
pub const SNAPSHOT_VERSION: u64 = 1;
/// Maximum snapshot size in UTF-8 bytes, including whitespace.
pub const MAX_SNAPSHOT_BYTES: usize = 1024 * 1024;

/// Stable refusal code for a malformed or document-locally inconsistent snapshot.
pub const CODE_SNAPSHOT_INVALID: &str = "routing.snapshot.invalid";
/// Stable refusal code for an unsupported `snapshot_version`.
pub const CODE_SNAPSHOT_UNSUPPORTED_VERSION: &str = "routing.snapshot.unsupported_version";
/// Stable refusal code for a snapshot above [`MAX_SNAPSHOT_BYTES`].
pub const CODE_SNAPSHOT_TOO_LARGE: &str = "routing.snapshot.too_large";
/// Stable refusal code for an adapter read failure (`parse` never returns it).
pub const CODE_SNAPSHOT_IO: &str = "routing.snapshot.io";

/// Required capability or availability is unsatisfied or unusable (§3.3 step 6).
pub const CODE_CAPABILITY_UNSATISFIED: &str = "routing.capability.unsatisfied";
/// A requirement exists but no snapshot was supplied under `require_known`.
pub const CODE_SNAPSHOT_MISSING: &str = "routing.capability.snapshot_missing";
/// The chain contradicts the shape of its selection mode (§3.3 step 7).
pub const CODE_CHAIN_SHAPE: &str = "routing.chain.shape";
/// The chain is not a legal chain: bad count, repeated ref or undeclared model.
pub const CODE_CHAIN_INVALID: &str = "routing.chain.invalid";
/// Diagnostic: screening removed the last fallback, so the effective policy halts.
pub const CODE_FALLBACK_EXHAUSTED: &str = "routing.chain.fallback_exhausted";

// ---------------------------------------------------------------------------
// Host snapshot: interpreted types
// ---------------------------------------------------------------------------

/// Provider authentication state. Absence from the snapshot is unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthStatus {
    Ready,
    Missing,
}

impl AuthStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Missing => "missing",
        }
    }

    fn from_wire(wire: WireAuth) -> Option<Self> {
        match wire {
            WireAuth::Ready => Some(Self::Ready),
            WireAuth::Missing => Some(Self::Missing),
            WireAuth::Unknown => None,
        }
    }
}

/// Observed model availability. Absence from the snapshot is unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    Available,
    Degraded,
    Unavailable,
}

impl Availability {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Degraded => "degraded",
            Self::Unavailable => "unavailable",
        }
    }

    fn from_wire(wire: WireAvailability) -> Option<Self> {
        match wire {
            WireAvailability::Available => Some(Self::Available),
            WireAvailability::Degraded => Some(Self::Degraded),
            WireAvailability::Unavailable => Some(Self::Unavailable),
            WireAvailability::Unknown => None,
        }
    }
}

/// Capability observations for one model.
///
/// Every field is [`Option`]: absent means the host did not observe it, which
/// §3.2 treats as unknown. `Some(false)` is a meaningful observation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Capabilities {
    #[serde(skip_serializing_if = "Option::is_none")]
    context_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_output_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_calling: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    structured_output: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    streaming: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    vision_input: Option<bool>,
}

impl Capabilities {
    pub fn context_tokens(&self) -> Option<u64> {
        self.context_tokens
    }

    pub fn max_output_tokens(&self) -> Option<u64> {
        self.max_output_tokens
    }

    pub fn tool_calling(&self) -> Option<bool> {
        self.tool_calling
    }

    pub fn structured_output(&self) -> Option<bool> {
        self.structured_output
    }

    pub fn streaming(&self) -> Option<bool> {
        self.streaming
    }

    pub fn vision_input(&self) -> Option<bool> {
        self.vision_input
    }

    /// The observed value of one boolean requirement, if the host reported it.
    pub fn requirement(&self, requirement: Requirement) -> Option<bool> {
        match requirement {
            Requirement::ToolCalling => self.tool_calling,
            Requirement::StructuredOutput => self.structured_output,
            Requirement::Streaming => self.streaming,
            Requirement::VisionInput => self.vision_input,
        }
    }
}

/// One model as observed by the host adapter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModelSnapshot {
    model_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    availability: Option<Availability>,
    #[serde(skip_serializing_if = "Option::is_none")]
    capabilities: Option<Capabilities>,
}

impl ModelSnapshot {
    pub fn model_id(&self) -> &str {
        &self.model_id
    }

    pub fn availability(&self) -> Option<Availability> {
        self.availability
    }

    pub fn capabilities(&self) -> Option<&Capabilities> {
        self.capabilities.as_ref()
    }
}

/// One provider as observed by the host adapter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProviderSnapshot {
    provider_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    auth_status: Option<AuthStatus>,
    models: Vec<ModelSnapshot>,
}

impl ProviderSnapshot {
    pub fn provider_id(&self) -> &str {
        &self.provider_id
    }

    pub fn auth_status(&self) -> Option<AuthStatus> {
        self.auth_status
    }

    pub fn models(&self) -> &[ModelSnapshot] {
        &self.models
    }

    pub fn model(&self, model_id: &str) -> Option<&ModelSnapshot> {
        self.models.iter().find(|model| model.model_id == model_id)
    }
}

/// One host capability/availability snapshot (§5.1).
///
/// The adapter is the only producer. `catalog_complete` and every capability
/// field are [`Option`]: absence is unknown, and `Some(false)` is a distinct,
/// meaningful observation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostSnapshot {
    snapshot_version: u64,
    observed_at_unix_s: u64,
    catalog_complete: Option<bool>,
    providers: Vec<ProviderSnapshot>,
}

impl HostSnapshot {
    /// Parses one host snapshot from raw UTF-8 JSON.
    ///
    /// The raw input is bounded before decoding; unknown fields are refused at
    /// every object level and duplicate fields fail during decoding.
    pub fn parse(source: &str) -> Result<Self, SnapshotError> {
        if source.len() > MAX_SNAPSHOT_BYTES {
            return Err(SnapshotError::too_large(source.len()));
        }
        let Object(wire) =
            serde_json::from_str::<Object<WireSnapshot>>(source).map_err(|error| {
                SnapshotError::invalid(format!("invalid host snapshot JSON: {error}"))
            })?;

        if wire.snapshot_version != SNAPSHOT_VERSION {
            return Err(SnapshotError::unsupported_version(wire.snapshot_version));
        }

        let catalog_complete = wire
            .host
            .as_ref()
            .and_then(|Object(host)| host.features.as_ref())
            .and_then(|Object(features)| features.catalog_complete)
            .and_then(|catalog| match catalog {
                WireCatalog::Observed(value) => Some(value),
                WireCatalog::Unknown => None,
            });

        Ok(Self {
            snapshot_version: wire.snapshot_version,
            observed_at_unix_s: wire.observed_at_unix_s,
            catalog_complete,
            providers: parse_providers(wire.providers)?,
        })
    }

    /// Serializes the interpreted fields, omitting every unknown observation.
    ///
    /// This is not the canonical writer of §3.8 and must not feed a digest. It
    /// exists so a caller can persist or forward exactly what was observed:
    /// `parse(to_json())` is equal to the value it was called on.
    pub fn to_json(&self) -> Result<String, SnapshotError> {
        let wire = WireOutSnapshot {
            snapshot_version: self.snapshot_version,
            host: self.catalog_complete.map(|catalog_complete| WireOutHost {
                features: WireOutFeatures { catalog_complete },
            }),
            observed_at_unix_s: self.observed_at_unix_s,
            providers: &self.providers,
        };
        serde_json::to_string(&wire).map_err(|error| {
            SnapshotError::invalid(format!("could not serialize host snapshot: {error}"))
        })
    }

    pub fn snapshot_version(&self) -> u64 {
        self.snapshot_version
    }

    pub fn observed_at_unix_s(&self) -> u64 {
        self.observed_at_unix_s
    }

    pub fn catalog_complete(&self) -> Option<bool> {
        self.catalog_complete
    }

    pub fn providers(&self) -> &[ProviderSnapshot] {
        &self.providers
    }

    pub fn provider(&self, provider_id: &str) -> Option<&ProviderSnapshot> {
        self.providers
            .iter()
            .find(|provider| provider.provider_id == provider_id)
    }
}

/// Stable refusal from snapshot parsing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotError {
    code: &'static str,
    message: String,
}

impl SnapshotError {
    fn invalid(message: impl Into<String>) -> Self {
        Self {
            code: CODE_SNAPSHOT_INVALID,
            message: message.into(),
        }
    }

    fn unsupported_version(version: u64) -> Self {
        Self {
            code: CODE_SNAPSHOT_UNSUPPORTED_VERSION,
            message: format!("unsupported snapshot_version: {version}"),
        }
    }

    fn too_large(bytes: usize) -> Self {
        Self {
            code: CODE_SNAPSHOT_TOO_LARGE,
            message: format!(
                "snapshot input is {bytes} bytes; the maximum is {MAX_SNAPSHOT_BYTES}"
            ),
        }
    }

    /// Attributes an adapter read failure. [`HostSnapshot::parse`] never
    /// returns this code; the adapter that could not read the host data owns it.
    pub fn io(message: impl Into<String>) -> Self {
        Self {
            code: CODE_SNAPSHOT_IO,
            message: message.into(),
        }
    }

    /// Stable machine-readable refusal code.
    pub fn code(&self) -> &'static str {
        self.code
    }

    /// Bounded human-readable context.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for SnapshotError {}

// ---------------------------------------------------------------------------
// Host snapshot: strict wire decoder
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireSnapshot {
    snapshot_version: u64,
    #[serde(default)]
    host: Option<Object<WireHost>>,
    observed_at_unix_s: u64,
    #[serde(default)]
    providers: Vec<Object<WireProvider>>,
}

/// §5.1 host metadata. Only `features.catalog_complete` is interpreted.
#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireHost {
    #[serde(default)]
    adapter: Option<Value>,
    #[serde(default)]
    host_version: Option<Value>,
    #[serde(default)]
    probe_contract: Option<Value>,
    #[serde(default)]
    features: Option<Object<WireFeatures>>,
}

/// §5.1 host feature probes. Only `catalog_complete` is interpreted.
#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireFeatures {
    #[serde(default)]
    catalog_complete: Option<WireCatalog>,
    #[serde(default)]
    explicit_model_selection: Option<Value>,
    #[serde(default)]
    conductor_model_control: Option<Value>,
    #[serde(default)]
    per_model_permissions: Option<Value>,
    #[serde(default)]
    usage_cost: Option<Value>,
    #[serde(default)]
    availability_events: Option<Value>,
    #[serde(default)]
    quota_reporting: Option<Value>,
}

/// `true | false | "unknown"`; the token normalizes to absence.
#[derive(Clone, Copy)]
enum WireCatalog {
    Observed(bool),
    Unknown,
}

impl<'de> Deserialize<'de> for WireCatalog {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct CatalogVisitor;

        impl Visitor<'_> for CatalogVisitor {
            type Value = WireCatalog;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("true, false or \"unknown\"")
            }

            fn visit_bool<E: de::Error>(self, value: bool) -> Result<WireCatalog, E> {
                Ok(WireCatalog::Observed(value))
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<WireCatalog, E> {
                match value {
                    "true" => Ok(WireCatalog::Observed(true)),
                    "false" => Ok(WireCatalog::Observed(false)),
                    "unknown" => Ok(WireCatalog::Unknown),
                    other => Err(E::invalid_value(Unexpected::Str(other), &self)),
                }
            }
        }

        de.deserialize_any(CatalogVisitor)
    }
}

#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireProvider {
    provider_id: String,
    #[serde(default)]
    auth_status: Option<WireAuth>,
    #[serde(default)]
    quota: Option<Value>,
    #[serde(default)]
    models: Vec<Object<WireModel>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum WireAuth {
    Ready,
    Missing,
    Unknown,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireModel {
    model_id: String,
    #[serde(default)]
    availability: Option<WireAvailability>,
    #[serde(default)]
    capabilities: Option<Object<WireCapabilities>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum WireAvailability {
    Available,
    Degraded,
    Unavailable,
    Unknown,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireCapabilities {
    #[serde(default)]
    context_tokens: Option<u64>,
    #[serde(default)]
    max_output_tokens: Option<u64>,
    #[serde(default)]
    tool_calling: Option<bool>,
    #[serde(default)]
    structured_output: Option<bool>,
    #[serde(default)]
    streaming: Option<bool>,
    #[serde(default)]
    vision_input: Option<bool>,
}

#[derive(Serialize)]
struct WireOutSnapshot<'a> {
    snapshot_version: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    host: Option<WireOutHost>,
    observed_at_unix_s: u64,
    providers: &'a [ProviderSnapshot],
}

#[derive(Serialize)]
struct WireOutHost {
    features: WireOutFeatures,
}

#[derive(Serialize)]
struct WireOutFeatures {
    catalog_complete: bool,
}

fn parse_providers(
    wire: Vec<Object<WireProvider>>,
) -> Result<Vec<ProviderSnapshot>, SnapshotError> {
    let mut providers = Vec::with_capacity(wire.len());
    let mut provider_ids = HashSet::new();
    for (index, Object(provider)) in wire.into_iter().enumerate() {
        let path = format!("providers[{index}]");
        validate_ref(&format!("{path}.provider_id"), &provider.provider_id)?;
        if !provider_ids.insert(provider.provider_id.clone()) {
            return Err(invalid(
                &format!("{path}.provider_id"),
                format!("duplicate provider_id {:?}", provider.provider_id),
            ));
        }

        let mut models = Vec::with_capacity(provider.models.len());
        let mut model_ids = HashSet::new();
        for (position, Object(model)) in provider.models.into_iter().enumerate() {
            let model_path = format!("{path}.models[{position}]");
            validate_ref(&format!("{model_path}.model_id"), &model.model_id)?;
            if !model_ids.insert(model.model_id.clone()) {
                return Err(invalid(
                    &format!("{model_path}.model_id"),
                    format!("duplicate model_id {:?}", model.model_id),
                ));
            }
            models.push(ModelSnapshot {
                model_id: model.model_id,
                availability: model.availability.and_then(Availability::from_wire),
                capabilities: model.capabilities.map(|Object(capabilities)| Capabilities {
                    context_tokens: capabilities.context_tokens,
                    max_output_tokens: capabilities.max_output_tokens,
                    tool_calling: capabilities.tool_calling,
                    structured_output: capabilities.structured_output,
                    streaming: capabilities.streaming,
                    vision_input: capabilities.vision_input,
                }),
            });
        }

        providers.push(ProviderSnapshot {
            provider_id: provider.provider_id,
            auth_status: provider.auth_status.and_then(AuthStatus::from_wire),
            models,
        });
    }
    Ok(providers)
}

fn validate_ref(path: &str, value: &str) -> Result<(), SnapshotError> {
    let bytes = value.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_REF_BYTES {
        return Err(invalid(
            path,
            format!("expected 1..={MAX_REF_BYTES} UTF-8 bytes"),
        ));
    }
    if value.trim() != value {
        return Err(invalid(
            path,
            "must not be blank or have leading/trailing whitespace",
        ));
    }
    if bytes.iter().any(u8::is_ascii_control) {
        return Err(invalid(path, "must not contain ASCII control characters"));
    }
    Ok(())
}

fn invalid(path: &str, message: impl fmt::Display) -> SnapshotError {
    SnapshotError::invalid(format!("{path}: {message}"))
}

// ---------------------------------------------------------------------------
// Chain: the screening input
// ---------------------------------------------------------------------------

/// Capability requirements declared by the route that produced a chain.
///
/// [`ChainRequirements::default`] means "no requirement", which §3.2 says is the
/// only case that needs no capability claim. Requirements apply to every entry
/// of the chain, exactly as the preset route declares them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChainRequirements {
    requires: Vec<Requirement>,
    min_context_tokens: Option<u64>,
    min_max_output_tokens: Option<u64>,
}

impl ChainRequirements {
    pub fn new(
        requires: Vec<Requirement>,
        min_context_tokens: Option<u64>,
        min_max_output_tokens: Option<u64>,
    ) -> Self {
        Self {
            requires,
            min_context_tokens,
            min_max_output_tokens,
        }
    }

    pub fn requires(&self) -> &[Requirement] {
        &self.requires
    }

    pub fn min_context_tokens(&self) -> Option<u64> {
        self.min_context_tokens
    }

    pub fn min_max_output_tokens(&self) -> Option<u64> {
        self.min_max_output_tokens
    }

    /// Whether any capability claim is required at all.
    pub fn has_requirements(&self) -> bool {
        !self.requires.is_empty()
            || self.min_context_tokens.is_some()
            || self.min_max_output_tokens.is_some()
    }
}

impl From<&DraftRequirements> for ChainRequirements {
    fn from(draft: &DraftRequirements) -> Self {
        Self {
            requires: draft.requires().to_vec(),
            min_context_tokens: draft.min_context_tokens(),
            min_max_output_tokens: draft.min_max_output_tokens(),
        }
    }
}

/// One resolved chain: a primary, up to [`MAX_ROUTE_FALLBACKS`] fallbacks and at
/// most one escalation, plus the route's capability requirements.
///
/// Model identifiers are preset model ids, not host refs. Build it from
/// [`RouteDraft`] with [`Chain::from_draft`] inside the compiler; build it
/// directly in tests or for a pinned manual chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chain {
    task: Option<String>,
    requirements: ChainRequirements,
    primary: String,
    fallbacks: Vec<String>,
    escalation: Option<String>,
}

impl Chain {
    pub fn new(primary: impl Into<String>) -> Self {
        Self {
            task: None,
            requirements: ChainRequirements::default(),
            primary: primary.into(),
            fallbacks: Vec::new(),
            escalation: None,
        }
    }

    /// Adapts the resolve slice's draft for capability screening.
    pub fn from_draft(draft: &RouteDraft) -> Self {
        Self {
            task: Some(draft.task().to_string()),
            requirements: ChainRequirements::from(draft.requirements()),
            primary: draft.primary().to_string(),
            fallbacks: draft.fallbacks().to_vec(),
            escalation: draft.escalation().map(str::to_string),
        }
    }

    pub fn with_task(mut self, task: impl Into<String>) -> Self {
        self.task = Some(task.into());
        self
    }

    pub fn with_requirements(mut self, requirements: ChainRequirements) -> Self {
        self.requirements = requirements;
        self
    }

    pub fn with_fallbacks(mut self, fallbacks: Vec<String>) -> Self {
        self.fallbacks = fallbacks;
        self
    }

    pub fn with_escalation(mut self, escalation: impl Into<String>) -> Self {
        self.escalation = Some(escalation.into());
        self
    }

    pub fn task(&self) -> Option<&str> {
        self.task.as_deref()
    }

    pub fn requirements(&self) -> &ChainRequirements {
        &self.requirements
    }

    pub fn primary(&self) -> &str {
        &self.primary
    }

    pub fn fallbacks(&self) -> &[String] {
        &self.fallbacks
    }

    pub fn escalation(&self) -> Option<&str> {
        self.escalation.as_deref()
    }

    fn model_ids(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.primary.as_str())
            .chain(self.fallbacks.iter().map(String::as_str))
            .chain(self.escalation.as_deref())
    }
}

// ---------------------------------------------------------------------------
// Outcome types
// ---------------------------------------------------------------------------

/// Whether a kept entry's requirement state is fully observed or waived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryStatus {
    /// Every required field was observed and satisfied.
    Verified,
    /// At least one required field is unknown, kept under `allow_unknown`.
    UnknownAllowed,
}

/// One entry of the screened chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenedEntry {
    model: String,
    status: EntryStatus,
}

impl ScreenedEntry {
    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn status(&self) -> EntryStatus {
        self.status
    }
}

/// The chain after capability screening.
///
/// The primary is always present: removing the primary is a refusal, never a
/// silent promotion of a fallback into the primary slot (§3.3 step 6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenedChain {
    primary: ScreenedEntry,
    fallbacks: Vec<ScreenedEntry>,
    escalation: Option<ScreenedEntry>,
}

impl ScreenedChain {
    pub fn primary(&self) -> &ScreenedEntry {
        &self.primary
    }

    pub fn fallbacks(&self) -> &[ScreenedEntry] {
        &self.fallbacks
    }

    pub fn escalation(&self) -> Option<&ScreenedEntry> {
        self.escalation.as_ref()
    }
}

/// Which observation is unknown for one kept entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnknownKind {
    Auth,
    Availability,
    Requirement(Requirement),
    MinContextTokens,
    MinMaxOutputTokens,
}

impl UnknownKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auth => "auth",
            Self::Availability => "availability",
            Self::Requirement(requirement) => requirement.as_str(),
            Self::MinContextTokens => "min_context_tokens",
            Self::MinMaxOutputTokens => "min_max_output_tokens",
        }
    }
}

/// One recorded unknown under `allow_unknown`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownEntry {
    task: Option<String>,
    model: String,
    kind: UnknownKind,
}

impl UnknownEntry {
    pub fn task(&self) -> Option<&str> {
        self.task.as_deref()
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn kind(&self) -> UnknownKind {
        self.kind
    }
}

/// Stable, attributed compiler diagnostic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    code: &'static str,
    task: Option<String>,
    message: String,
}

impl Diagnostic {
    pub fn code(&self) -> &'static str {
        self.code
    }

    pub fn task(&self) -> Option<&str> {
        self.task.as_deref()
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

/// A screened chain, the effective failure policy and everything observed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapabilityOutcome {
    chain: ScreenedChain,
    requested_route_failure: RouteFailure,
    effective_route_failure: RouteFailure,
    diagnostics: Vec<Diagnostic>,
    unknowns: Vec<UnknownEntry>,
}

impl CapabilityOutcome {
    pub fn chain(&self) -> &ScreenedChain {
        &self.chain
    }

    /// The `on_route_failure` the preset asked for.
    pub fn requested_route_failure(&self) -> RouteFailure {
        self.requested_route_failure
    }

    /// The policy the compiled chain can actually honor.
    pub fn effective_route_failure(&self) -> RouteFailure {
        self.effective_route_failure
    }

    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    pub fn unknowns(&self) -> &[UnknownEntry] {
        &self.unknowns
    }
}

/// Stable, attributed refusal from chain screening.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapabilityError {
    code: &'static str,
    task: Option<String>,
    model: Option<String>,
    message: String,
}

impl CapabilityError {
    fn new(
        code: &'static str,
        task: Option<&str>,
        model: Option<&str>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            code,
            task: task.map(str::to_string),
            model: model.map(str::to_string),
            message: message.into(),
        }
    }

    fn removed(chain: &Chain, model: &str, removal: &Removal) -> Self {
        let mut message = format!("model {model:?}");
        if !removal.reasons.is_empty() {
            message.push_str(" is ");
            message.push_str(&removal.reasons.join("; "));
        } else if removal.unknown {
            message.push_str(" has unknown observations");
        }
        if removal.unknown {
            message.push_str(" under require_known");
        }
        Self::new(
            CODE_CAPABILITY_UNSATISFIED,
            chain.task.as_deref(),
            Some(model),
            message,
        )
    }

    /// Stable machine-readable refusal code.
    pub fn code(&self) -> &'static str {
        self.code
    }

    /// Task this refusal is attributed to, when the chain names one.
    pub fn task(&self) -> Option<&str> {
        self.task.as_deref()
    }

    /// Model whose entry caused the refusal, when it is model-specific.
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// Bounded human-readable context.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for CapabilityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for CapabilityError {}

/// One entry's screening decision.
enum Screening {
    Kept(EntryStatus),
    Removed(Removal),
}

/// Why screening removed an entry.
struct Removal {
    /// True when the causes are unknown observations, not known failures.
    unknown: bool,
    reasons: Vec<String>,
}

// ---------------------------------------------------------------------------
// §3.3 step 6: screening
// ---------------------------------------------------------------------------

/// Screens one resolved chain against the host snapshot (§3.2, §3.3 step 6).
///
/// Pure and deterministic. A primary or required escalation that cannot be
/// kept refuses; a fallback that cannot be kept is removed and the chain
/// shortens. Unknown observations are waived only under `allow_unknown`, where
/// they are kept on the entry and recorded in [`CapabilityOutcome::unknowns`].
/// When screening removes the last fallback of a `next_fallback` chain, the
/// outcome records `halt` plus [`CODE_FALLBACK_EXHAUSTED`].
pub fn evaluate_chain(
    chain: &Chain,
    preset: &Preset,
    snapshot: Option<&HostSnapshot>,
) -> Result<CapabilityOutcome, CapabilityError> {
    validate_chain(chain, preset)?;

    let policy = preset.unknown_capability_policy();
    if snapshot.is_none()
        && chain.requirements.has_requirements()
        && policy == UnknownCapabilityPolicy::RequireKnown
    {
        return Err(CapabilityError::new(
            CODE_SNAPSHOT_MISSING,
            chain.task.as_deref(),
            Some(&chain.primary),
            "no host snapshot is available and the chain declares capability requirements",
        ));
    }

    let mut unknowns = Vec::new();
    let primary = match screen_entry(
        chain,
        &chain.primary,
        preset,
        snapshot,
        policy,
        &mut unknowns,
    )? {
        Screening::Kept(status) => ScreenedEntry {
            model: chain.primary.clone(),
            status,
        },
        Screening::Removed(removal) => {
            return Err(CapabilityError::removed(chain, &chain.primary, &removal));
        }
    };

    let mut fallbacks = Vec::with_capacity(chain.fallbacks.len());
    let mut removed_fallbacks = 0usize;
    for model_id in &chain.fallbacks {
        match screen_entry(chain, model_id, preset, snapshot, policy, &mut unknowns)? {
            Screening::Kept(status) => fallbacks.push(ScreenedEntry {
                model: model_id.clone(),
                status,
            }),
            Screening::Removed(_) => removed_fallbacks += 1,
        }
    }

    let escalation = match chain.escalation.as_deref() {
        None => None,
        Some(model_id) => {
            match screen_entry(chain, model_id, preset, snapshot, policy, &mut unknowns)? {
                Screening::Kept(status) => Some(ScreenedEntry {
                    model: model_id.to_string(),
                    status,
                }),
                Screening::Removed(removal) => {
                    if escalation_required(preset) {
                        return Err(CapabilityError::removed(chain, model_id, &removal));
                    }
                    None
                }
            }
        }
    };

    let requested_route_failure = preset.fallback().on_route_failure();
    let mut diagnostics = Vec::new();
    let effective_route_failure = if requested_route_failure == RouteFailure::NextFallback
        && removed_fallbacks > 0
        && fallbacks.is_empty()
    {
        diagnostics.push(Diagnostic {
            code: CODE_FALLBACK_EXHAUSTED,
            task: chain.task.clone(),
            message: format!(
                "capability screening removed all {removed_fallbacks} fallback(s); the requested \
                 on_route_failure \"next_fallback\" has no eligible entry and the effective \
                 policy halts after the primary"
            ),
        });
        RouteFailure::Halt
    } else {
        requested_route_failure
    };

    Ok(CapabilityOutcome {
        chain: ScreenedChain {
            primary,
            fallbacks,
            escalation,
        },
        requested_route_failure,
        effective_route_failure,
        diagnostics,
        unknowns,
    })
}

fn escalation_required(preset: &Preset) -> bool {
    preset.fallback().on_attempt_failure() == AttemptFailure::EscalateOnce
        && preset.fallback().max_escalations() >= 1
}

/// Validates chain invariants and its own selection mode (§3.3 step 7).
///
/// Run on the drafted chain, before screening, so a contradictory declaration
/// cannot be laundered by removing the offending entry.
fn validate_chain(chain: &Chain, preset: &Preset) -> Result<(), CapabilityError> {
    if chain.fallbacks.len() > MAX_ROUTE_FALLBACKS {
        return Err(CapabilityError::new(
            CODE_CHAIN_INVALID,
            chain.task.as_deref(),
            None,
            format!(
                "expected at most {MAX_ROUTE_FALLBACKS} fallbacks, found {}",
                chain.fallbacks.len()
            ),
        ));
    }

    let mut seen = HashSet::new();
    for model_id in chain.model_ids() {
        if !seen.insert(model_id) {
            return Err(CapabilityError::new(
                CODE_CHAIN_INVALID,
                chain.task.as_deref(),
                Some(model_id),
                format!("duplicate chain model {model_id:?}"),
            ));
        }
    }

    for model_id in chain.model_ids() {
        if preset.model(model_id).is_none() {
            return Err(CapabilityError::new(
                CODE_CHAIN_INVALID,
                chain.task.as_deref(),
                Some(model_id),
                format!("model {model_id:?} is not declared by the preset"),
            ));
        }
    }

    match preset.selection_mode() {
        SelectionMode::Locked => {
            if !chain.fallbacks.is_empty()
                || chain.escalation.is_some()
                || preset.fallback().on_route_failure() != RouteFailure::Halt
            {
                return Err(CapabilityError::new(
                    CODE_CHAIN_SHAPE,
                    chain.task.as_deref(),
                    None,
                    "locked mode requires exactly one primary with no fallbacks, no escalation \
                     and on_route_failure \"halt\"",
                ));
            }
        }
        SelectionMode::Preferred => {}
        // Unreachable through `Preset::parse`, which refuses adaptive with this
        // code already; kept as a defensive invariant.
        SelectionMode::Adaptive => {
            return Err(CapabilityError::new(
                CODE_INCOMPATIBLE_EDITION,
                chain.task.as_deref(),
                None,
                "selection_mode \"adaptive\" is not available in Community",
            ));
        }
    }

    Ok(())
}

fn screen_entry(
    chain: &Chain,
    model_id: &str,
    preset: &Preset,
    snapshot: Option<&HostSnapshot>,
    policy: UnknownCapabilityPolicy,
    unknowns: &mut Vec<UnknownEntry>,
) -> Result<Screening, CapabilityError> {
    let model = preset.model(model_id).ok_or_else(|| {
        CapabilityError::new(
            CODE_CHAIN_INVALID,
            chain.task.as_deref(),
            Some(model_id),
            format!("model {model_id:?} is not declared by the preset"),
        )
    })?;

    let observed_provider = snapshot.and_then(|snapshot| snapshot.provider(model.provider()));
    let observed_model = observed_provider.and_then(|provider| provider.model(model.model()));
    let capabilities = observed_model.and_then(ModelSnapshot::capabilities);

    let mut unavailable = Vec::new();
    let mut unsatisfied = Vec::new();
    let mut unknown = Vec::new();

    match snapshot {
        None => {
            unknown.push(UnknownKind::Auth);
            unknown.push(UnknownKind::Availability);
        }
        Some(snapshot) => {
            match observed_provider.and_then(ProviderSnapshot::auth_status) {
                Some(AuthStatus::Ready) => {}
                Some(AuthStatus::Missing) => {
                    unavailable.push("auth_status is missing".to_string());
                }
                None => unknown.push(UnknownKind::Auth),
            }

            match observed_model {
                Some(model) => match model.availability() {
                    Some(Availability::Available | Availability::Degraded) => {}
                    Some(Availability::Unavailable) => {
                        unavailable.push("availability is unavailable".to_string());
                    }
                    None => unknown.push(UnknownKind::Availability),
                },
                None => {
                    if snapshot.catalog_complete() == Some(true) {
                        unavailable.push("absent from a complete catalog".to_string());
                    } else {
                        unknown.push(UnknownKind::Availability);
                    }
                }
            }
        }
    }

    for requirement in chain.requirements.requires() {
        match capabilities.and_then(|capabilities| capabilities.requirement(*requirement)) {
            Some(true) => {}
            Some(false) => unsatisfied.push(format!("{} is reported false", requirement.as_str())),
            None => push_unique(&mut unknown, UnknownKind::Requirement(*requirement)),
        }
    }
    if let Some(minimum) = chain.requirements.min_context_tokens() {
        match capabilities.and_then(Capabilities::context_tokens) {
            Some(value) if value >= minimum => {}
            Some(value) => unsatisfied.push(format!(
                "context_tokens {value} is below the minimum {minimum}"
            )),
            None => push_unique(&mut unknown, UnknownKind::MinContextTokens),
        }
    }
    if let Some(minimum) = chain.requirements.min_max_output_tokens() {
        match capabilities.and_then(Capabilities::max_output_tokens) {
            Some(value) if value >= minimum => {}
            Some(value) => unsatisfied.push(format!(
                "max_output_tokens {value} is below the minimum {minimum}"
            )),
            None => push_unique(&mut unknown, UnknownKind::MinMaxOutputTokens),
        }
    }

    // Known failures dominate unknown observations for the same entry: a model
    // that is known-unusable is removed whatever the policy says.
    if !unavailable.is_empty() || !unsatisfied.is_empty() {
        let mut reasons = unavailable;
        reasons.extend(unsatisfied);
        return Ok(Screening::Removed(Removal {
            unknown: false,
            reasons,
        }));
    }

    if unknown.is_empty() {
        return Ok(Screening::Kept(EntryStatus::Verified));
    }

    if policy == UnknownCapabilityPolicy::RequireKnown {
        return Ok(Screening::Removed(Removal {
            unknown: true,
            reasons: unknown
                .iter()
                .map(|kind| format!("unknown ({} not reported)", kind.as_str()))
                .collect(),
        }));
    }

    for kind in unknown {
        unknowns.push(UnknownEntry {
            task: chain.task.clone(),
            model: model_id.to_string(),
            kind,
        });
    }
    Ok(Screening::Kept(EntryStatus::UnknownAllowed))
}

fn push_unique(kinds: &mut Vec<UnknownKind>, kind: UnknownKind) {
    if !kinds.contains(&kind) {
        kinds.push(kind);
    }
}

// Serde structs also accept positional sequences; every snapshot object must be
// a JSON object, matching the preset and plan wire contracts.
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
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
