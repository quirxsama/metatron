//! Manual route resolution for the Community preset compiler.
//!
//! Implements `docs/design/routing-mir.md` §3.3 steps 4–5 and §3.7: select one
//! base route per validated plan task by the documented precedence, then apply
//! the highest-precedence matching operator override to that chain.
//!
//! This is a compiler slice, not a policy. It emits typed [`RouteDraft`] values
//! and never claims to be a compiled, activated or dispatchable artifact. The
//! following §3.3 work is deliberately absent and owned by later slices:
//! capability-snapshot evaluation (step 6), final chain-shape/independence
//! validation against author closures (steps 7–8), spend ceilings (step 9),
//! `valid_until` (step 10) and all digests/canonical bytes (step 11). A draft's
//! model identifiers are therefore unresolved with respect to eligibility.
//!
//! # Resolution contract
//!
//! Base route precedence is the four-level ladder from §3.3 step 4:
//!
//! 1. class + complexity,
//! 2. role + complexity,
//! 3. class only (no `complexity`),
//! 4. role only (no `complexity`).
//!
//! A route that names both role and class is class-scoped, matching the preset
//! parser's reading of §2.2. Role levels therefore consider only routes without
//! a class. No match refuses with [`CODE_ROUTE_UNCOVERED`]; more than one match
//! at the same level refuses with [`CODE_ROUTE_AMBIGUOUS`]. The parser already
//! refuses overlapping same-group precedence, so the ambiguous branch is
//! defensive for a future parser relaxation and is not reachable through
//! [`Preset::parse`] today.
//!
//! # Override interpretation (§3.7)
//!
//! §3.7 states the order and the effects but not every consequence. This slice
//! makes the following explicit, minimal choices:
//!
//! 1. Only one override applies to a task: the highest-precedence match of
//!    task > class > role. §3.7 refuses only same-level, same-target conflicts,
//!    which implies different-level overrides shadow rather than combine.
//!    Matching is against the task's derived class and role, not the base
//!    route's scope.
//! 2. `disable` is applied first. It removes a model from the primary, the
//!    fallback list and the escalation slot.
//! 3. `pin_primary` is applied after `disable`, so a pin may re-establish the
//!    primary that the same override disabled elsewhere. The parser already
//!    refuses one override that both pins and disables the same model.
//! 4. A pin replaces the primary in place. To keep chain refs distinct, the
//!    pinned model is removed from the fallbacks and the escalation slot. The
//!    displaced primary leaves the chain: §3.7 forbids introducing a model and
//!    does not authorize demoting the previous primary into the fallback list,
//!    so no fallback entry is invented.
//! 5. "Disabling the last eligible primary/fallback" is enforced as: the chain
//!    must still have a primary after the override. Fallbacks may all be
//!    removed, because a preset route with no fallback is already legal.
//!    Capability eligibility is not evaluated here, so "eligible" currently
//!    means declared by the preset and not disabled.
//! 6. Every task-scope override target is checked against the plan before any
//!    task is resolved, so an unknown target is reported even when another task
//!    would otherwise fail first, and even when the target's own task would be
//!    shadowed by a higher-precedence override. Class and role targets are
//!    closed-vocabulary values already validated by the parser; they need not
//!    match any task.
//!
//! Pin satisfaction of capabilities, cost tier and independence is a later
//! slice (§3.3 steps 6, 8 and 9): this resolver records the pinned primary and
//! leaves the eligibility decision to the capability and spend passes.
//!
//! # Tiered and untiered siblings
//!
//! The four-level ladder permits a class+complexity route and a class-only
//! route for the same class to coexist, with the tiered route winning only when
//! its tier matches and the untiered route covering the remaining tiers.
//! `preset::validate_route_precedence` treats an absent `complexity` as a
//! distinct precedence level rather than as overlapping every tier, so the
//! parser accepts that pair and refuses only two routes at the same level.

use std::collections::HashSet;
use std::fmt;

use crate::plan::{Plan, Role, Task, ValidatedPlan};
use crate::routing::preset::{
    IndependenceMode, Override, OverrideScope, Preset, Requirement, Route,
};
use crate::routing::{Complexity, ComplexityTier, TaskClass, classify};

/// No route matched the task's class, role and derived complexity.
pub const CODE_ROUTE_UNCOVERED: &str = "route_uncovered";
/// Two routes matched at the same precedence level (§3.3 step 4).
pub const CODE_ROUTE_AMBIGUOUS: &str = "route_ambiguous";
/// The preset is invalid for this plan, including an unknown task override.
pub const CODE_PRESET_INVALID: &str = "routing.preset.invalid";

/// Capability requirements copied from the matched route.
///
/// The values are recorded for the later capability pass and audit; they are
/// not evaluated here. [`DraftRequirements::default`] means the route declares
/// no requirement.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DraftRequirements {
    requires: Vec<Requirement>,
    min_context_tokens: Option<u64>,
    min_max_output_tokens: Option<u64>,
}

impl DraftRequirements {
    pub fn requires(&self) -> &[Requirement] {
        &self.requires
    }

