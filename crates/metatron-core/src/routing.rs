//! Deterministic task classification (classifier v1).
//!
//! This module implements `docs/design/routing-mir.md` §2.2–2.3: a closed task
//! class that projects the plan role, and a complexity score computed from the
//! validated plan and task. There is no model call, no I/O, no clock and no
//! free-form label; the same input always yields the same profile.
//!
//! # Vocabulary
//!
//! Class wire values are `research`, `design`, `architecture`, `implementation`,
//! `rendered_review` and `technical_review`. Complexity tiers are `low`,
//! `moderate` and `high`.
//!
//! The closed vocabulary is:
//!
//! | Code | Weight |
//! |---|---|
//! | `risk_medium` | +1 |
//! | `risk_high` | +3 |
//! | `risk_critical` | +5 |
//! | `writes_gt_2` | +1 |
//! | `writes_gt_8` | +2 |
//! | `reads_gt_6` | +1 |
//! | `deps_gt_4` | +1 |
//! | `checks_gt_4` | +1 |
//!
//! `writes_gt_8` replaces `writes_gt_2` because the writes contribution is
//! capped at 2, not 3.
//!
//! Basis codes are emitted in the fixed table order above and each appears at
//! most once, so a decision record's `basis` array is canonical.
//!
//! A plan whose `risk` is absent contributes no risk points and no risk code,
//! exactly like `low`. Plan v2 makes `risk` optional and the design defines no
//! unknown tier, so absence is not invented as a classification input here; a
//! compiler that needs to surface it can compare against the plan.

pub mod canonical;
pub mod capability;
pub mod compile;
pub mod independence;
pub mod preset;
pub mod preview;
pub mod profile;
pub mod resolve;
pub mod spend;
pub mod swarm;

use crate::plan::{Risk, Role, Task};

/// Classifier version recorded in a routing policy digest.
pub const CLASSIFIER_VERSION: u32 = 1;

/// Closed task-class vocabulary derived from the plan role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskClass {
    /// `SCOUT`
    Research,
    /// `VISIONARY`
    Design,
    /// `ARCHITECT`
    Architecture,
    /// `FORGE`
    Implementation,
    /// `ORACLE`
    RenderedReview,
    /// `SENTINEL`
    TechnicalReview,
}

impl TaskClass {
    /// Stable wire value used in decision records and preset routes.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Research => "research",
            Self::Design => "design",
            Self::Architecture => "architecture",
            Self::Implementation => "implementation",
            Self::RenderedReview => "rendered_review",
            Self::TechnicalReview => "technical_review",
        }
    }
}

impl From<Role> for TaskClass {
    fn from(role: Role) -> Self {
        match role {
            Role::Scout => Self::Research,
            Role::Visionary => Self::Design,
            Role::Architect => Self::Architecture,
            Role::Forge => Self::Implementation,
            Role::Oracle => Self::RenderedReview,
            Role::Sentinel => Self::TechnicalReview,
        }
    }
}

/// Complexity buckets from §2.3: `score <= 1` low, `<= 4` moderate, else high.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComplexityTier {
    Low,
    Moderate,
    High,
}

impl ComplexityTier {
    /// Stable wire value used in decision records and preset routes.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Moderate => "moderate",
            Self::High => "high",
        }
    }
}

/// One exact threshold that contributed to a complexity score.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComplexityBasis {
    RiskMedium,
    RiskHigh,
    RiskCritical,
    WritesGt2,
    WritesGt8,
    ReadsGt6,
    DepsGt4,
    ChecksGt4,
}

impl ComplexityBasis {
    /// Stable wire value stored in a decision record's `basis` array.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::RiskMedium => "risk_medium",
            Self::RiskHigh => "risk_high",
            Self::RiskCritical => "risk_critical",
            Self::WritesGt2 => "writes_gt_2",
            Self::WritesGt8 => "writes_gt_8",
            Self::ReadsGt6 => "reads_gt_6",
            Self::DepsGt4 => "deps_gt_4",
            Self::ChecksGt4 => "checks_gt_4",
        }
    }
}

/// Derived complexity tier and the exact basis codes that produced it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Complexity {
    tier: ComplexityTier,
    basis: Vec<ComplexityBasis>,
}

impl Complexity {
    pub fn tier(&self) -> ComplexityTier {
        self.tier
    }

    pub fn basis(&self) -> &[ComplexityBasis] {
        &self.basis
    }
}

/// Task class and complexity for one validated plan task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskProfile {
    class: TaskClass,
    complexity: Complexity,
}

impl TaskProfile {
    pub fn class(&self) -> TaskClass {
        self.class
    }

    pub fn complexity(&self) -> &Complexity {
        &self.complexity
    }
}

/// Derives the profile for one task of a validated plan.
///
/// `risk` is the plan-level `Plan::risk`; pass it unchanged so a task is scored
/// against the plan it belongs to. Thresholds count declared entries, not bytes
/// or resolved files: `writes` and `reads` are scope lists, `deps` is
/// `depends_on`, `checks` is `checks`.
pub fn classify(task: &Task, risk: Option<Risk>) -> TaskProfile {
    let mut score = 0u32;
    let mut basis = Vec::new();

    match risk {
        Some(Risk::Medium) => {
            score += 1;
            basis.push(ComplexityBasis::RiskMedium);
        }
        Some(Risk::High) => {
            score += 3;
            basis.push(ComplexityBasis::RiskHigh);
        }
        Some(Risk::Critical) => {
            score += 5;
            basis.push(ComplexityBasis::RiskCritical);
        }
        Some(Risk::Low) | None => {}
    }

    match task.writes.len() {
        // `writes_gt_8` carries the +2 contribution on its own: the threshold is a
        // maximum of 2 points, not 1 + 2.
        count if count > 8 => {
            score += 2;
            basis.push(ComplexityBasis::WritesGt8);
        }
        count if count > 2 => {
            score += 1;
            basis.push(ComplexityBasis::WritesGt2);
        }
        _ => {}
    }
    if task.reads.len() > 6 {
        score += 1;
        basis.push(ComplexityBasis::ReadsGt6);
    }
    if task.depends_on.len() > 4 {
        score += 1;
        basis.push(ComplexityBasis::DepsGt4);
    }
    if task.checks.len() > 4 {
        score += 1;
        basis.push(ComplexityBasis::ChecksGt4);
    }

    let tier = match score {
        0..=1 => ComplexityTier::Low,
        2..=4 => ComplexityTier::Moderate,
        _ => ComplexityTier::High,
    };

    debug_assert!(score <= 10, "classifier v1 score exceeds its maximum");
    TaskProfile {
        class: TaskClass::from(task.role),
        complexity: Complexity { tier, basis },
    }
}
