//! Community routing preset schema v1 parser.
//!
//! This module implements the document-local half of
//! `docs/design/routing-mir.md` §3.1 and §3.7. It parses one operator-authored
//! preset as strict, size-bounded JSON, then validates every invariant that can
//! be decided from the preset alone: closed vocabularies, identifiers, model
//! references, route chains, duplicate route precedence, document-local
//! independence declarations, spend cost tiers and override references.
//!
//! Plan-bound work is deliberately left to the compiler: task override targets,
//! dispatch ceilings against the plan/mode, route coverage for a plan, capability
//! snapshot evaluation, fallback removal and the final independence closure.
//!
//! # Refusal codes
//!
//! [`Preset::parse`] returns a [`PresetError`] whose `code` is one of:
//!
//! - `routing.preset.invalid` — malformed shape, unknown field, bad identifier,
//!   unresolved reference or another document-local invariant.
//! - `routing.preset.unsupported_version` — `preset_version` is not `1`.
//! - `routing.policy.incompatible_edition` — Community refuses `selection_mode:
//!   "adaptive"`.
//!
//! # Precise §3 gaps resolved here
//!
//! The design does not spell out every bound. This parser makes the following
//! explicit, conservative choices:
//!
//! 1. Model and route identifiers use the §2.1 policy/preset/registry ID rule
//!    (`1..=64` ASCII bytes, `[A-Za-z0-9._-]`). §3.1 only says they are unique.
//! 2. A family `value` is treated as an opaque label with the same
//!    nonblank/no-control/no-edge-whitespace rule as a model ref, bounded to
//!    `1..=128` bytes. §3.1 does not state a family-value length.
//! 3. Override `reason` is bounded to 512 bytes and `actor` to 128 bytes, both
//!    nonblank. §3.7 states no text bounds.
//! 4. `models`, `routes`, `fallback` and `spend` are required objects/arrays;
//!    `description`, `freshness`, `overrides` and `conductor` may be absent, and
//!    an absent `family`, `escalation` or `conductor` is equivalent to `null`.
//! 5. A route that names both `role` and `class` is treated as class-scoped,
//!    because §2.2 makes class a projection of role. Duplicate precedence is
//!    detected by overlapping complexity sets within the class-scoped group and,
//!    separately, within the role-scoped group; a tiered and an untiered route
//!    are distinct §3.3 step 4 levels and may coexist.
//! 6. `distinct_family` is checked against the route's own chain here. Whether
//!    every author-closure model has a known family is plan-bound and remains the
//!    compiler's job.
//! 7. Locked chain shape (§3.3 step 7) is refused at parse time so it cannot
//!    reach the compiler as a contradictory preset.
//! 8. Spend limits remain compiler checks. This parser only validates the shape
//!    (`max_dispatches` is positive or null, `max_cost_tier` is a known tier) and
//!    the local model references. The plan/mode dispatch ceiling, cost-tier
//!    ceiling against the effective chain, and override task existence are
//!    decided after capability screening, exactly as §3.3 orders them.
//!
//! Runtime does not parse a preset during dispatch; the compiler emits an
//! immutable policy artifact.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::marker::PhantomData;

use serde::de::{MapAccess, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Deserializer};

use crate::plan::Role;
use crate::routing::{ComplexityTier, TaskClass};

/// The only supported preset wire version.
pub const PRESET_VERSION: u64 = 1;
/// Maximum preset file size in UTF-8 bytes, including whitespace.
pub const MAX_PRESET_BYTES: usize = 256 * 1024;
/// Maximum number of model entries.
pub const MAX_MODELS: usize = 128;
/// Maximum number of route entries.
pub const MAX_ROUTES: usize = 64;
/// Maximum number of overrides.
pub const MAX_OVERRIDES: usize = 64;
/// Maximum number of fallbacks on one route.
pub const MAX_ROUTE_FALLBACKS: usize = 3;
/// Maximum byte length of a preset/model/route identifier.
pub const MAX_ID_BYTES: usize = 64;
/// Maximum byte length of a provider, model or family identifier.
pub const MAX_REF_BYTES: usize = 128;
/// Maximum byte length of the optional description.
pub const MAX_DESCRIPTION_BYTES: usize = 512;
/// Maximum byte length of one override reason.
pub const MAX_OVERRIDE_REASON_BYTES: usize = 512;
/// Maximum byte length of one override actor.
pub const MAX_OVERRIDE_ACTOR_BYTES: usize = 128;

