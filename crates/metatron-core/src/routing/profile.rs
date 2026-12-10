//! Hermes profiles (`docs/design/hermes-swarm.md` §2 and §3).
//!
//! A profile is a named bundle of values the policy already contains:
//! concurrency target, dispatch budget, selection mode, fallback caps,
//! reviewer independence and the review gate. Resolving one validates the
//! bundle against a [`ValidatedPlan`] and a [`Preset`]; it never adjusts either.
//! §2 invariant 1: a profile may only lower what the mode ceiling allows, and a
//! value above the ceiling is a compile refusal, not a clamp. §2 invariant 2:
//! "Fast is fewer round trips, never less evidence".
//!
//! The table of §3 is compile-time data here. [`ProfileSpec::of`] returns the
//! static spec; [`resolve`] validates it and returns the effective values a
//! conductor and the swarm admission policy read. [`resolve_spec`] is the same
//! resolution over a caller-supplied spec, because §3 calls the numbers
//! operator-tunable and a refusal must stay reachable when a knob is pushed
//! past a ceiling.
//!
//! # What this slice decides and what it does not
//!
//! It decides whether a profile may be compiled at all for one plan and preset.
//! It does not compile a policy, does not touch `POLICY_ORIGIN` (§2, §7 item 1),
//! does not choose models, and does not decide review *granularity* — §3.2's
//! "reviewer dispatch per integration point" and §3.3's "at least one reviewer
//! per critical path" are counts the conductor resolves, not class predicates.
//!
//! # Refusal codes
//!
//! One stable wire string per rule:
//!
//! - `routing.profile.parallel_ceiling` — `target_parallel` above the plan
//!   mode's parallel ceiling.
//! - `routing.profile.dispatch_ceiling` — `dispatch_budget` above the plan
//!   mode's dispatch ceiling.
//! - `routing.profile.dispatch_plan` — `dispatch_budget` above the plan's own
//!   `max_dispatches`.
//! - `routing.profile.fallback_widened` — `max_fallbacks` or `max_escalations`
//!   above the cap the preset declares; a profile may only lower it.
//! - `routing.profile.selection_mode` — the preset's selection mode is not
//!   permitted by the profile (§3.1: Lightning Fast is `preferred` only).
//! - `routing.profile.independence_weaker` — the preset declares a weaker
//!   independence than the plan's risk requires of the profile.
//! - `routing.profile.review_gate` — a task the profile must have reviewed
//!   declares no checks. §2 invariant 2: a profile that would drop a mandatory
//!   review is invalid, not fast.
//!
//! [`HermesProfile::from_str`] additionally returns `routing.profile.unknown`
//! for an unrecognized name. That is a parse error, not a compile refusal.
//!
//! # Interpretation notes
//!
//! The design states the rules but not every consequence. These choices are
//! explicit and conservative:
//!
//! 1. The §3 numbers are used verbatim: Lightning Fast `(2, 6, 1, 1)`, Turbo
//!    `(6, 24, 2, 1)`, Extreme `(10, 40, 3, 1)` as
//!    `(target_parallel, dispatch_budget, max_fallbacks, max_escalations)`.
//! 2. [`ProfileSpec::mode`] records the profile's intended mode (§3.1 Standard,
//!    §3.2/§3.3 Orchestra) for readers and future activation work. Resolution
//!    validates against the *plan's* actual ceilings, because the §2 field table
//!    makes `mode` the hard ceiling and a stronger mode is not a refusal: a
//!    profile may only lower, and lowering is what the numbers are checked for.
//! 3. Independence is declared per route in a preset, never once for the whole
//!    document. "The preset's independence" is therefore read as the weakest
//!    declaration among its routes: any route below the requirement refuses.
//!    With no routes there is no declaration to weaken, so nothing is refused.
//! 4. Lightning Fast requires at least `distinct_model` above Low risk: §3.1
//!    permits `identity_only` only when plan risk is Low, so Medium and above
//!    need the next step up. An absent risk is treated like Low, matching the
//!    classifier's own treatment of absence (`routing.rs` docs) and §3.1's
//!    "plan risk is Low" reading of "not declared as risk".
//! 5. `Preset::parse` refuses `selection_mode: "adaptive"` in Community before a
//!    `Preset` value exists, so the adaptive branch of the selection rule is
//!    unreachable through [`resolve`] in this edition. The rule lives on
//!    [`ProfileSpec::permits_selection`] so it stays reachable for a Pro preset
//!    source and is directly testable.
//! 6. `ValidatedPlan` refuses a task with an empty `checks` list, so the review
//!    gate refusal is likewise unreachable through [`resolve`]. The rule lives
//!    on [`ProfileSpec::check_review_gate`], which [`resolve`] still calls for
//!    every task as a defensive invariant rather than dropping the rule.
//! 7. All three profiles share one review predicate — Rendered and Technical
//!    review classes always, every class at High or Critical risk. That is what
//!    §3.1's "High/Critical always reviewed" and §3.2's "(express as: required
//!    for `TechnicalReview` and `RenderedReview` and High/Critical)" say; §3.3's
//!    extra reviewer for Critical is already covered by the High-or-Critical
//!    clause. §3.4 keeps the gate itself edition- and profile-independent.

