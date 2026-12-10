//! One wave from an admitted batch to real host work.
//!
//! This module is the conductor's first effectful step. Until now nothing drove
//! [`OpenCodeHost`]: the CLI and the MCP server only read status, and
//! [`Runtime::reserve`] had no production caller. [`dispatch_wave`] closes that
//! gap for exactly one wave and stops: it does not schedule a second wave, does
//! not follow a turn to its terminal state, does not verify, report, integrate or
//! release anything, and never retries.
//!
//! # The loop
//!
//! 1. `Runtime::snapshot()` reads the revision, the next ready batch, the
//!    occupied slot count and the run's dispatch count from the live driver's
//!    own fenced view.
//! 2. [`swarm::admit`] partitions that batch into the wave and the tasks it
//!    holds, using the profile's `target_parallel` and the caller's verification
//!    reservation.
//! 3. For each admitted task, in the wave's order: [`Runtime::reserve`] commits
//!    the attempt durably, then the host creates one session and admits one
//!    prompt for it.
//! 4. The report carries the committed reservations, the holds and the revision
//!    of the last committed write.
//!
//! The durable reservation always precedes the host call. [`Runtime::reserve`]
//! documents that a caller must not submit host work when it fails, and a
//! reservation whose session was never created is still a fact the journal and
//! the next reconciliation must see; a session created before the reservation
//! committed would be unbudgeted host work.
//!
//! # Caller contract
//!
//! `plan` must be the plan the run was created from. A run exposes its plan only
//! through its journal, so the conductor cannot re-derive it, and the caller
//! that created the run is the only holder. A mismatched value cannot corrupt
//! the journal — `reserve` re-validates every task against the run's own plan and
//! refuses what it does not know — but it would make the admission decision read
//! a different plan than the one being dispatched.
//!
//! `profile` must have been resolved for that same plan; only
//! [`ResolvedProfile::target_parallel`] is read here. `reserve` is the number of
//! slots held back for verification.
//!
//! # Interpretation notes
//!
//! The design fixes the seam and the failure semantics, not the derivations
//! below. Every one of them is a deliberate, documented choice:
//!
//! 1. **Slots.** [`swarm::admit`] takes the free concurrency headroom, and the
//!    run exposes the occupied count, so the headroom is
//!    `plan.max_parallel - run.occupied_slots()` saturating. The budget is
//!    `plan.max_dispatches - run.dispatches()` saturating, which keeps an
//!    exhausted budget reported as [`swarm::HoldReason::Budget`] instead of a
//!    silent empty wave.
//! 2. **`active`.** A run exposes no id-level set of in-flight tasks, only the
//!    occupied count. In-flight is therefore derived from the task states that
//!    exist only while an attempt is open and bound: `Running`, `Reported` and
//!    `Integrated`. An attempt that is reserved but not yet bound reports
//!    `Ready`, exactly like a task that was never reserved, so it is not counted
//!    here. That is safe: `Run::ready` excludes every candidate whose scopes
//!    conflict with *any* open attempt, and its own filter (`conflicts`, writes
//!    against writes and reads) is strictly wider than the write/write test in
//!    [`swarm::admit`]. No candidate that could overlap a reserved-but-unbound
//!    attempt reaches the wave at all.
//! 3. **`verified`.** Task states equal to `Verified`, in plan order.
//! 4. **Holds.** `Run::ready` already applies the same four rules, so from a
//!    genuine run only [`swarm::HoldReason::Capacity`] is reachable: an
//!    unverified dependency, an overlapping in-flight writer and an exhausted
//!    budget are filtered before the wave is proposed, and a capacity hold is
//!    always a suffix because admission stops once the wave is full. The other
//!    three reasons stay reachable for a caller-supplied ready list and are
//!    reported unchanged; the report never invents one.
//! 5. **Session identity.** The session id is `SessionId::for_attempt` of the
//!    reservation's attempt, so re-running the same wave reattaches to the same
//!    host session instead of creating a second one (create is idempotent by
//!    id). The id returned to the caller is the requested id:
//!    `create_session` already proves the host returned the session that was
//!    asked for, in the requested directory.
//! 6. **Session directory.** The run's own worktree from `RunContext`, so a task
//!    can only be prompted inside the checkout the run was bound to.
//! 7. **Model.** `SessionSpec::model` is mandatory, and this slice receives no
//!    route: `ResolvedProfile` carries no model and model selection belongs to
//!    the resolve/compile slice. The conductor therefore sends
//!    [`DEFAULT_MODEL_ID`] with the run's backend as the provider and never calls
//!    [`Host::set_model`], so the host keeps whatever model it resolves that id
//!    to. This is the one value in the module that is not derived from the plan
//!    or the run, and it is the seam a later slice replaces.
//! 8. **Permissions.** No rules are sent, so the host's own ruleset applies.
//!    Installing an all-`allow` ruleset would hand an unattended session more
//!    authority than the task declares, and mapping declared scopes onto host
//!    permission rules is a decision the design does not make. The consequence is
//!    explicit: a host that asks for permission will wait, because this one-wave
//!    loop answers no prompt.
//! 9. **Prompt.** Built from the task alone — id, role, goal, write scopes and
//!    checks — so the same plan, profile and run state produce the same bytes.
//!    It states the scope rule and the reporting duty *before* the lists, so a
//!    truncated prompt still carries both obligations. Read scopes are not in the
//!    prompt: they are not a permission, and a read outside them is not a
//!    violation.
//! 10. **Bound.** [`MAX_PROMPT_BYTES`] is 8 KiB of UTF-8. A prompt that would
//!     exceed it is cut at a line boundary and ends with [`TRUNCATED_MARKER`],
//!     which names the bound and says the list is incomplete; the conductor never
//!     sends a prompt it silently shortened. Real plans stay far below the bound:
//!     a task declares at most 64 scopes of at most 1 KiB, which only a
//!     pathological plan reaches, and a truncated wave is still durable work the
//!     caller can see and settle.
//!
//! # Failure handling
//!
//! A reserve failure stops the wave. The reservations already committed stay
//! committed, and the error carries them, so the caller is never blinded to work
//! that exists in the journal. A host failure after a successful reserve stops
//! the wave the same way: the reservation is *not* undone, and the error carries
//! the committed prefix plus the session of the task that failed.
//!
//! # Bounds
//!
//! One host session and one prompt request per admitted task; no retries, no
//! streams, no message reads. The prompt is bounded by [`MAX_PROMPT_BYTES`], and
//! the wave size is bounded by the plan's `max_parallel`.