/// Stable refusal code for a malformed or document-locally inconsistent preset.
pub const CODE_INVALID: &str = "routing.preset.invalid";
/// Stable refusal code for an unsupported `preset_version`.
pub const CODE_UNSUPPORTED_VERSION: &str = "routing.preset.unsupported_version";
/// Stable refusal code for a Pro-only selection mode in Community.
pub const CODE_INCOMPATIBLE_EDITION: &str = "routing.policy.incompatible_edition";

const DEFAULT_CAPABILITY_TTL_S: u64 = 86_400;
const DEFAULT_AVAILABILITY_TTL_S: u64 = 300;

/// Selected policy mode. Community accepts `locked` and `preferred`; `adaptive`
/// parses so that it can be refused with the edition-specific code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionMode {
    Locked,
    Preferred,
    Adaptive,
}

impl SelectionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Locked => "locked",
            Self::Preferred => "preferred",
            Self::Adaptive => "adaptive",
        }
    }
}

/// How an unknown capability is treated during compilation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnknownCapabilityPolicy {
    #[default]
    RequireKnown,
    AllowUnknown,
}

impl UnknownCapabilityPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RequireKnown => "require_known",
            Self::AllowUnknown => "allow_unknown",
        }
    }
}

/// Closed capability requirement vocabulary v1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Requirement {
    ToolCalling,
    StructuredOutput,
    Streaming,
    VisionInput,
}

impl Requirement {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ToolCalling => "tool_calling",
            Self::StructuredOutput => "structured_output",
            Self::Streaming => "streaming",
            Self::VisionInput => "vision_input",
        }
    }
}

/// Categorical cost tier. Ordering is `economy < standard < premium` and is used
/// only to enforce the declared spend ceiling over route chains.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostTier {
    Economy,
    Standard,
    Premium,
}

impl CostTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Economy => "economy",
            Self::Standard => "standard",
            Self::Premium => "premium",
        }
    }
}

/// Reviewer independence mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndependenceMode {
    #[default]
    IdentityOnly,
    DistinctModel,
    DistinctFamily,
}

impl IndependenceMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::IdentityOnly => "identity_only",
            Self::DistinctModel => "distinct_model",
            Self::DistinctFamily => "distinct_family",
        }
    }
}

/// Declared route failures that may advance the chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteFailure {
    NextFallback,
    Halt,
}

impl RouteFailure {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NextFallback => "next_fallback",
            Self::Halt => "halt",
        }
    }
}

/// Declared attempt-failure handling.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptFailure {
    RetrySame,
    EscalateOnce,
    Halt,
}

impl AttemptFailure {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RetrySame => "retry_same",
            Self::EscalateOnce => "escalate_once",
            Self::Halt => "halt",
        }
    }
}

/// Scope of a manual override.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverrideScope {
    Task,
    Class,
    Role,
}

impl OverrideScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Task => "task",
            Self::Class => "class",
            Self::Role => "role",
        }
    }
}

/// Family provenance accepted in a preset. Host-probe provenance belongs to the
/// registry, not to operator-authored preset data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum FamilySource {
    #[serde(rename = "operator_declared")]
    OperatorDeclared,
}

impl FamilySource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OperatorDeclared => "operator_declared",
        }
    }
}

/// TTL inputs used only to derive policy validity. Positive integers.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Freshness {
    #[serde(default = "default_capability_ttl_s")]
    capability_ttl_s: u64,
    #[serde(default = "default_availability_ttl_s")]
    availability_ttl_s: u64,
}

impl Default for Freshness {
    fn default() -> Self {
        Self {
            capability_ttl_s: DEFAULT_CAPABILITY_TTL_S,
            availability_ttl_s: DEFAULT_AVAILABILITY_TTL_S,
        }
    }
}

impl Freshness {
    pub fn capability_ttl_s(&self) -> u64 {
        self.capability_ttl_s
    }

    pub fn availability_ttl_s(&self) -> u64 {
        self.availability_ttl_s
    }
}

fn default_capability_ttl_s() -> u64 {
    DEFAULT_CAPABILITY_TTL_S
}

fn default_availability_ttl_s() -> u64 {
    DEFAULT_AVAILABILITY_TTL_S
}

/// Operator-declared model family. Display/audit data, never a capability fact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Family {
    value: String,
    source: FamilySource,
}