use std::fmt;
use std::str::FromStr;

use crate::plan::{Mode, Risk, Task, ValidatedPlan};
use crate::routing::TaskClass;
use crate::routing::preset::{IndependenceMode, Preset, SelectionMode};

/// `target_parallel` above the plan mode's parallel ceiling.
pub const CODE_PARALLEL_CEILING: &str = "routing.profile.parallel_ceiling";
/// `dispatch_budget` above the plan mode's dispatch ceiling.
pub const CODE_DISPATCH_CEILING: &str = "routing.profile.dispatch_ceiling";
/// `dispatch_budget` above the plan's own `max_dispatches`.
pub const CODE_DISPATCH_PLAN: &str = "routing.profile.dispatch_plan";
/// A fallback or escalation cap above the preset's declaration.
pub const CODE_FALLBACK_WIDENED: &str = "routing.profile.fallback_widened";
/// The preset's selection mode is not permitted by the profile.
pub const CODE_SELECTION_MODE: &str = "routing.profile.selection_mode";
/// The preset declares weaker reviewer independence than the plan requires.
pub const CODE_INDEPENDENCE_WEAKER: &str = "routing.profile.independence_weaker";
/// A task the profile must have reviewed declares no checks.
pub const CODE_REVIEW_GATE: &str = "routing.profile.review_gate";
/// A profile name with no spec (`FromStr` only; never a compile refusal).
pub const CODE_UNKNOWN_PROFILE: &str = "routing.profile.unknown";

/// The three named Hermes profiles (§3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HermesProfile {
    /// Small, low-risk work: one or two writers plus a verifier (§3.1).
    LightningFast,
    /// The default for multi-component work (§3.2).
    Turbo,
    /// The largest legal shape under the Orchestra ceiling (§3.3).
    Extreme,
}

impl HermesProfile {
    /// Stable wire value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LightningFast => "lightning_fast",
            Self::Turbo => "turbo",
            Self::Extreme => "extreme",
        }
    }
}

impl fmt::Display for HermesProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for HermesProfile {
    type Err = ProfileError;

    fn from_str(source: &str) -> Result<Self, Self::Err> {
        match source {
            "lightning_fast" => Ok(Self::LightningFast),
            "turbo" => Ok(Self::Turbo),
            "extreme" => Ok(Self::Extreme),
            other => Err(ProfileError::plan_wide(
                CODE_UNKNOWN_PROFILE,
                format!("unknown Hermes profile {other:?}"),
            )),
        }
    }
}

/// Which task classes require an independent reviewer, and the risk tiers at
/// which every task does (§3.1–§3.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReviewPolicy {
    classes: &'static [TaskClass],
    always_at: &'static [Risk],
}

impl ReviewPolicy {
    /// Task classes that always require an independent reviewer.
    pub fn classes(&self) -> &'static [TaskClass] {
        self.classes
    }

    /// Plan risk tiers at which every task requires an independent reviewer.
    pub fn always_at(&self) -> &'static [Risk] {
        self.always_at
    }

    /// Whether the profile requires review for this class at this plan risk.
    pub fn requires_review(&self, class: TaskClass, risk: Option<Risk>) -> bool {
        self.classes.contains(&class) || risk.is_some_and(|risk| self.always_at.contains(&risk))
    }
}

