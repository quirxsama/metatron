//! One operator decision for one ledger-bound, detached checkout.

use super::{
    Binding, CHECKPOINT, Error, Failure, GIT_BINDING, Response, USAGE, require_native_checkpoint,
    verified_preview,
};
use metatron_core::{
    lifecycle::{
        ArtifactFingerprint, AttemptId, EventKind, Integration, RouteBinding, RouteIntent,
        RunContext, RunState, TrustedAction, Verification, WorkerExit, WorkerIdentity,
        WorkerReport,
    },
    plan::{Role, Task},
    prompt::PromptMetadata,
    routing::preview::PreviewIntent,
    runtime::{Runtime, Snapshot},
};
use metatron_git::Worktree;
use metatron_host_opencode::{
    DispatchError, Host, RouteTable, SessionSpec,
    conductor::{PreparedWave, poll_checkout, prepare_checkout},
};
use serde_json::json;
use std::{collections::BTreeMap, ffi::OsString, path::PathBuf};

mod join;
mod review;
mod wave;
pub use join::{JoinCandidate, JoinEvidence};

const HOST_REQUIRED: Error = Error(
    "normal.host_required",
    "This step needs a trusted host driver. No session was started.",
);
const NOT_READY: Error = Error(
    "normal.checkout_not_ready",
    "Check the baseline, checkout, effective host root and task scopes.",
);
const BOUNDARY_REFUSED: Error = Error(
    "normal.boundary_refused",
    "Effective host constraints are unproven.",
);

/// The observed boundary is insufficient or could not be established.
#[derive(Debug)]
pub struct BoundaryRefusal;

/// An inspected detached revision, not proof of who produced or checked it.
pub struct Candidate<'a> {
    pub context: &'a RunContext,
    pub task: &'a Task,
    pub attempt: &'a AttemptId,
    /// Exact parent state for the task's scoped delta.
    pub base: &'a ArtifactFingerprint,
    pub head: &'a ArtifactFingerprint,
}

/// Trusted driver contract. The driver must independently establish the
/// effective root, tools, permissions and transport limits for this exact
/// session before returning its root. Neither a request nor its echo suffices.
/// Keep those constraints in force through create and prompt; refuse unknowns.
pub trait NormalHost: Host {
    fn check_boundary(
        &self,
        context: &RunContext,
        task: &Task,
        spec: &SessionSpec,
        prompt: &PromptMetadata,
    ) -> Result<PathBuf, BoundaryRefusal>;

    /// Authenticate the sender independently of the worker's claims. Confirm
    /// quiescence, including queued and descendant work, before attesting.
    fn worker_report(
        &self,
        _: &Candidate<'_>,
    ) -> Result<(WorkerIdentity, WorkerReport), BoundaryRefusal> {
        Err(BoundaryRefusal)
    }

    /// Observe an independent integrator's selection of this exact commit.
    /// Do not change the checkout or infer acceptance from a clean diff.
    fn integration(&self, _: &Candidate<'_>) -> Result<Integration, BoundaryRefusal> {
        Err(BoundaryRefusal)
    }

    /// Collect authenticated runner and independent reviewer observations.
    /// Check names are identifiers, never command lines. Return negative
    /// outcomes as observations; refuse if provenance is unknown.
    fn verification(&self, _: &Candidate<'_>) -> Result<Verification, BoundaryRefusal> {
        Err(BoundaryRefusal)
    }

    /// A recheck needs its own reason and fresh evidence for failed gates.
    fn recheck(
        &self,
        _: &Candidate<'_>,
        _supersedes: u64,
    ) -> Result<(String, Verification), BoundaryRefusal> {
        Err(BoundaryRefusal)
    }

    /// Authenticate selection, the entire operator-defined joint acceptance
    /// suite and an independent review for the same merge. Keep all checkouts
    /// quiescent; never derive the acceptance command from worker content.
    fn verify_join(&self, _: &JoinCandidate<'_>) -> Result<JoinEvidence, BoundaryRefusal> {
        Err(BoundaryRefusal)
    }
}

fn dispatch_error(error: DispatchError) -> Error {
    Error(
        error.code(),
        "Step refused. Preview the checkpoint before retrying.",
    )
}

fn planning(task: &Task) -> bool {
    matches!(task.role, Role::Visionary | Role::Architect)
}

pub(super) struct Checkout {
    pub runtime: Runtime,
    tree: Worktree,
    head: ArtifactFingerprint,
    state: String,
    repo: PathBuf,
}