impl Family {
    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn source(&self) -> FamilySource {
        self.source
    }
}

/// One declared preset model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    id: String,
    provider: String,
    model: String,
    cost_tier: CostTier,
    family: Option<Family>,
}

impl Model {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn provider(&self) -> &str {
        &self.provider
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn cost_tier(&self) -> CostTier {
        self.cost_tier
    }

    pub fn family(&self) -> Option<&Family> {
        self.family.as_ref()
    }
}

/// One declared route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    route_id: String,
    role: Option<Role>,
    class: Option<TaskClass>,
    complexity: Option<Vec<ComplexityTier>>,
    primary: String,
    fallbacks: Vec<String>,
    escalation: Option<String>,
    requires: Vec<Requirement>,
    min_context_tokens: Option<u64>,
    min_max_output_tokens: Option<u64>,
    independence: IndependenceMode,
}

impl Route {
    pub fn route_id(&self) -> &str {
        &self.route_id
    }

    pub fn role(&self) -> Option<Role> {
        self.role
    }

    pub fn class(&self) -> Option<TaskClass> {
        self.class
    }

    pub fn complexity(&self) -> Option<&[ComplexityTier]> {
        self.complexity.as_deref()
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

    pub fn requires(&self) -> &[Requirement] {
        &self.requires
    }

    pub fn min_context_tokens(&self) -> Option<u64> {
        self.min_context_tokens
    }

    pub fn min_max_output_tokens(&self) -> Option<u64> {
        self.min_max_output_tokens
    }

    pub fn independence(&self) -> IndependenceMode {
        self.independence
    }
}

/// Fallback and escalation policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fallback {
    on_route_failure: RouteFailure,
    on_attempt_failure: AttemptFailure,
    max_fallbacks: usize,
    max_escalations: usize,
}

impl Fallback {
    pub fn on_route_failure(&self) -> RouteFailure {
        self.on_route_failure
    }

    pub fn on_attempt_failure(&self) -> AttemptFailure {
        self.on_attempt_failure
    }

    pub fn max_fallbacks(&self) -> usize {
        self.max_fallbacks
    }

    pub fn max_escalations(&self) -> usize {
        self.max_escalations
    }
}

/// Categorical spend ceilings declared by the preset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spend {
    max_dispatches: Option<usize>,
    max_cost_tier: Option<CostTier>,
}

impl Spend {
    pub fn max_dispatches(&self) -> Option<usize> {
        self.max_dispatches
    }

    pub fn max_cost_tier(&self) -> Option<CostTier> {
        self.max_cost_tier
    }
}

/// One manual override. Target existence is plan-bound; this type carries only
/// the validated document-local declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Override {
    scope: OverrideScope,
    target: String,
    pin_primary: Option<String>,
    disable: Vec<String>,
    reason: String,
    actor: String,
}

impl Override {
    pub fn scope(&self) -> OverrideScope {
        self.scope
    }

    pub fn target(&self) -> &str {
        &self.target
    }

    pub fn pin_primary(&self) -> Option<&str> {
        self.pin_primary.as_deref()
    }

    pub fn disable(&self) -> &[String] {
        &self.disable
    }

    pub fn reason(&self) -> &str {
        &self.reason
    }

    pub fn actor(&self) -> &str {
        &self.actor
    }
}

/// A parsed and document-locally validated preset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preset {
    preset_version: u64,
    preset_id: String,
    description: Option<String>,
    selection_mode: SelectionMode,
    unknown_capability_policy: UnknownCapabilityPolicy,
    freshness: Freshness,
    models: Vec<Model>,
    routes: Vec<Route>,
    fallback: Fallback,
    spend: Spend,
    conductor: Option<String>,
    overrides: Vec<Override>,
}