const REVIEW_CLASSES: &[TaskClass] = &[TaskClass::RenderedReview, TaskClass::TechnicalReview];
const ALWAYS_REVIEWED: &[Risk] = &[Risk::High, Risk::Critical];

/// One profile as compile-time data (§3).
///
/// Returned by [`ProfileSpec::of`] as a `'static` reference. The builder methods
/// exist because §3 calls the numbers operator-tunable; resolution validates the
/// result exactly as it validates the shipped table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfileSpec {
    profile: HermesProfile,
    mode: Mode,
    target_parallel: usize,
    dispatch_budget: usize,
    max_fallbacks: usize,
    max_escalations: usize,
    review: ReviewPolicy,
}

static LIGHTNING_FAST: ProfileSpec = ProfileSpec {
    profile: HermesProfile::LightningFast,
    mode: Mode::Standard,
    target_parallel: 2,
    dispatch_budget: 6,
    max_fallbacks: 1,
    max_escalations: 1,
    review: ReviewPolicy {
        classes: REVIEW_CLASSES,
        always_at: ALWAYS_REVIEWED,
    },
};

static TURBO: ProfileSpec = ProfileSpec {
    profile: HermesProfile::Turbo,
    mode: Mode::Orchestra,
    target_parallel: 6,
    dispatch_budget: 24,
    max_fallbacks: 2,
    max_escalations: 1,
    review: ReviewPolicy {
        classes: REVIEW_CLASSES,
        always_at: ALWAYS_REVIEWED,
    },
};

static EXTREME: ProfileSpec = ProfileSpec {
    profile: HermesProfile::Extreme,
    mode: Mode::Orchestra,
    target_parallel: 10,
    dispatch_budget: 40,
    max_fallbacks: 3,
    max_escalations: 1,
    review: ReviewPolicy {
        classes: REVIEW_CLASSES,
        always_at: ALWAYS_REVIEWED,
    },
};

impl ProfileSpec {
    /// The compile-time spec for one profile (§3 table).
    pub fn of(profile: HermesProfile) -> &'static ProfileSpec {
        match profile {
            HermesProfile::LightningFast => &LIGHTNING_FAST,
            HermesProfile::Turbo => &TURBO,
            HermesProfile::Extreme => &EXTREME,
        }
    }

    /// The profile this spec was built for.
    pub fn profile(&self) -> HermesProfile {
        self.profile
    }

    /// The profile's intended plan mode (§3.1 Standard, §3.2/§3.3 Orchestra).
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Wanted concurrency (§3).
    pub fn target_parallel(&self) -> usize {
        self.target_parallel
    }

    /// Wanted dispatch ceiling (§3).
    pub fn dispatch_budget(&self) -> usize {
        self.dispatch_budget
    }

    /// Wanted fallback cap; the preset's declaration is the upper bound.
    pub fn max_fallbacks(&self) -> usize {
        self.max_fallbacks
    }

    /// Wanted escalation cap; the preset's declaration is the upper bound.
    pub fn max_escalations(&self) -> usize {
        self.max_escalations
    }

    /// The review gate (§3.1–§3.3).
    pub fn review(&self) -> &ReviewPolicy {
        &self.review
    }

    /// Replaces the concurrency target, keeping every other value.
    pub const fn with_target_parallel(mut self, target_parallel: usize) -> Self {
        self.target_parallel = target_parallel;
        self
    }

    /// Replaces the dispatch budget, keeping every other value.
    pub const fn with_dispatch_budget(mut self, dispatch_budget: usize) -> Self {
        self.dispatch_budget = dispatch_budget;
        self
    }

    /// Whether this profile permits one preset selection mode.
    ///
    /// §3.1: Lightning Fast is `preferred` only, "the operator's order is the
    /// order". `locked` is a narrowing and is permitted. §3.2/§3.3 allow
    /// `adaptive`, frozen at compile.
    ///
    /// # Errors
    ///
    /// [`CODE_SELECTION_MODE`] for a mode the profile does not permit.
    pub fn permits_selection(&self, selection: SelectionMode) -> Result<(), ProfileError> {
        let permitted = match self.profile {
            HermesProfile::LightningFast => {
                matches!(selection, SelectionMode::Locked | SelectionMode::Preferred)
            }
            HermesProfile::Turbo | HermesProfile::Extreme => true,
        };
        if permitted {
            Ok(())
        } else {
            Err(ProfileError::plan_wide(
                CODE_SELECTION_MODE,
                format!(
                    "profile \"{}\" does not permit selection_mode \"{}\"",
                    self.profile.as_str(),
                    selection.as_str()
                ),
            ))
        }
    }

    /// Whether this profile requires an independent reviewer for a task class.
    pub fn requires_review(&self, class: TaskClass, risk: Option<Risk>) -> bool {
        self.review.requires_review(class, risk)
    }

    /// Checks one task against the review gate (§2 invariant 2).
    ///
    /// # Errors
    ///
    /// [`CODE_REVIEW_GATE`] when the task's class must be reviewed but the task
    /// declares no checks to evidence it with.
    pub fn check_review_gate(&self, task: &Task, risk: Option<Risk>) -> Result<(), ProfileError> {
        let class = TaskClass::from(task.role);
        if self.review.requires_review(class, risk) && task.checks.is_empty() {
            return Err(ProfileError::for_task(
                CODE_REVIEW_GATE,
                &task.id,
                format!(
                    "task class \"{}\" requires an independent reviewer but the task declares \
                     no checks",
                    class.as_str()
                ),
            ));
        }
        Ok(())
    }
}