use std::fmt;

use metatron_core::{
    lifecycle::{Run, TaskState},
    plan::{Role, Task, ValidatedPlan},
    routing::{
        profile::ResolvedProfile,
        swarm::{self, Held},
    },
    runtime::{Revision, Runtime, RuntimeError},
};

use crate::{
    client::OpenCodeHost,
    error::HostError,
    types::{Admission, ModelRef, Prompt, SessionId, SessionSpec, SessionState},
};

/// Stable wire code for a reservation the wave could not commit.
pub const CODE_RESERVE: &str = "routing.dispatch.reserve";
/// Stable wire code for a host call that failed after its reservation committed.
pub const CODE_HOST: &str = "routing.dispatch.host";
/// Stable wire code for a journal read that failed before any task was chosen.
pub const CODE_SNAPSHOT: &str = "routing.dispatch.snapshot";

/// The largest prompt this module builds, in UTF-8 bytes.
pub const MAX_PROMPT_BYTES: usize = 8 * 1024;

/// The model id sent at create time.
///
/// This slice has no resolved route, so it claims no model: the host resolves
/// this id to its own default and no [`Host::set_model`] call follows. A later
/// slice that owns model routing replaces it.
pub const DEFAULT_MODEL_ID: &str = "default";

/// Ends a prompt that was cut at [`MAX_PROMPT_BYTES`].
pub const TRUNCATED_MARKER: &str =
    "\n[prompt truncated at the 8 KiB bound: the declared lists above are incomplete]";

/// The host seam the conductor drives.
///
/// Three host operations are enough for one wave, and separating them from
/// [`OpenCodeHost`] keeps the loop testable without a socket: a test supplies
/// its own `Host` and records the calls. No other component is intercepted.
pub trait Host {
    /// Create the session for one attempt. Retrying the same
    /// [`SessionSpec::id`] must return the same session.
    fn create_session(&self, spec: &SessionSpec) -> Result<SessionState, HostError>;

    /// Switch the session model. Retained on the seam because the routing slice
    /// needs it; this module never calls it.
    fn set_model(&self, session: &SessionId, model: &ModelRef) -> Result<(), HostError>;

    /// Admit one prompt. The answer is an admission, not a result.
    fn prompt(&self, session: &SessionId, prompt: &Prompt) -> Result<Admission, HostError>;
}

impl Host for OpenCodeHost {
    fn create_session(&self, spec: &SessionSpec) -> Result<SessionState, HostError> {
        // Fully qualified: the inherent method of the same name is the one that
        // talks to the host.
        OpenCodeHost::create_session(self, spec)
    }