impl Preset {
    /// Parses one preset from raw UTF-8 JSON.
    ///
    /// The raw input is bounded before decoding. Unknown fields are refused at
    /// every object level, and duplicate fields fail during decoding.
    pub fn parse(source: &str) -> Result<Self, PresetError> {
        if source.len() > MAX_PRESET_BYTES {
            return Err(PresetError::invalid(format!(
                "preset input exceeds {MAX_PRESET_BYTES} UTF-8 bytes"
            )));
        }
        let Object(wire) = serde_json::from_str::<Object<WirePreset>>(source)
            .map_err(|error| PresetError::invalid(format!("invalid preset JSON: {error}")))?;

        if wire.preset_version != PRESET_VERSION {
            return Err(PresetError::unsupported_version(wire.preset_version));
        }
        validate_id("preset_id", &wire.preset_id)?;
        if let Some(description) = &wire.description
            && description.len() > MAX_DESCRIPTION_BYTES
        {
            return Err(invalid(
                "description",
                format!("expected at most {MAX_DESCRIPTION_BYTES} UTF-8 bytes"),
            ));
        }
        if wire.selection_mode == SelectionMode::Adaptive {
            return Err(PresetError::incompatible_edition(
                "selection_mode \"adaptive\" is not available in Community",
            ));
        }
        validate_positive(
            "freshness.capability_ttl_s",
            wire.freshness.capability_ttl_s,
        )?;
        validate_positive(
            "freshness.availability_ttl_s",
            wire.freshness.availability_ttl_s,
        )?;

        let models = parse_models(wire.models)?;
        let fallback = parse_fallback(wire.fallback)?;
        if wire.selection_mode == SelectionMode::Locked
            && fallback.on_route_failure != RouteFailure::Halt
        {
            return Err(invalid(
                "fallback.on_route_failure",
                "locked mode requires \"halt\"",
            ));
        }
        let spend = parse_spend(wire.spend)?;
        let routes = parse_routes(wire.routes, &models, wire.selection_mode)?;
        validate_route_precedence(&routes)?;

        let by_id = model_index(&models);
        let conductor = match wire.conductor {
            Some(id) => {
                require_model(&by_id, "conductor", &id)?;
                Some(id)
            }
            None => None,
        };
        let overrides = parse_overrides(wire.overrides, &by_id)?;

        Ok(Self {
            preset_version: wire.preset_version,
            preset_id: wire.preset_id,
            description: wire.description,
            selection_mode: wire.selection_mode,
            unknown_capability_policy: wire.unknown_capability_policy,
            freshness: wire.freshness,
            models,
            routes,
            fallback,
            spend,
            conductor,
            overrides,
        })
    }

    pub fn preset_version(&self) -> u64 {
        self.preset_version
    }

    pub fn preset_id(&self) -> &str {
        &self.preset_id
    }

    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    pub fn selection_mode(&self) -> SelectionMode {
        self.selection_mode
    }

    pub fn unknown_capability_policy(&self) -> UnknownCapabilityPolicy {
        self.unknown_capability_policy
    }

    pub fn freshness(&self) -> &Freshness {
        &self.freshness
    }

    pub fn models(&self) -> &[Model] {
        &self.models
    }

    pub fn model(&self, id: &str) -> Option<&Model> {
        self.models.iter().find(|model| model.id == id)
    }

    pub fn routes(&self) -> &[Route] {
        &self.routes
    }

    pub fn route(&self, route_id: &str) -> Option<&Route> {
        self.routes.iter().find(|route| route.route_id == route_id)
    }

    pub fn fallback(&self) -> &Fallback {
        &self.fallback
    }

    pub fn spend(&self) -> &Spend {
        &self.spend
    }

    pub fn conductor(&self) -> Option<&str> {
        self.conductor.as_deref()
    }

    pub fn overrides(&self) -> &[Override] {
        &self.overrides
    }
}

/// Stable refusal from preset parsing or document-local validation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetError {
    code: &'static str,
    message: String,
}

impl PresetError {
    fn invalid(message: impl Into<String>) -> Self {
        Self {
            code: CODE_INVALID,
            message: message.into(),
        }
    }

    fn unsupported_version(version: u64) -> Self {
        Self {
            code: CODE_UNSUPPORTED_VERSION,
            message: format!("unsupported preset_version: {version}"),
        }
    }