/// A profile after validation: the effective values a conductor reads.
///
/// Resolution refuses rather than clamps, so the effective values equal the
/// spec's. They are carried separately so a later activation slice can lower
/// them without every reader re-deriving the spec.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResolvedProfile {
    profile: HermesProfile,
    target_parallel: usize,
    dispatch_budget: usize,
    max_fallbacks: usize,
    max_escalations: usize,
    selection_mode: SelectionMode,
    required_independence: IndependenceMode,
    plan_risk: Option<Risk>,
    review: ReviewPolicy,
}

impl ResolvedProfile {
    /// The profile this resolution came from.
    pub fn profile(&self) -> HermesProfile {
        self.profile
    }

    /// Effective concurrency target.
    pub fn target_parallel(&self) -> usize {
        self.target_parallel
    }

    /// Effective dispatch budget.
    pub fn dispatch_budget(&self) -> usize {
        self.dispatch_budget
    }

    /// Effective fallback cap.
    pub fn max_fallbacks(&self) -> usize {
        self.max_fallbacks
    }

    /// Effective escalation cap.
    pub fn max_escalations(&self) -> usize {
        self.max_escalations
    }

    /// The preset's selection mode, validated against the profile.
    pub fn selection_mode(&self) -> SelectionMode {
        self.selection_mode
    }

    /// The weakest reviewer independence this plan requires of the profile.
    pub fn required_independence(&self) -> IndependenceMode {
        self.required_independence
    }

    /// The plan risk the requirement was derived from.
    pub fn plan_risk(&self) -> Option<Risk> {
        self.plan_risk
    }

    /// Whether this profile requires review for a task class at a plan risk.
    pub fn requires_review(&self, class: TaskClass, risk: Option<Risk>) -> bool {
        self.review.requires_review(class, risk)
    }
}

/// A compile refusal with its stable wire code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileError {
    code: &'static str,
    task: Option<String>,
    message: String,
}

impl ProfileError {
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

    fn plan_wide(code: &'static str, message: String) -> Self {
        Self {
            code,
            task: None,
            message,
        }
    }

