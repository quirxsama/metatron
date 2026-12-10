//! Dependency-closure independence (`docs/design/routing-mir.md` §3.3 step 8).
//!
//! A reviewer must not run on a model that any task it verifies, directly or
//! transitively, already runs on. This module turns the plan's `depends_on`
//! graph into a per-task *exclusion set*: the models and families a candidate
//! reviewer model may not use.
//!
//! It deliberately does not reshape chains. The compiler evaluates each chain
//! entry with [`TaskExclusions::permits`] and is the only place that can decide
//! whether a surviving entry is the primary, a fallback, or nothing at all;
//! duplicating that here would put the chain-shape rules in two files.
//!
//! # Semantics
//!
//! 1. `identity_only` excludes nothing. It is the preset default and states the
//!    operator accepts that a reviewer may share a model with its authors.
//! 2. `distinct_model` excludes every chain reference — primary, fallbacks and
//!    escalation — of every author in the transitive dependency closure.
//! 3. `distinct_family` excludes the declared family of every author chain
//!    reference. A family is operator-declared data in the preset, not an
//!    observed capability, so an author model with no declared family makes the
//!    obligation unprovable: the whole compile is refused rather than silently
//!    downgraded to `distinct_model`.
//! 4. A candidate whose own family is undeclared cannot prove it differs, so
//!    [`TaskExclusions::permits`] answers `false` for it under `distinct_family`
//!    even though no exclusion names it.
//!
//! "No eligible reviewer model remains" (§3.3 step 8) is the compiler's
//! refusal, published here as [`CODE_INDEPENDENCE_UNAVAILABLE`] so the code
//! stays in one place.

use std::collections::{BTreeSet, HashSet};
use std::fmt;

use crate::plan::ValidatedPlan;
use crate::routing::preset::{IndependenceMode, Preset};
use crate::routing::resolve::RouteDraft;

/// An author model has no operator-declared family, so `distinct_family`
/// cannot be proven.
pub const CODE_FAMILY_UNKNOWN: &str = "routing.independence.family_unknown";
/// A task has no resolved chain, so its author models cannot be excluded.
pub const CODE_CHAIN_MISSING: &str = "routing.independence.chain_missing";
/// Every chain entry was excluded: no eligible reviewer model remains.
pub const CODE_INDEPENDENCE_UNAVAILABLE: &str = "routing.independence.unavailable";

/// The chain a task resolved to, as this module reads it.
///
/// Order is declared order: primary, then fallbacks, then escalation. The
/// compiler builds one of these per task from a [`RouteDraft`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthorChain {
    task: String,
    independence: IndependenceMode,
    models: Vec<String>,
}

impl AuthorChain {
    pub fn new(
        task: impl Into<String>,
        independence: IndependenceMode,
        models: Vec<String>,
    ) -> Self {
        Self {
            task: task.into(),
            independence,
            models,
        }
    }

    /// Read a resolved draft as an exclusion input.
    pub fn from_draft(draft: &RouteDraft) -> Self {
        let mut models = Vec::with_capacity(2 + draft.fallbacks().len());
        models.push(draft.primary().to_owned());
        models.extend(draft.fallbacks().iter().cloned());
        if let Some(escalation) = draft.escalation() {
            models.push(escalation.to_owned());
        }
        Self::new(draft.task(), draft.independence(), models)
    }

    pub fn task(&self) -> &str {
        &self.task
    }

    pub fn independence(&self) -> IndependenceMode {
        self.independence
    }

    pub fn models(&self) -> &[String] {
        &self.models
    }
}

/// What one task may not use, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskExclusions {
    task: String,
    independence: IndependenceMode,
    authors: Vec<String>,
    excluded_models: BTreeSet<String>,
    excluded_families: BTreeSet<String>,
}

impl TaskExclusions {
    pub fn task(&self) -> &str {
        &self.task
    }

    pub fn independence(&self) -> IndependenceMode {
        self.independence
    }

    /// Author task ids in plan order, deduplicated.
    pub fn authors(&self) -> &[String] {
        &self.authors
    }

    pub fn excluded_models(&self) -> impl Iterator<Item = &str> {
        self.excluded_models.iter().map(String::as_str)
    }

    pub fn excluded_families(&self) -> impl Iterator<Item = &str> {
        self.excluded_families.iter().map(String::as_str)
    }

