//! Spend validation for the Community preset compiler.
//!
//! Implements `docs/design/routing-mir.md` §3.3 step 9: "Validate spend:
//! dispatch cap does not exceed the plan/mode ceiling; cost tiers do not
//! exceed the ceiling; chain entries stay in the declared model set."
//!
//! This slice validates; it never adjusts. A preset that asks for more
//! dispatches than the plan allows is refused rather than clamped, because a
//! silent clamp would compile a policy the operator did not write and the
//! plan did not authorize. The same reasoning applies to a chain entry outside
//! the declared model set: a draft that names an undeclared model is a defect
//! in an earlier step, not a value to drop quietly.
//!
//! The report carries the effective limits so a later step can record them in
//! the policy artifact without re-deriving them, and the highest cost tier any
//! chain entry reaches so the artifact's spend summary is computable from one
//! value.
//!
//! # Interpretation notes
//!
//! 1. An absent `spend.max_dispatches` or `spend.max_cost_tier` means the
//!    preset declares no additional ceiling, so only the plan's own limits
//!    apply and no refusal is possible on that axis.
//! 2. The plan ceiling is `plan.max_dispatches`, already validated against the
//!    mode limit by `ValidatedPlan`, so this step never needs the mode table.
//! 3. `CostTier` is ordered `Economy < Standard < Premium` for exactly this
//!    comparison; the ordering is the only reason the variants are ordered.
//! 4. Tiers are checked per chain entry, not per task, so a cheap primary with
//!    a premium fallback is refused: a fallback that would breach the ceiling
//!    is still a compiled route the budget cannot honour.
//! 5. The highest chain tier is reported over every evaluated task, and is
//!    `None` only when no task was evaluated.

use std::fmt;

use crate::plan::ValidatedPlan;
use crate::routing::preset::{CostTier, Preset};
use crate::routing::resolve::RouteDraft;

/// The preset asks for more dispatches than the plan authorizes.
pub const CODE_SPEND_DISPATCH_CEILING: &str = "routing.spend.dispatch_ceiling";
/// A chain entry's cost tier exceeds the declared ceiling.
pub const CODE_SPEND_COST_TIER: &str = "routing.spend.cost_tier";
/// A chain entry names a model the preset never declared.
pub const CODE_SPEND_UNKNOWN_MODEL: &str = "routing.spend.unknown_model";

/// Effective spend limits and the observed high-water mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpendReport {
    dispatch_limit: Option<usize>,
    cost_tier_limit: Option<CostTier>,
    highest_chain_tier: Option<CostTier>,
    evaluated: usize,
}

impl SpendReport {
    /// The preset's dispatch ceiling, absent when it declares none.
    pub fn dispatch_limit(&self) -> Option<usize> {
        self.dispatch_limit
    }

    /// The preset's cost-tier ceiling, absent when it declares none.
    pub fn cost_tier_limit(&self) -> Option<CostTier> {
        self.cost_tier_limit
    }

    /// Highest cost tier reached by any chain entry of any evaluated task.
    pub fn highest_chain_tier(&self) -> Option<CostTier> {
        self.highest_chain_tier
    }

    /// Tasks whose chains were examined.
    pub fn evaluated(&self) -> usize {
        self.evaluated
    }
}

/// A spend refusal, carrying the step's stable wire code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpendError {
    code: &'static str,
    task: Option<String>,
    message: String,
}

impl SpendError {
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

impl fmt::Display for SpendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for SpendError {}

/// Validate spend for every resolved route draft.
///
/// # Errors
///
/// [`CODE_SPEND_DISPATCH_CEILING`] when the preset's dispatch ceiling exceeds
/// the plan's, [`CODE_SPEND_UNKNOWN_MODEL`] when a chain entry names a model the
/// preset does not declare, and [`CODE_SPEND_COST_TIER`] when a chain entry's
/// tier exceeds the preset's cost ceiling. Checks run in that order so a preset
/// with several defects reports the most structural one first.
pub fn validate(
    plan: &ValidatedPlan,
    preset: &Preset,
    drafts: &[RouteDraft],
) -> Result<SpendReport, SpendError> {
    let spend = preset.spend();
    let dispatch_limit = spend.max_dispatches();
    let cost_tier_limit = spend.max_cost_tier();

    if let Some(limit) = dispatch_limit {
        let ceiling = plan.plan().max_dispatches;
        if limit > ceiling {
            return Err(SpendError::plan_wide(
                CODE_SPEND_DISPATCH_CEILING,
                format!("preset allows {limit} dispatches; the plan allows {ceiling}"),
            ));
        }
    }

    // Every chain entry must be a declared model before its tier is meaningful.
    for draft in drafts {
        for model in chain(draft) {
            if preset.model(model).is_none() {
                return Err(SpendError::for_task(
                    CODE_SPEND_UNKNOWN_MODEL,
                    draft.task(),
                    format!("chain entry {model} is not a declared preset model"),
                ));
            }
        }
    }

    let mut highest: Option<CostTier> = None;
    for draft in drafts {
        for model in chain(draft) {
            let tier = preset.model(model).map(|entry| entry.cost_tier());
            let Some(tier) = tier else { continue };
            if let Some(ceiling) = cost_tier_limit
                && tier > ceiling
            {
                return Err(SpendError::for_task(
                    CODE_SPEND_COST_TIER,
                    draft.task(),
                    format!(
                        "chain entry {model} is {} and the ceiling is {}",
                        tier.as_str(),
                        ceiling.as_str()
                    ),
                ));
            }
            highest = Some(match highest {
                Some(current) if current >= tier => current,
                _ => tier,
            });
        }
    }

    Ok(SpendReport {
        dispatch_limit,
        cost_tier_limit,
        highest_chain_tier: highest,
        evaluated: drafts.len(),
    })
}

/// The chain entries of one draft in declared order: primary, fallbacks, escalation.
fn chain(draft: &RouteDraft) -> impl Iterator<Item = &str> {
    std::iter::once(draft.primary())
        .chain(draft.fallbacks().iter().map(String::as_str))
        .chain(draft.escalation())
}