    fn set_model(&self, session: &SessionId, model: &ModelRef) -> Result<(), HostError> {
        OpenCodeHost::set_model(self, session, model)
    }

    fn prompt(&self, session: &SessionId, prompt: &Prompt) -> Result<Admission, HostError> {
        OpenCodeHost::prompt(self, session, prompt)
    }
}

/// One task whose reservation and host session were both committed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReservedTask {
    /// The task id the reservation names.
    pub task: String,
    /// The session created for the attempt (`SessionId::for_attempt`).
    pub session: SessionId,
    /// The size of the admitted prompt, in UTF-8 bytes.
    pub prompt_bytes: usize,
}

/// The result of one wave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaveReport {
    /// Committed reservations in wave order. Empty when nothing was admitted.
    pub reserved: Vec<ReservedTask>,
    /// Tasks the admission policy held back, in ready order.
    pub held: Vec<Held>,
    /// Revision of the last committed write; the snapshot revision when the
    /// wave was empty.
    pub revision: Revision,
}

impl WaveReport {
    /// Whether the wave committed nothing at all.
    pub fn is_empty(&self) -> bool {
        self.reserved.is_empty()
    }
}

/// Why one wave stopped.
#[derive(Debug)]
#[non_exhaustive]
pub enum DispatchError {
    /// The journal could not be read, so no task was chosen and nothing was
    /// reserved.
    ///
    /// This variant is an addition to the assignment's two: a snapshot failure
    /// happens before any task exists and folding it into [`Self::Reserve`]
    /// would name a task that was never selected.
    Snapshot {
        /// The runtime's own refusal.
        error: RuntimeError,
    },
    /// A reservation could not be committed. Reservations committed earlier in
    /// the same wave stay committed and are listed.
    Reserve {
        /// The task whose reservation failed.
        task: String,
        /// The runtime's own refusal.
        error: RuntimeError,
        /// Reservations committed before the failure, in wave order.
        reserved: Vec<ReservedTask>,
    },
    /// A host call failed after the task's reservation committed. The
    /// reservation is not undone.
    Host {
        /// The task whose host call failed.
        task: String,
        /// The session the failed call addressed, when one was already known.
        session: Option<SessionId>,
        /// The host's own refusal.
        error: HostError,
        /// Reservations committed before the failure, in wave order. The failed
        /// task is not part of this prefix.
        reserved: Vec<ReservedTask>,
    },
}

impl DispatchError {
    /// Stable machine-readable code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Snapshot { .. } => CODE_SNAPSHOT,
            Self::Reserve { .. } => CODE_RESERVE,
            Self::Host { .. } => CODE_HOST,
        }
    }

    /// Reservations that stayed committed. Empty when the wave stopped before
    /// committing anything.
    pub fn reserved(&self) -> &[ReservedTask] {
        match self {
            Self::Snapshot { .. } => &[],
            Self::Reserve { reserved, .. } | Self::Host { reserved, .. } => reserved,
        }
    }

    /// The task the wave stopped at, when there was one.
    pub fn task(&self) -> Option<&str> {
        match self {
            Self::Snapshot { .. } => None,
            Self::Reserve { task, .. } | Self::Host { task, .. } => Some(task),
        }
    }
}

impl fmt::Display for DispatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Snapshot { error } => write!(f, "{}: {error}", CODE_SNAPSHOT),
            Self::Reserve {
                task,
                error,
                reserved,
            } => write!(
                f,
                "{}: task {task:?} could not be reserved after {} committed reservation(s): {error}",
                CODE_RESERVE,
                reserved.len()
            ),
            Self::Host {
                task,
                error,
                reserved,
                ..
            } => write!(
                f,
                "{}: task {task:?} failed on the host after {} committed reservation(s): {error}",
                CODE_HOST,
                reserved.len()
            ),
        }
    }
}

impl std::error::Error for DispatchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Snapshot { error } | Self::Reserve { error, .. } => Some(error),
            Self::Host { error, .. } => Some(error),
        }
    }
}