    fn incompatible_edition(message: impl Into<String>) -> Self {
        Self {
            code: CODE_INCOMPATIBLE_EDITION,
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

impl fmt::Display for PresetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for PresetError {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WirePreset {
    preset_version: u64,
    preset_id: String,
    #[serde(default)]
    description: Option<String>,
    selection_mode: SelectionMode,
    #[serde(default)]
    unknown_capability_policy: UnknownCapabilityPolicy,
    #[serde(default)]
    freshness: Freshness,
    models: Vec<Object<WireModel>>,
    routes: Vec<Object<WireRoute>>,
    fallback: Object<WireFallback>,
    spend: Object<WireSpend>,
    #[serde(default)]
    conductor: Option<String>,
    #[serde(default)]
    overrides: Vec<Object<WireOverride>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireModel {
    id: String,
    provider: String,
    model: String,
    cost_tier: CostTier,
    #[serde(default)]
    family: Option<Object<WireFamily>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireFamily {
    value: String,
    source: FamilySource,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireRoute {
    route_id: String,
    #[serde(default)]
    role: Option<Role>,
    #[serde(default)]
    class: Option<String>,
    #[serde(default)]
    complexity: Option<Vec<String>>,
    primary: String,
    #[serde(default)]
    fallbacks: Vec<String>,
    #[serde(default)]
    escalation: Option<String>,
    #[serde(default)]
    requires: Vec<Requirement>,
    #[serde(default)]
    min_context_tokens: Option<u64>,
    #[serde(default)]
    min_max_output_tokens: Option<u64>,
    #[serde(default)]
    independence: IndependenceMode,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireFallback {
    on_route_failure: RouteFailure,
    on_attempt_failure: AttemptFailure,
    max_fallbacks: usize,
    max_escalations: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireSpend {
    #[serde(default)]
    max_dispatches: Option<usize>,
    #[serde(default)]
    max_cost_tier: Option<CostTier>,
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

fn parse_models(wire: Vec<Object<WireModel>>) -> Result<Vec<Model>, PresetError> {
    if wire.len() > MAX_MODELS {
        return Err(invalid(
            "models",
            format!("expected at most {MAX_MODELS} entries"),
        ));
    }
    let mut models = Vec::with_capacity(wire.len());
    let mut ids = HashSet::new();
    for (index, Object(model)) in wire.into_iter().enumerate() {
        let path = format!("models[{index}]");
        validate_id(&format!("{path}.id"), &model.id)?;
        if !ids.insert(model.id.clone()) {
            return Err(invalid(
                &format!("{path}.id"),
                format!("duplicate model id {:?}", model.id),
            ));
        }
        validate_token(&format!("{path}.provider"), &model.provider, MAX_REF_BYTES)?;
        validate_token(&format!("{path}.model"), &model.model, MAX_REF_BYTES)?;
        let family = match model.family {
            Some(Object(family)) => {
                validate_token(
                    &format!("{path}.family.value"),
                    &family.value,
                    MAX_REF_BYTES,
                )?;
                Some(Family {
                    value: family.value,
                    source: family.source,
                })
            }
            None => None,
        };
        models.push(Model {
            id: model.id,
            provider: model.provider,
            model: model.model,
            cost_tier: model.cost_tier,
            family,
        });
    }
    Ok(models)
}

fn parse_fallback(Object(wire): Object<WireFallback>) -> Result<Fallback, PresetError> {
    if wire.max_fallbacks > MAX_ROUTE_FALLBACKS {
        return Err(invalid(
            "fallback.max_fallbacks",
            format!("expected at most {MAX_ROUTE_FALLBACKS}"),
        ));
    }
    if wire.max_escalations > 1 {
        return Err(invalid("fallback.max_escalations", "expected at most 1"));
    }
    Ok(Fallback {
        on_route_failure: wire.on_route_failure,
        on_attempt_failure: wire.on_attempt_failure,
        max_fallbacks: wire.max_fallbacks,
        max_escalations: wire.max_escalations,
    })
}

fn parse_spend(Object(wire): Object<WireSpend>) -> Result<Spend, PresetError> {
    if let Some(max_dispatches) = wire.max_dispatches {
        validate_positive("spend.max_dispatches", max_dispatches as u64)?;
    }
    Ok(Spend {
        max_dispatches: wire.max_dispatches,
        max_cost_tier: wire.max_cost_tier,
    })
}

fn parse_routes(
    wire: Vec<Object<WireRoute>>,
    models: &[Model],
    selection_mode: SelectionMode,
) -> Result<Vec<Route>, PresetError> {
    if wire.len() > MAX_ROUTES {
        return Err(invalid(
            "routes",
            format!("expected at most {MAX_ROUTES} entries"),
        ));
    }
    let by_id = model_index(models);
    let mut routes = Vec::with_capacity(wire.len());
    let mut ids = HashSet::new();
    for (index, Object(wire)) in wire.into_iter().enumerate() {
        let path = format!("routes[{index}]");
        validate_id(&format!("{path}.route_id"), &wire.route_id)?;
        if !ids.insert(wire.route_id.clone()) {
            return Err(invalid(
                &format!("{path}.route_id"),
                format!("duplicate route id {:?}", wire.route_id),
            ));
        }
        routes.push(parse_route(&path, wire, &by_id, selection_mode)?);
    }
    Ok(routes)
}

fn parse_route(
    path: &str,
    wire: WireRoute,
    by_id: &HashMap<&str, &Model>,
    selection_mode: SelectionMode,
) -> Result<Route, PresetError> {
    let class = match wire.class.as_deref() {
        Some(class) => Some(parse_class(class).ok_or_else(|| {
            invalid(
                &format!("{path}.class"),
                format!("unknown task class {class:?}"),
            )
        })?),
        None => None,
    };
    match (wire.role, class) {
        (None, None) => {
            return Err(invalid(
                path,
                "a route must name at least one of role and class",
            ));
        }
        (Some(role), Some(class)) if TaskClass::from(role) != class => {
            return Err(invalid(
                path,
                format!(
                    "role {:?} conflicts with class {:?}",
                    role_name(role),
                    class.as_str()
                ),
            ));
        }
        _ => {}
    }

    let complexity = match wire.complexity {
        Some(tiers) => {
            if tiers.is_empty() || tiers.len() > 3 {
                return Err(invalid(
                    &format!("{path}.complexity"),
                    "expected 1..=3 tiers when present",
                ));
            }
            let mut parsed = Vec::with_capacity(tiers.len());
            for tier in tiers {
                let tier = parse_tier(&tier).ok_or_else(|| {
                    invalid(
                        &format!("{path}.complexity"),
                        format!("unknown complexity tier {tier:?}"),
                    )
                })?;
                if parsed.contains(&tier) {
                    return Err(invalid(
                        &format!("{path}.complexity"),
                        format!("duplicate complexity tier {:?}", tier.as_str()),
                    ));
                }
                parsed.push(tier);
            }
            Some(parsed)
        }
        None => None,
    };

    if wire.fallbacks.len() > MAX_ROUTE_FALLBACKS {
        return Err(invalid(
            &format!("{path}.fallbacks"),
            format!("expected at most {MAX_ROUTE_FALLBACKS} entries"),
        ));
    }
    if selection_mode == SelectionMode::Locked
        && (!wire.fallbacks.is_empty() || wire.escalation.is_some())
    {
        return Err(invalid(
            path,
            "locked mode forbids fallbacks and escalation",
        ));
    }

    let mut requires = Vec::with_capacity(wire.requires.len());
    for requirement in wire.requires {
        if requires.contains(&requirement) {
            return Err(invalid(
                &format!("{path}.requires"),
                format!("duplicate requirement {:?}", requirement.as_str()),
            ));
        }
        requires.push(requirement);
    }
    if let Some(minimum) = wire.min_context_tokens {
        validate_positive(&format!("{path}.min_context_tokens"), minimum)?;
    }
    if let Some(minimum) = wire.min_max_output_tokens {
        validate_positive(&format!("{path}.min_max_output_tokens"), minimum)?;
    }

    let mut seen_ids = HashSet::new();
    let mut seen_refs = HashSet::new();
    let mut chain_models = Vec::new();
    chain_models.push(resolve_chain(
        path,
        "primary",
        &wire.primary,
        by_id,
        &mut seen_ids,
        &mut seen_refs,
    )?);
    for (index, fallback) in wire.fallbacks.iter().enumerate() {
        chain_models.push(resolve_chain(
            path,
            &format!("fallbacks[{index}]"),
            fallback,
            by_id,
            &mut seen_ids,
            &mut seen_refs,
        )?);
    }
    if let Some(escalation) = wire.escalation.as_deref() {
        chain_models.push(resolve_chain(
            path,
            "escalation",
            escalation,
            by_id,
            &mut seen_ids,
            &mut seen_refs,
        )?);
    }

    if wire.independence == IndependenceMode::DistinctFamily {
        for model in chain_models {
            if model.family.is_none() {
                return Err(invalid(
                    &format!("{path}.independence"),
                    format!(
                        "distinct_family requires a declared family for chain model {:?}",
                        model.id
                    ),
                ));
            }
        }
    }

    Ok(Route {
        route_id: wire.route_id,
        role: wire.role,
        class,
        complexity,
        primary: wire.primary,
        fallbacks: wire.fallbacks,
        escalation: wire.escalation,
        requires,
        min_context_tokens: wire.min_context_tokens,
        min_max_output_tokens: wire.min_max_output_tokens,
        independence: wire.independence,
    })
}

fn resolve_chain<'a>(
    path: &str,
    intent: &str,
    id: &str,
    by_id: &HashMap<&'a str, &'a Model>,
    seen_ids: &mut HashSet<String>,
    seen_refs: &mut HashSet<(String, String)>,
) -> Result<&'a Model, PresetError> {
    if !seen_ids.insert(id.to_string()) {
        return Err(invalid(
            &format!("{path}.{intent}"),
            format!("duplicate chain model {id:?}"),
        ));
    }
    let model = by_id.get(id).copied().ok_or_else(|| {
        invalid(
            &format!("{path}.{intent}"),
            format!("unresolved model ref {id:?}"),
        )
    })?;
    if !seen_refs.insert((model.provider.clone(), model.model.clone())) {
        return Err(invalid(
            &format!("{path}.{intent}"),
            "chain refs must resolve to distinct provider/model pairs",
        ));
    }
    Ok(model)
}

fn validate_route_precedence(routes: &[Route]) -> Result<(), PresetError> {
    for (index, route) in routes.iter().enumerate() {
        for other in &routes[index + 1..] {
            let overlaps = match (route.class, other.class) {
                (Some(left), Some(right)) => {
                    left == right && complexity_overlaps(&route.complexity, &other.complexity)
                }
                (None, None) => {
                    route.role == other.role
                        && complexity_overlaps(&route.complexity, &other.complexity)
                }
                _ => false,
            };
            if overlaps {
                return Err(invalid(
                    "routes",
                    format!(
                        "routes {:?} and {:?} share a precedence and overlap in complexity",
                        route.route_id, other.route_id
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn complexity_overlaps(
    left: &Option<Vec<ComplexityTier>>,
    right: &Option<Vec<ComplexityTier>>,
) -> bool {
    match (left, right) {
        // Both untiered is one precedence level, so the pair duplicates.
        (None, None) => true,
        (Some(left), Some(right)) => left.iter().any(|tier| right.contains(tier)),
        // A tiered and an untiered route are different §3.3 step 4 levels.
        _ => false,
    }
}

fn parse_overrides(
    wire: Vec<Object<WireOverride>>,
    by_id: &HashMap<&str, &Model>,
) -> Result<Vec<Override>, PresetError> {
    if wire.len() > MAX_OVERRIDES {
        return Err(invalid(
            "overrides",
            format!("expected at most {MAX_OVERRIDES} entries"),
        ));
    }
    let mut overrides = Vec::with_capacity(wire.len());
    let mut targets = HashSet::new();
    for (index, Object(wire)) in wire.into_iter().enumerate() {
        let path = format!("overrides[{index}]");
        match wire.scope {
            OverrideScope::Task => {
                if !valid_task_id(&wire.target) {
                    return Err(invalid(
                        &format!("{path}.target"),
                        format!("invalid task id {:?}", wire.target),
                    ));
                }
            }
            OverrideScope::Class => {
                if parse_class(&wire.target).is_none() {
                    return Err(invalid(
                        &format!("{path}.target"),
                        format!("unknown task class {:?}", wire.target),
                    ));
                }
            }
            OverrideScope::Role => {
                if parse_role(&wire.target).is_none() {
                    return Err(invalid(
                        &format!("{path}.target"),
                        format!("unknown role {:?}", wire.target),
                    ));
                }
            }
        }
        if !targets.insert((wire.scope, wire.target.clone())) {
            return Err(invalid(
                &format!("{path}.target"),
                format!(
                    "duplicate {:?} override for {:?}",
                    wire.scope.as_str(),
                    wire.target
                ),
            ));
        }

        if wire.reason.trim().is_empty() {
            return Err(invalid(&format!("{path}.reason"), "must not be blank"));
        }
        if wire.reason.len() > MAX_OVERRIDE_REASON_BYTES {
            return Err(invalid(
                &format!("{path}.reason"),
                format!("expected at most {MAX_OVERRIDE_REASON_BYTES} UTF-8 bytes"),
            ));
        }
        if wire.actor.trim().is_empty() {
            return Err(invalid(&format!("{path}.actor"), "must not be blank"));
        }
        if wire.actor.len() > MAX_OVERRIDE_ACTOR_BYTES {
            return Err(invalid(
                &format!("{path}.actor"),
                format!("expected at most {MAX_OVERRIDE_ACTOR_BYTES} UTF-8 bytes"),
            ));
        }

        let pin_primary = match wire.pin_primary {
            Some(id) => {
                require_model(by_id, &format!("{path}.pin_primary"), &id)?;
                Some(id)
            }
            None => None,
        };

        let mut disable = Vec::with_capacity(wire.disable.len());
        let mut disabled = HashSet::new();
        for (position, id) in wire.disable.into_iter().enumerate() {
            require_model(by_id, &format!("{path}.disable[{position}]"), &id)?;
            if !disabled.insert(id.clone()) {
                return Err(invalid(
                    &format!("{path}.disable[{position}]"),
                    format!("duplicate model {id:?}"),
                ));
            }
            disable.push(id);
        }
        if let Some(pin) = &pin_primary
            && disabled.contains(pin)
        {
            return Err(invalid(
                &format!("{path}.disable"),
                format!("override cannot both pin and disable model {pin:?}"),
            ));
        }

        overrides.push(Override {
            scope: wire.scope,
            target: wire.target,
            pin_primary,
            disable,
            reason: wire.reason,
            actor: wire.actor,
        });
    }
    Ok(overrides)
}

fn model_index(models: &[Model]) -> HashMap<&str, &Model> {
    models
        .iter()
        .map(|model| (model.id.as_str(), model))
        .collect()
}

fn require_model<'a>(
    by_id: &HashMap<&str, &'a Model>,
    path: &str,
    id: &str,
) -> Result<&'a Model, PresetError> {
    by_id
        .get(id)
        .copied()
        .ok_or_else(|| invalid(path, format!("unresolved model ref {id:?}")))
}

fn validate_id(path: &str, value: &str) -> Result<(), PresetError> {
    let bytes = value.as_bytes();
    if !(1..=MAX_ID_BYTES).contains(&bytes.len())
        || !bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err(invalid(
            path,
            format!("expected 1..={MAX_ID_BYTES} ASCII bytes matching [A-Za-z0-9._-]"),
        ));
    }
    Ok(())
}

fn validate_token(path: &str, value: &str, max: usize) -> Result<(), PresetError> {
    let bytes = value.as_bytes();
    if bytes.is_empty() || bytes.len() > max {
        return Err(invalid(path, format!("expected 1..={max} UTF-8 bytes")));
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

fn validate_positive(path: &str, value: u64) -> Result<(), PresetError> {
    if value == 0 {
        return Err(invalid(path, "expected a positive integer"));
    }
    Ok(())
}

fn valid_task_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_ID_BYTES || !bytes[0].is_ascii_alphanumeric() {
        return false;
    }
    bytes
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn parse_class(value: &str) -> Option<TaskClass> {
    match value {
        "research" => Some(TaskClass::Research),
        "design" => Some(TaskClass::Design),
        "architecture" => Some(TaskClass::Architecture),
        "implementation" => Some(TaskClass::Implementation),
        "rendered_review" => Some(TaskClass::RenderedReview),
        "technical_review" => Some(TaskClass::TechnicalReview),
        _ => None,
    }
}

fn parse_tier(value: &str) -> Option<ComplexityTier> {
    match value {
        "low" => Some(ComplexityTier::Low),
        "moderate" => Some(ComplexityTier::Moderate),
        "high" => Some(ComplexityTier::High),
        _ => None,
    }
}

fn parse_role(value: &str) -> Option<Role> {
    match value {
        "SCOUT" => Some(Role::Scout),
        "VISIONARY" => Some(Role::Visionary),
        "ARCHITECT" => Some(Role::Architect),
        "FORGE" => Some(Role::Forge),
        "ORACLE" => Some(Role::Oracle),
        "SENTINEL" => Some(Role::Sentinel),
        _ => None,
    }
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::Scout => "SCOUT",
        Role::Visionary => "VISIONARY",
        Role::Architect => "ARCHITECT",
        Role::Forge => "FORGE",
        Role::Oracle => "ORACLE",
        Role::Sentinel => "SENTINEL",
    }
}

fn invalid(path: &str, message: impl fmt::Display) -> PresetError {
    PresetError::invalid(format!("{path}: {message}"))
}

// Serde structs also accept positional sequences; every preset object must be a
// JSON object, matching the plan wire contract.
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