pub(super) fn reopen(binding: &Binding) -> Result<Checkout, Error> {
    let source = binding.source.canonicalize().map_err(|_| GIT_BINDING)?;
    let repo = binding.repo.canonicalize().map_err(|_| GIT_BINDING)?;
    let (tree, head) =
        Worktree::reopen(&source, &repo, &binding.baseline).map_err(|_| GIT_BINDING)?;
    let (store, state, context, format) = binding.bind_state(&tree, &repo)?;
    require_native_checkpoint(&state)?;
    Ok(Checkout {
        runtime: Runtime::open(store, context, format),
        tree,
        head,
        state,
        repo,
    })
}

fn verified_steps(snapshot: &Snapshot) -> impl Iterator<Item = (&str, &ArtifactFingerprint)> {
    snapshot
        .events()
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::Trusted(
                TrustedAction::Verify(item)
                | TrustedAction::Recheck {
                    verification: item, ..
                },
            ) if item.outcomes_passed() => {
                Some((item.attempt.task.as_str(), &item.review.artifact))
            }
            _ => None,
        })
}

pub(super) fn command(
    mut args: impl Iterator<Item = OsString>,
    host: Option<&dyn NormalHost>,
    writer: Option<&mut super::TelemetryWriter>,
) -> Result<Response, Failure> {
    let (step, recheck) = match args.next().as_deref().and_then(|arg| arg.to_str()) {
        Some("preview") => (false, None),
        Some("step") => (true, None),
        Some("wave") => return wave::command(args, None, None),
        Some("dispatch-wave") => {
            return wave::command(args, Some(host.ok_or(HOST_REQUIRED)?), writer);
        }
        Some("join") => return join::command(args, None).map_err(Into::into),
        Some("verify-join") => {
            return join::command(args, Some(host.ok_or(HOST_REQUIRED)?)).map_err(Into::into);
        }
        Some("recheck") => {
            let sequence = args
                .next()
                .and_then(|s| s.to_str()?.parse::<u64>().ok())
                .filter(|n| *n != 0)
                .ok_or(USAGE)?;
            (true, Some(sequence))
        }
        _ => return Err(USAGE.into()),
    };
    let binding = Binding::parse(args)?;
    let Checkout {
        mut runtime,
        tree,
        head,
        state,
        repo,
    } = reopen(&binding)?;
    let snapshot = runtime.snapshot().map_err(|_| CHECKPOINT)?;
    let run = snapshot.run();
    let plan = run.validated_plan();
    let verified: BTreeMap<_, _> = verified_steps(&snapshot).collect();
    let mut out = json!({
        "revision": snapshot.revision(),
        "run_id": run.context().run_id,
        "policy_digest": run.routing_policy_digest(),
        "verified_tasks": verified,
    });

    // Never interpret a stale recheck as a request to dispatch or reconcile.
    if recheck.is_some() && (run.occupied_slots() != 1 || !run.unreconciled().is_empty()) {
        return Err(review::STALE_RECHECK.into());
    }
    // Never gate observation of an existing worker on today's launch policy.
    if !run.unreconciled().is_empty() {
        out["next"] = json!("reconcile");
        out["attempts"] = json!(run.unreconciled());
        if step {
            let report = poll_checkout(&mut runtime, host.ok_or(HOST_REQUIRED)?, writer)
                .map_err(dispatch_error)?;
            out["revision"] = json!(report.revision);
            out["observed_busy"] = json!(report.observed_busy);
            out["reconciled"] = report
                .reconciled
                .iter()
                .map(|item| json!({"attempt":item.attempt, "outcome":item.outcome.as_str()}))
                .collect();
            out["needs_operator"] = report
                .needs_operator
                .iter()
                .map(|item| json!({"attempt":item.attempt, "reason":item.reason.as_str()}))
                .collect();
        }
        return Ok(Response::Json(out));
    }
    // Replay order, not task name or plan order, determines the inherited
    // checkout. Never make recovery of a running worker depend on ancestry.
    let chain: Vec<_> = verified_steps(&snapshot).map(|(_, oid)| oid).collect();
    let Ok(tree) = tree.with_verified_chain(chain.iter().copied()) else {
        out["next"] = json!("operator");
        out["reason"] = json!("history_unproven");
        out["verified_history"] = json!(chain);
        return Ok(Response::Json(out));
    };
    out["base_commit"] = json!(tree.comparison_base());
    if run.occupied_slots() != 0 {
        out["next"] = json!("operator");
        if run.occupied_slots() == 1 {
            for task in &plan.plan().tasks {
                if let Some((attempt, exit)) = run.pending_exit(&task.id) {
                    out["attempt"] = json!(attempt);
                    out["exit"] = json!(exit);
                    out["verified"] = json!(false);
                    if exit != WorkerExit::Completed || run.run_state() != RunState::Running {
                        break;
                    }
                    let candidate = Candidate {
                        context: run.context(),
                        task,
                        attempt,
                        base: tree.comparison_base(),
                        head: &head,
                    };
                    let request = review::Request {
                        step,
                        host,
                        recheck,
                    };
                    candidate.review(&tree, &snapshot, &mut runtime, request, &mut out)?;
                    return Ok(Response::Json(out));
                }
            }
        }
        if recheck.is_some() {
            return Err(review::STALE_RECHECK.into());
        }
        return Ok(Response::Json(out));
    }

    if verified.len() == plan.plan().tasks.len() {
        out["state"] = json!(run.run_state());
        if let Err(error) = tree.check_ready(&repo, &[], &[], false) {
            out["next"] = json!("operator");
            out["reason"] = match error {
                metatron_git::Error::Dirty(paths) => {
                    out["dirty_paths"] = json!(paths);
                    json!("checkout_dirty")
                }
                _ if &head != tree.comparison_base() => json!("checkout_handoff"),
                _ => json!("checkout_unproven"),
            };
            out["required_head"] = json!(tree.comparison_base());
        } else {
            out["next"] = json!("idle");
            if run.run_state() == RunState::Running {
                out["delivery_commit"] = json!(tree.comparison_base());
            }
        }
        return Ok(Response::Json(out));
    }

    let governance = plan.governance();
    out["governance"] = json!(governance);
    if governance.rejected() {
        if step {
            return Err(Error(
                "normal.governance_rejected",
                "Resolve reject findings before dispatch.",
            )
            .into());
        }
        out["next"] = json!("blocked");
        return Ok(Response::Json(out));
    }
    let wave = prepare_worker(&snapshot, &state)?;
    let Some((task, spec, prompt)) = wave.tasks().next() else {
        out["next"] = json!("idle");
        out["state"] = json!(run.run_state());
        return Ok(Response::Json(out));
    };
    // Restoring the original baseline can make a checkout clean while
    // discarding the exact commit a dependent task needs.
    if !verified.is_empty() && &head != tree.comparison_base() {
        out["next"] = json!("operator");
        out["reason"] = json!("checkout_handoff");
        out["required_head"] = json!(tree.comparison_base());
        out["task"] = json!(task.id);
        return Ok(Response::Json(out));
    }
    check_root(&tree, &repo, task)?;
    out["next"] = json!("dispatch");
    describe_worker(&mut out, task, spec, prompt);
    if step {
        let host = host.ok_or(HOST_REQUIRED)?;
        let root = host
            .check_boundary(run.context(), task, spec, prompt)
            .map_err(|_| BOUNDARY_REFUSED)?;
        check_root(&tree, &root, task)?;
        recheck_policy(&snapshot, &state)?;
        let report = wave
            .dispatch_observed(&mut runtime, host, writer)
            .map_err(dispatch_error)?;
        out["boundary"] = json!("driver_checked");
        out["revision"] = json!(report.revision);
        out["submitted"] = json!(report.reserved.len());
    }
    Ok(Response::Json(out))
}