/// Reserves and starts at most one admitted wave.
///
/// See the module documentation for the loop, the caller contract, every
/// derived value and the failure semantics. The function is deterministic for a
/// given run state, plan, profile and `reserve`: it reads no clock, performs no
/// retry and derives every string from its inputs.
///
/// # Errors
///
/// [`DispatchError::Snapshot`] when the journal cannot be read,
/// [`DispatchError::Reserve`] when a reservation is refused, and
/// [`DispatchError::Host`] when a session or prompt call fails after its
/// reservation committed. Every variant carries the committed prefix.
pub fn dispatch_wave(
    runtime: &mut Runtime,
    plan: &ValidatedPlan,
    profile: &ResolvedProfile,
    host: &dyn Host,
    reserve: usize,
) -> Result<WaveReport, DispatchError> {
    // Everything the admission decision needs, read from one snapshot and
    // released before the first write.
    let (wave, revision, worktree, backend) = {
        let snapshot = runtime
            .snapshot()
            .map_err(|error| DispatchError::Snapshot { error })?;
        let run = snapshot.run();
        let ready = run.ready();
        let active = tasks_where(plan, run, |state| {
            matches!(
                state,
                TaskState::Running | TaskState::Reported | TaskState::Integrated
            )
        });
        let verified = tasks_where(plan, run, |state| state == TaskState::Verified);
        let slots = plan
            .plan()
            .max_parallel
            .saturating_sub(run.occupied_slots());
        let budget_left = plan.plan().max_dispatches.saturating_sub(run.dispatches());
        let wave = swarm::admit(
            plan,
            &ready,
            &active,
            &verified,
            slots,
            profile.target_parallel(),
            budget_left,
            reserve,
        );
        (
            wave,
            snapshot.revision(),
            run.context().worktree.clone(),
            run.context().backend.clone(),
        )
    };

    let mut revision = revision;
    let mut reserved = Vec::with_capacity(wave.admitted().len());

    for task_id in wave.admitted() {
        // `swarm::admit` walks the ready list it was given and ignores ids it
        // cannot find in this plan, so an admitted id is always a plan task.
        let task = plan
            .plan()
            .tasks
            .iter()
            .find(|task| task.id == *task_id)
            .expect("admission only returns ids it found in the plan");
        // Built before the write so a prompt can never be assembled from a
        // half-committed wave, and so this step cannot fail after the journal
        // moved.
        let text = build_prompt(task);

        let committed =
            runtime
                .reserve(revision, task_id)
                .map_err(|error| DispatchError::Reserve {
                    task: task_id.clone(),
                    error,
                    reserved: reserved.clone(),
                })?;
        revision = committed.revision;

        let session = SessionId::for_attempt(&committed.value.attempt);
        let spec = session_spec(&session, &worktree, &backend, task_id);
        if let Err(error) = host.create_session(&spec) {
            return Err(DispatchError::Host {
                task: task_id.clone(),
                session: Some(session),
                error,
                reserved,
            });
        }

        let prompt = Prompt::text(text);
        if let Err(error) = host.prompt(&session, &prompt) {
            return Err(DispatchError::Host {
                task: task_id.clone(),
                session: Some(session),
                error,
                reserved,
            });
        }

        reserved.push(ReservedTask {
            task: task_id.clone(),
            session,
            prompt_bytes: prompt.text.len(),
        });
    }

    Ok(WaveReport {
        reserved,
        held: wave.held().to_vec(),
        revision,
    })
}

/// Plan tasks whose current run state satisfies `wanted`, in plan order.
///
/// An id the run does not know is not in any state: `Run::state` refuses it, and
/// a task the run cannot describe cannot be in flight either.
fn tasks_where<'a>(
    plan: &'a ValidatedPlan,
    run: &Run,
    wanted: impl Fn(TaskState) -> bool,
) -> Vec<&'a str> {
    plan.plan()
        .tasks
        .iter()
        .filter(|task| run.state(&task.id).is_ok_and(&wanted))
        .map(|task| task.id.as_str())
        .collect()
}

/// The session created for one attempt.
fn session_spec(session: &SessionId, worktree: &str, backend: &str, task: &str) -> SessionSpec {
    let mut spec = SessionSpec::new(
        session.clone(),
        worktree.to_owned(),
        ModelRef::new(backend.to_owned(), DEFAULT_MODEL_ID),
        // No rules: see interpretation note 8.
        Vec::new(),
    );
    spec.title = Some(format!("metatron: {task}"));
    spec
}

/// The role's plan wire value.
///
/// Mirrors the plan's own `UPPERCASE` serialization so the prompt names the role
/// exactly as the plan does.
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