    fn for_task(code: &'static str, task: &str, message: String) -> Self {
        Self {
            code,
            task: Some(task.to_owned()),
            message,
        }
    }
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ProfileError {}

/// Resolves one named profile against a plan and a preset (§2, §3).
///
/// # Errors
///
/// The refusal codes documented on the module. Checks run in ceiling order —
/// parallel, mode dispatch, plan dispatch, fallback caps, selection mode,
/// independence, review gate — so a bundle with several defects reports the
/// most structural one first.
pub fn resolve(
    profile: HermesProfile,
    plan: &ValidatedPlan,
    preset: &Preset,
) -> Result<ResolvedProfile, ProfileError> {
    resolve_spec(ProfileSpec::of(profile), plan, preset)
}

/// Resolves a caller-supplied spec, the tunable-values entry point of §3.
///
/// # Errors
///
/// The refusal codes documented on the module.
pub fn resolve_spec(
    spec: &ProfileSpec,
    plan: &ValidatedPlan,
    preset: &Preset,
) -> Result<ResolvedProfile, ProfileError> {
    let wire = plan.plan();
    let (parallel_ceiling, dispatch_ceiling) = wire.mode.limits();

    if spec.target_parallel > parallel_ceiling {
        return Err(ProfileError::plan_wide(
            CODE_PARALLEL_CEILING,
            format!(
                "profile \"{}\" targets {} parallel dispatches; mode {:?} allows {}",
                spec.profile.as_str(),
                spec.target_parallel,
                wire.mode,
                parallel_ceiling
            ),
        ));
    }
    if spec.dispatch_budget > dispatch_ceiling {
        return Err(ProfileError::plan_wide(
            CODE_DISPATCH_CEILING,
            format!(
                "profile \"{}\" budgets {} dispatches; mode {:?} allows {}",
                spec.profile.as_str(),
                spec.dispatch_budget,
                wire.mode,
                dispatch_ceiling
            ),
        ));
    }
    if spec.dispatch_budget > wire.max_dispatches {
        return Err(ProfileError::plan_wide(
            CODE_DISPATCH_PLAN,
            format!(
                "profile \"{}\" budgets {} dispatches; the plan allows {}",
                spec.profile.as_str(),
                spec.dispatch_budget,
                wire.max_dispatches
            ),
        ));
    }

    let fallback = preset.fallback();
    if spec.max_fallbacks > fallback.max_fallbacks() {
        return Err(ProfileError::plan_wide(
            CODE_FALLBACK_WIDENED,
            format!(
                "profile \"{}\" allows {} fallbacks; the preset allows {}",
                spec.profile.as_str(),
                spec.max_fallbacks,
                fallback.max_fallbacks()
            ),
        ));
    }
    if spec.max_escalations > fallback.max_escalations() {
        return Err(ProfileError::plan_wide(
            CODE_FALLBACK_WIDENED,
            format!(
                "profile \"{}\" allows {} escalations; the preset allows {}",
                spec.profile.as_str(),
                spec.max_escalations,
                fallback.max_escalations()
            ),
        ));
    }

    spec.permits_selection(preset.selection_mode())?;

    let risk = wire.risk;
    let required_independence = required_independence(spec.profile, risk);
    for route in preset.routes() {
        if independence_rank(route.independence()) < independence_rank(required_independence) {
            return Err(ProfileError::plan_wide(
                CODE_INDEPENDENCE_WEAKER,
                format!(
                    "route \"{}\" declares {} but profile \"{}\" requires {} at risk {:?}",
                    route.route_id(),
                    route.independence().as_str(),
                    spec.profile.as_str(),
                    required_independence.as_str(),
                    risk
                ),
            ));
        }
    }

    for task in &wire.tasks {
        spec.check_review_gate(task, risk)?;
    }

    Ok(ResolvedProfile {
        profile: spec.profile,
        target_parallel: spec.target_parallel,
        dispatch_budget: spec.dispatch_budget,
        max_fallbacks: spec.max_fallbacks,
        max_escalations: spec.max_escalations,
        selection_mode: preset.selection_mode(),
        required_independence,
        plan_risk: risk,
        review: spec.review,
    })
}

/// The weakest reviewer independence a profile requires at one plan risk.
///
/// §3.1: Lightning Fast permits `identity_only` only at Low risk. §3.2: Turbo
/// requires `distinct_model`. §3.3: Extreme requires `distinct_family` for
/// Critical work and `distinct_model` otherwise.
fn required_independence(profile: HermesProfile, risk: Option<Risk>) -> IndependenceMode {
    match (profile, risk) {
        (HermesProfile::LightningFast, None | Some(Risk::Low)) => IndependenceMode::IdentityOnly,
        (HermesProfile::LightningFast, _) => IndependenceMode::DistinctModel,
        (HermesProfile::Extreme, Some(Risk::Critical)) => IndependenceMode::DistinctFamily,
        (HermesProfile::Turbo | HermesProfile::Extreme, _) => IndependenceMode::DistinctModel,
    }
}

fn independence_rank(mode: IndependenceMode) -> u8 {
    match mode {
        IndependenceMode::IdentityOnly => 0,
        IndependenceMode::DistinctModel => 1,
        IndependenceMode::DistinctFamily => 2,
    }
}