fn check_root(tree: &Worktree, root: &std::path::Path, task: &Task) -> Result<(), Error> {
    tree.check_ready(root, &task.reads, &task.writes, planning(task))
        .map_err(|_| NOT_READY)
}

fn describe_worker(
    out: &mut serde_json::Value,
    task: &Task,
    spec: &SessionSpec,
    prompt: &PromptMetadata,
) {
    out["task"] = json!(task.id);
    out["session"] = json!(spec.id.as_str());
    out["provider"] = json!(spec.model.provider_id);
    out["model"] = json!(spec.model.id);
    out["prompt"] = json!({"version":prompt.version,"bytes":prompt.bytes,"sha256":prompt.sha256});
    out["boundary"] = json!("unverified");
}

fn recheck_policy(snapshot: &Snapshot, state: &str) -> Result<(), Failure> {
    let run = snapshot.run();
    if let Some(digest) = run.routing_policy_digest() {
        verified_preview(state, digest, run.validated_plan())?;
    }
    Ok(())
}

fn prepare_worker<'a>(snapshot: &'a Snapshot, state: &str) -> Result<PreparedWave<'a>, Failure> {
    let run = snapshot.run();
    let Some(digest) = run.routing_policy_digest() else {
        return Ok(prepare_checkout(snapshot, None).map_err(dispatch_error)?);
    };
    let report = verified_preview(state, digest, run.validated_plan())?;
    let mut routes = RouteTable::new();
    for decision in report.decisions() {
        if decision.intent() == PreviewIntent::Primary && decision.chain_index() == 0 {
            routes.insert(
                decision.task(),
                RouteBinding {
                    intent: RouteIntent::Primary,
                    chain_index: 0,
                    provider: decision.provider().to_owned(),
                    model: decision.model().to_owned(),
                },
            );
        }
    }
    Ok(prepare_checkout(snapshot, Some(&routes)).map_err(dispatch_error)?)
}