/// The prompt for one task: bounded and derived from the task alone.
fn build_prompt(task: &Task) -> String {
    let mut prompt = BoundedPrompt::new();
    prompt.line(&format!("task: {}", task.id));
    prompt.line(&format!("role: {}", role_name(task.role)));
    prompt.line(&format!("goal: {}", task.goal));
    prompt.line("");
    prompt
        .line("Scope: write only inside the declared write scopes listed below. A write, rename,");
    prompt
        .line("delete or generated artifact outside them is a scope violation: stop and report it");
    prompt.line("instead of making the change, and do not widen a scope yourself.");
    prompt.line("");
    prompt
        .line("Report: when the turn ends, report every check you ran with its exact command and");
    prompt.line("its outcome, and every path you changed. Run the checks declared below.");
    prompt.line("Do not claim a check you did not run.");
    prompt.line("");
    if task.writes.is_empty() {
        prompt.line("write scopes: none declared, so this task may not write anything.");
    } else {
        prompt.line("write scopes:");
        for write in &task.writes {
            prompt.line(&format!("- {write}"));
        }
    }
    prompt.line("");
    prompt.line("checks:");
    for check in &task.checks {
        prompt.line(&format!("- {check}"));
    }
    prompt.finish()
}

/// A line builder that never exceeds [`MAX_PROMPT_BYTES`].
///
/// Room for [`TRUNCATED_MARKER`] is held back from the start, so a cut prompt
/// still ends with the marker and the whole string is bounded by the cap. The
/// cut is at a line boundary and depends only on the input text, so it is
/// deterministic.
struct BoundedPrompt {
    text: String,
    budget: usize,
    full: bool,
}

impl BoundedPrompt {
    fn new() -> Self {
        Self {
            text: String::new(),
            budget: MAX_PROMPT_BYTES - TRUNCATED_MARKER.len(),
            full: false,
        }
    }

    fn line(&mut self, line: &str) {
        if self.full {
            return;
        }
        // A leading newline separates lines; the first line has no separator.
        let separator = usize::from(!self.text.is_empty());
        let need = separator + line.len();
        if need <= self.budget {
            if separator == 1 {
                self.text.push('\n');
            }
            self.text.push_str(line);
            self.budget -= need;
        } else {
            self.full = true;
        }
    }

    fn finish(mut self) -> String {
        if self.full {
            self.text.push_str(TRUNCATED_MARKER);
        }
        self.text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str, writes: &[&str], checks: &[&str]) -> Task {
        Task {
            id: id.into(),
            role: Role::Forge,
            archangel: metatron_core::plan::Archangel::Michael,
            goal: format!("goal for {id}"),
            non_goals: Vec::new(),
            depends_on: Vec::new(),
            reads: Vec::new(),
            writes: writes.iter().map(|write| (*write).to_owned()).collect(),
            checks: checks.iter().map(|check| (*check).to_owned()).collect(),
            skills: Vec::new(),
            approvals: Vec::new(),
            stop_conditions: Vec::new(),
        }
    }

    #[test]
    fn a_prompt_names_the_task_its_scopes_and_its_checks() {
        let text = build_prompt(&task("a", &["src/alpha.rs"], &["cargo test"]));
        for expected in [
            "task: a",
            "role: FORGE",
            "goal for a",
            "- src/alpha.rs",
            "- cargo test",
            "scope violation",
            "Do not claim a check you did not run",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in {text}");
        }
        assert!(text.len() <= MAX_PROMPT_BYTES);
    }

    #[test]
    fn a_prompt_without_write_scopes_says_nothing_may_be_written() {
        let text = build_prompt(&task("a", &[], &["cargo test"]));
        assert!(text.contains("none declared"), "{text}");
        assert!(!text.contains("write scopes:\n-"), "{text}");
    }

    #[test]
    fn an_oversized_prompt_is_cut_and_marked() {
        let wide = "w".repeat(metatron_core::plan::MAX_SCOPE_BYTES);
        let writes: Vec<&str> = (0..16).map(|_| wide.as_str()).collect();
        let checks: Vec<&str> = (0..16).map(|_| wide.as_str()).collect();
        let text = build_prompt(&task("a", &writes, &checks));
        assert!(text.len() <= MAX_PROMPT_BYTES, "{} bytes", text.len());
        assert!(text.ends_with(TRUNCATED_MARKER));
        assert!(text.starts_with("task: a\nrole: FORGE\n"));
        // The obligations survive the cut because they precede the lists.
        assert!(text.contains("scope violation"));
    }

    #[test]
    fn the_same_task_always_builds_the_same_prompt() {
        let first = build_prompt(&task("a", &["src/a.rs", "src/b.rs"], &["cargo test"]));
        let second = build_prompt(&task("a", &["src/a.rs", "src/b.rs"], &["cargo test"]));
        assert_eq!(first, second);
    }
}