    pub fn min_context_tokens(&self) -> Option<u64> {
        self.min_context_tokens
    }

    pub fn min_max_output_tokens(&self) -> Option<u64> {
        self.min_max_output_tokens
    }
}

/// One task's resolved chain before capability, independence and spend checks.
///
/// Model entries are preset model identifiers, not host refs. A draft is input
/// to the remaining compiler steps; it is not a decision record and carries no
/// policy digest or activation claim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteDraft {
    task: String,
    role: Role,
    class: TaskClass,
    complexity: Complexity,
    route_id: String,
    requirements: DraftRequirements,
    primary: String,
    fallbacks: Vec<String>,
    escalation: Option<String>,
    independence: IndependenceMode,
    override_scope: Option<OverrideScope>,
    override_target: Option<String>,
}

impl RouteDraft {
    pub fn task(&self) -> &str {
        &self.task
    }

    pub fn role(&self) -> Role {
        self.role
    }

    pub fn class(&self) -> TaskClass {
        self.class
    }

    pub fn complexity(&self) -> &Complexity {
        &self.complexity
    }

    pub fn route_id(&self) -> &str {
        &self.route_id
    }

    pub fn requirements(&self) -> &DraftRequirements {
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

    pub fn independence(&self) -> IndependenceMode {
        self.independence
    }

    /// The override that shaped this chain, if any.
    pub fn override_scope(&self) -> Option<OverrideScope> {
        self.override_scope
    }

    /// Target of [`Self::override_scope`], if any.
    pub fn override_target(&self) -> Option<&str> {
        self.override_target.as_deref()
    }

    /// Deterministic reason string for the later decision record.
    ///
    /// `route:<route_id>` when the base chain is used unchanged and
    /// `override:<scope>:<target>+route:<route_id>` when an override applied.
    /// Both identifiers are parser-bounded, so the result is bounded.
    pub fn reason(&self) -> String {
        match (self.override_scope, self.override_target.as_deref()) {
            (Some(scope), Some(target)) => {
                format!(
                    "override:{}:{target}+route:{}",
                    scope.as_str(),
                    self.route_id
                )
            }
            _ => format!("route:{}", self.route_id),
        }
    }
}

/// Stable, task-attributed refusal from route resolution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolveError {
    code: &'static str,
    task: Option<String>,
    message: String,
}

impl ResolveError {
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
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ResolveError {}

/// Resolves one draft chain per task of a validated plan.
///
/// Pure and deterministic: no I/O, clock, network or model call. Tasks are
/// returned in plan order and identical inputs produce equal drafts. A refusal
/// is all-or-nothing; no partial draft list is returned.
pub fn resolve_routes(
    plan: &ValidatedPlan,
    preset: &Preset,
) -> Result<Vec<RouteDraft>, ResolveError> {
    let wire = plan.plan();
    validate_task_override_targets(wire, preset)?;

    let mut drafts = Vec::with_capacity(wire.tasks.len());
    for task in &wire.tasks {
        let profile = classify(task, wire.risk);
        let route = select_route(task, profile.class(), profile.complexity().tier(), preset)?;
        let applied = select_override(task, profile.class(), preset);
        let (primary, fallbacks, escalation) = apply_override(route, task, applied)?;

        drafts.push(RouteDraft {
            task: task.id.clone(),
            role: task.role,
            class: profile.class(),
            complexity: profile.complexity().clone(),
            route_id: route.route_id().to_string(),
            requirements: DraftRequirements {
                requires: route.requires().to_vec(),
                min_context_tokens: route.min_context_tokens(),
                min_max_output_tokens: route.min_max_output_tokens(),
            },
            primary,
            fallbacks,
            escalation,
            independence: route.independence(),
            override_scope: applied.map(Override::scope),
            override_target: applied.map(|override_| override_.target().to_string()),
        });
    }
    Ok(drafts)
}

/// Validates every task-scope override target against the plan before any task
/// resolution, so an unknown target cannot be masked by another refusal.
fn validate_task_override_targets(plan: &Plan, preset: &Preset) -> Result<(), ResolveError> {
    for override_ in preset.overrides() {
        if override_.scope() != OverrideScope::Task {
            continue;
        }
        if !plan.tasks.iter().any(|task| task.id == override_.target()) {
            return Err(ResolveError {
                code: CODE_PRESET_INVALID,
                task: Some(override_.target().to_string()),
                message: format!(
                    "override task target {:?} is not in the plan",
                    override_.target()
                ),
            });
        }
    }
    Ok(())
}

fn select_route<'a>(
    task: &Task,
    class: TaskClass,
    tier: ComplexityTier,
    preset: &'a Preset,
) -> Result<&'a Route, ResolveError> {
    let routes = preset.routes();
    let levels: [(&str, Vec<&Route>); 4] = [
        (
            "class+complexity",
            routes
                .iter()
                .filter(|route| matches_class_complexity(route, class, tier))
                .collect(),
        ),
        (
            "role+complexity",
            routes
                .iter()
                .filter(|route| matches_role_complexity(route, task.role, tier))
                .collect(),
        ),
        (
            "class",
            routes
                .iter()
                .filter(|route| matches_class_only(route, class))
                .collect(),
        ),
        (
            "role",
            routes
                .iter()
                .filter(|route| matches_role_only(route, task.role))
                .collect(),
        ),
    ];

    for (level, candidates) in levels {
        match candidates.as_slice() {
            [] => {}
            [route] => return Ok(route),
            _ => {
                return Err(ResolveError {
                    code: CODE_ROUTE_AMBIGUOUS,
                    task: Some(task.id.clone()),
                    message: format!(
                        "task {:?} matches {} routes at precedence {level}: {}",
                        task.id,
                        candidates.len(),
                        summarize(&candidates)
                    ),
                });
            }
        }
    }

    Err(ResolveError {
        code: CODE_ROUTE_UNCOVERED,
        task: Some(task.id.clone()),
        message: format!(
            "task {:?} ({}, {:?}) has no matching route",
            task.id,
            class.as_str(),
            tier.as_str()
        ),
    })
}