    /// Whether a candidate reviewer model satisfies this task's obligation.
    ///
    /// `family` is the preset's declared family for `model_id`, not an observed
    /// one. Under `distinct_family` an undeclared family answers `false`: the
    /// obligation is a proof, and an absent fact proves nothing.
    pub fn permits(&self, model_id: &str, family: Option<&str>) -> bool {
        if self.excluded_models.contains(model_id) {
            return false;
        }
        match self.independence {
            IndependenceMode::DistinctFamily => {
                family.is_some_and(|value| !self.excluded_families.contains(value))
            }
            IndependenceMode::IdentityOnly | IndependenceMode::DistinctModel => true,
        }
    }
}

/// Stable, task-attributed refusal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndependenceError {
    code: &'static str,
    task: Option<String>,
    message: String,
}

impl IndependenceError {
    fn new(code: &'static str, task: Option<String>, message: String) -> Self {
        Self {
            code,
            task,
            message,
        }
    }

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

impl fmt::Display for IndependenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for IndependenceError {}

/// Compute the exclusion set for every chain, in the order given.
///
/// One [`AuthorChain`] per plan task is expected. A task whose author has no
/// chain is refused rather than skipped: skipping would let a reviewer share a
/// model with an author nobody evaluated.
pub fn exclusions(
    plan: &ValidatedPlan,
    preset: &Preset,
    chains: &[AuthorChain],
) -> Result<Vec<TaskExclusions>, IndependenceError> {
    let tasks = &plan.plan().tasks;
    let by_task = tasks
        .iter()
        .map(|task| chains.iter().find(|chain| chain.task == task.id))
        .collect::<Vec<_>>();

    let mut result = Vec::with_capacity(chains.len());
    for chain in chains {
        let index = tasks
            .iter()
            .position(|task| task.id == chain.task)
            .ok_or_else(|| {
                IndependenceError::new(
                    CODE_CHAIN_MISSING,
                    Some(chain.task.clone()),
                    format!("chain task {} is not in the plan", chain.task),
                )
            })?;

        let authors = closure(tasks, index)
            .into_iter()
            .filter(|&author| author != index)
            .collect::<Vec<_>>();

        let mut author_ids = Vec::with_capacity(authors.len());
        let mut excluded_models = BTreeSet::new();
        let mut excluded_families = BTreeSet::new();

        for author in authors {
            let id = &tasks[author].id;
            author_ids.push(id.clone());
            // `identity_only` is the default and constrains nothing: an author
            // chain is not required, and a missing one is not a failure.
            if chain.independence == IndependenceMode::IdentityOnly {
                continue;
            }
            let Some(author_chain) = by_task[author] else {
                return Err(IndependenceError::new(
                    CODE_CHAIN_MISSING,
                    Some(chain.task.clone()),
                    format!("author {id} has no resolved chain"),
                ));
            };
            for model in author_chain.models() {
                excluded_models.insert(model.clone());
                if chain.independence == IndependenceMode::DistinctFamily {
                    let family = preset
                        .model(model)
                        .and_then(|entry| entry.family())
                        .map(|family| family.value().to_owned());
                    match family {
                        Some(value) => {
                            excluded_families.insert(value);
                        }
                        None => {
                            return Err(IndependenceError::new(
                                CODE_FAMILY_UNKNOWN,
                                Some(chain.task.clone()),
                                format!(
                                    "author {id} uses model {model}, which declares no family; \
                                     distinct_family cannot be proven"
                                ),
                            ));
                        }
                    }
                }
            }
        }

        result.push(TaskExclusions {
            task: chain.task.clone(),
            independence: chain.independence,
            authors: author_ids,
            excluded_models,
            excluded_families,
        });
    }

    Ok(result)
}

/// Transitive `depends_on` closure of `start`, including `start`, plan order.
fn closure(tasks: &[crate::plan::Task], start: usize) -> Vec<usize> {
    let mut seen = HashSet::new();
    let mut pending = vec![start];
    while let Some(index) = pending.pop() {
        if !seen.insert(index) {
            continue;
        }
        for dependency in &tasks[index].depends_on {
            if let Some(next) = tasks.iter().position(|task| &task.id == dependency) {
                pending.push(next);
            }
        }
    }
    (0..tasks.len())
        .filter(|index| seen.contains(index))
        .collect()
}
