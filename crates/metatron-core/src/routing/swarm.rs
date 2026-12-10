//! Michael Swarm admission policy (`docs/design/hermes-swarm.md` §4).
//!
//! Swarm is an execution policy, not a second scheduler. It answers one
//! question per scheduling observation: which of the ready tasks may hold a
//! worktree at the same time? `Run::ready` supplies the deterministic order
//! (§4 step 1); [`admit`] walks that order once and splits it into a [`Wave`]
//! and the tasks it holds back with a typed [`HoldReason`].
//!
//! The function is pure: no clock, no I/O, no filesystem, no model call. It
//! never adds, merges or reorders a task and never takes a scope outside a
//! task's declared `writes` (§4 closing paragraph).
//!
//! # Interpretation notes
//!
//! 1. `ready` is walked exactly as given and never reordered. Several rules can
//!    apply to the same candidate; the first one in §4 order decides the
//!    reported reason (overlap, then dependency, then budget, then capacity).
//! 2. Wave capacity is `min(slots, target_parallel)` reduced by `reserve`, and
//!    never below one when `ready` is non-empty (§4 step 6: verification
//!    capacity is held back, but the wave must not be starved entirely).
//! 3. Scope overlap uses the scheduler's own lexical contract,
//!    `crate::plan::scopes_overlap` — the same rule `ValidatedPlan::ready` and
//!    the governor use. Only tasks *in flight* are compared, per §4 step 3: a
//!    cross-task overlap inside one proposed wave is the governor's
//!    `OverlappingWriters` finding, which the scheduler serializes, not an
//!    admission refusal.
//! 4. A task is skipped when any dependency is absent from `verified`; an empty
//!    `depends_on` is always satisfied.
//! 5. The budget is checked before capacity (§4 step 5: "A budget refusal is
//!    reported, never silently queued") so an exhausted dispatch budget is
//!    reported as [`HoldReason::Budget`], not as a generic capacity hold.
//! 6. An id in `ready` that is not in the plan is ignored entirely — neither
//!    admitted nor held. §4 step 1 makes `Run::ready` the only source of the
//!    list, and it never emits an id outside the plan. For the same reason an
//!    unknown id in `active` contributes no write scopes; `ValidatedPlan::ready`
//!    already returns an empty batch when an active id is unknown.
//! 7. A repeated id in `ready` is skipped after its first visit. `ready` is a
//!    set by contract; a duplicate would otherwise occupy two slots for one
//!    task.

use std::collections::HashSet;

use crate::plan::{ValidatedPlan, scopes_overlap};

/// Why one ready task may not join the wave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldReason {
    /// Its writes overlap a task already in flight (§4 step 3).
    OverlappingWrites,
    /// A declared dependency is not verified yet (§4 step 4).
    UnverifiedDependency,
    /// The dispatch budget is spent (§4 step 5).
    Budget,
    /// The wave is full (§4 step 2 and step 6).
    Capacity,
}

impl HoldReason {
    /// Stable wire value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OverlappingWrites => "overlapping_writes",
            Self::UnverifiedDependency => "unverified_dependency",
            Self::Budget => "budget",
            Self::Capacity => "capacity",
        }
    }
}

/// One ready task that stayed out of the wave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    task: String,
    reason: HoldReason,
}

impl Held {
    /// The held task id.
    pub fn task(&self) -> &str {
        &self.task
    }

    /// Why it was held.
    pub fn reason(&self) -> HoldReason {
        self.reason
    }
}

/// The admitted tasks and the holds, both in `ready` order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wave {
    admitted: Vec<String>,
    held: Vec<Held>,
}

impl Wave {
    /// Task ids admitted to the wave, in `ready` order.
    pub fn admitted(&self) -> &[String] {
        &self.admitted
    }

    /// Tasks held back, in `ready` order.
    pub fn held(&self) -> &[Held] {
        &self.held
    }
}

/// Admits at most one wave of ready tasks (§4).
///
/// `ready` is the deterministic ordering from `ValidatedPlan::ready`, `active`
/// the tasks holding a worktree, `verified` the tasks whose work is verified,
/// `slots` the free concurrency headroom, `target_parallel` the profile's
/// target, `budget_left` the remaining dispatch budget and `reserve` the slots
/// held back for verification (§4 step 6).
///
/// The result is a partition of the known ids in `ready` in the same order.
///
/// These eight bounds are the §4 signature; grouping them into a struct here
/// would duplicate the caller's own scheduler state.
#[allow(clippy::too_many_arguments)]
pub fn admit(
    plan: &ValidatedPlan,
    ready: &[&str],
    active: &[&str],
    verified: &[&str],
    slots: usize,
    target_parallel: usize,
    budget_left: usize,
    reserve: usize,
) -> Wave {
    let mut wave = Wave::default();
    if ready.is_empty() {
        return wave;
    }

    // §4 step 6: hold verification capacity back, but never starve the wave.
    let capacity = slots.min(target_parallel).saturating_sub(reserve).max(1);

    let tasks = &plan.plan().tasks;
    let in_flight: Vec<_> = tasks
        .iter()
        .filter(|task| active.contains(&task.id.as_str()))
        .collect();
    let mut seen: HashSet<&str> = HashSet::new();

    for id in ready {
        let Some(task) = tasks.iter().find(|task| task.id == *id) else {
            // §4 step 1: `Run::ready` never emits an id outside the plan.
            continue;
        };
        if !seen.insert(*id) {
            continue;
        }

        let overlaps_in_flight = task.writes.iter().any(|write| {
            in_flight.iter().any(|other| {
                other
                    .writes
                    .iter()
                    .any(|in_flight_write| scopes_overlap(write, in_flight_write))
            })
        });
        if overlaps_in_flight {
            wave.held.push(Held {
                task: (*id).to_string(),
                reason: HoldReason::OverlappingWrites,
            });
            continue;
        }

        if !task
            .depends_on
            .iter()
            .all(|dependency| verified.contains(&dependency.as_str()))
        {
            wave.held.push(Held {
                task: (*id).to_string(),
                reason: HoldReason::UnverifiedDependency,
            });
            continue;
        }

        if wave.admitted.len() >= budget_left {
            wave.held.push(Held {
                task: (*id).to_string(),
                reason: HoldReason::Budget,
            });
            continue;
        }

        if wave.admitted.len() >= capacity {
            wave.held.push(Held {
                task: (*id).to_string(),
                reason: HoldReason::Capacity,
            });
            continue;
        }

        wave.admitted.push((*id).to_string());
    }

    wave
}