/// A route that names a class is class-scoped even when it also names the
/// matching role, mirroring the preset parser's §2.2 reading.
fn matches_class_complexity(route: &Route, class: TaskClass, tier: ComplexityTier) -> bool {
    route.class() == Some(class)
        && route
            .complexity()
            .is_some_and(|tiers| tiers.contains(&tier))
}

fn matches_role_complexity(route: &Route, role: Role, tier: ComplexityTier) -> bool {
    route.class().is_none()
        && route.role() == Some(role)
        && route
            .complexity()
            .is_some_and(|tiers| tiers.contains(&tier))
}

fn matches_class_only(route: &Route, class: TaskClass) -> bool {
    route.class() == Some(class) && route.complexity().is_none()
}

fn matches_role_only(route: &Route, role: Role) -> bool {
    route.class().is_none() && route.role() == Some(role) && route.complexity().is_none()
}

fn summarize(candidates: &[&Route]) -> String {
    let ids: Vec<&str> = candidates
        .iter()
        .take(4)
        .map(|route| route.route_id())
        .collect();
    let truncated = candidates.len() > ids.len();
    let mut text = ids.join(", ");
    if truncated {
        text.push_str(", ...");
    }
    text
}

/// Returns the single highest-precedence override matching the task's derived
/// class and role. §3.7 refuses same-level duplicates at parse time, so the
/// first match at a level is the only match at that level.
fn select_override<'a>(task: &Task, class: TaskClass, preset: &'a Preset) -> Option<&'a Override> {
    let overrides = preset.overrides();
    overrides
        .iter()
        .find(|override_| override_.scope() == OverrideScope::Task && override_.target() == task.id)
        .or_else(|| {
            overrides.iter().find(|override_| {
                override_.scope() == OverrideScope::Class && override_.target() == class.as_str()
            })
        })
        .or_else(|| {
            overrides.iter().find(|override_| {
                override_.scope() == OverrideScope::Role
                    && override_.target() == role_wire(task.role)
            })
        })
}

/// Applies the winning override to the base chain. Returns owned identifiers so
/// the draft is independent of the preset borrow.
fn apply_override(
    route: &Route,
    task: &Task,
    applied: Option<&Override>,
) -> Result<(String, Vec<String>, Option<String>), ResolveError> {
    let mut primary = Some(route.primary().to_string());
    let mut fallbacks: Vec<String> = route.fallbacks().to_vec();
    let mut escalation = route.escalation().map(str::to_string);

    if let Some(override_) = applied {
        let disabled: HashSet<&str> = override_.disable().iter().map(String::as_str).collect();

        if primary.as_deref().is_some_and(|id| disabled.contains(id)) {
            primary = None;
        }
        fallbacks.retain(|id| !disabled.contains(id.as_str()));
        if escalation
            .as_deref()
            .is_some_and(|id| disabled.contains(id))
        {
            escalation = None;
        }

        if let Some(pin) = override_.pin_primary() {
            // Keep chain refs distinct: a pinned model already present as a
            // fallback or escalation is removed from that slot.
            fallbacks.retain(|id| id != pin);
            if escalation.as_deref() == Some(pin) {
                escalation = None;
            }
            primary = Some(pin.to_string());
        }
    }

    let Some(primary) = primary else {
        return Err(ResolveError {
            code: CODE_PRESET_INVALID,
            task: Some(task.id.clone()),
            message: match applied {
                Some(override_) => format!(
                    "override {}:{:?} removes the last primary for task {:?}",
                    override_.scope().as_str(),
                    override_.target(),
                    task.id
                ),
                None => format!("route chain for task {:?} has no primary", task.id),
            },
        });
    };

    Ok((primary, fallbacks, escalation))
}

/// Wire value of a plan role, used to match role-scope override targets.
/// `plan::Role` has no accessor for its uppercase wire form.
fn role_wire(role: Role) -> &'static str {
    match role {
        Role::Scout => "SCOUT",
        Role::Visionary => "VISIONARY",
        Role::Architect => "ARCHITECT",
        Role::Forge => "FORGE",
        Role::Oracle => "ORACLE",
        Role::Sentinel => "SENTINEL",
    }
}
