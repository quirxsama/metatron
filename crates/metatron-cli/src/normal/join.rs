//! Read-only join inspection. The owner serializes access to all checkouts.

use super::{
    Binding, CHECKPOINT, Error, GIT_BINDING, NormalHost, Response, RunState, USAGE, Worktree,
    planning, reopen, verified_steps,
};
use crate::operand;
use metatron_core::{
    lifecycle::{ArtifactFingerprint, CheckOutcome, EventKind, ReviewOutcome, TaskState},
    plan::{Role, Task, conflicts},
};
use serde_json::json;
use std::{
    collections::BTreeSet,
    ffi::OsString,
    path::{Path, PathBuf},
};

/// A clean detached merge with exactly the input tips as parents.
pub struct JoinCandidate<'a> {
    pub root: &'a Path,
    pub head: &'a ArtifactFingerprint,
    pub parents: &'a [ArtifactFingerprint],
}

/// The trusted driver attributes every observation to `artifact`. Input
/// checks are not observations about a merge, even when the delta matches.
pub struct JoinEvidence {
    pub artifact: ArtifactFingerprint,
    pub integrator: String,
    pub runner: String,
    pub check: CheckOutcome,
    pub check_evidence: String,
    pub reviewer: String,
    pub role: Role,
    pub review: ReviewOutcome,
    pub review_evidence: String,
}

impl JoinEvidence {
    fn validate(
        &self,
        head: &ArtifactFingerprint,
        excluded: &BTreeSet<String>,
    ) -> Result<(), Error> {
        let actors = [&self.integrator, &self.runner, &self.reviewer];
        if self.artifact != *head
            || self.role != Role::Sentinel
            || actors
                .iter()
                .any(|actor| excluded.contains(*actor) || actor.trim() != actor.as_str())
            || actors.iter().collect::<BTreeSet<_>>().len() != actors.len()
            || actors
                .into_iter()
                .chain([&self.check_evidence, &self.review_evidence])
                .any(|field| field.trim().is_empty() || field.len() > 512)
        {
            return Err(INVALID_EVIDENCE);
        }
        if self.check != CheckOutcome::Passed || self.review != ReviewOutcome::Accepted {
            return Err(Error(
                "normal.join_failed",
                "Joint acceptance and independent review must both pass.",
            ));
        }
        Ok(())
    }
}

const INVALID_EVIDENCE: Error = Error(
    "normal.join_evidence_unavailable",
    "Independent observations for this merge could not be established.",
);

const NOT_READY: Error = Error(
    "normal.join_not_ready",
    "Each input must be a distinct clean, fully verified delivery at its recorded tip.",
);
const MISMATCH: Error = Error(
    "normal.join_mismatch",
    "Expected a clean merge of the exact input parents and their file deltas.",
);

pub(super) fn command(
    mut args: impl Iterator<Item = OsString>,
    driver: Option<&dyn NormalHost>,
) -> Result<Response, Error> {
    let (mut source, mut repo, mut baseline) = (None, None, None);
    let mut inputs = Vec::new();
    while let Some(flag) = args.next() {
        let slot = match flag.to_str() {
            Some("--source") => &mut source,
            Some("--repo") => &mut repo,
            Some("--baseline") => &mut baseline,
            Some("--input") if inputs.len() < 10 => {
                inputs.push((
                    operand(args.next())?.into_string().map_err(|_| USAGE)?,
                    PathBuf::from(operand(args.next())?),
                    PathBuf::from(operand(args.next())?),
                ));
                continue;
            }
            _ => return Err(USAGE),
        };
        if slot.replace(operand(args.next())?).is_some() {
            return Err(USAGE);
        }
    }
    if inputs.len() < 2 {
        return Err(USAGE);
    }
    let source = PathBuf::from(source.ok_or(USAGE)?)
        .canonicalize()
        .map_err(|_| GIT_BINDING)?;
    let repo = PathBuf::from(repo.ok_or(USAGE)?)
        .canonicalize()
        .map_err(|_| GIT_BINDING)?;
    let baseline = baseline.ok_or(USAGE)?.into_string().map_err(|_| USAGE)?;
    let (integration, candidate) =
        Worktree::reopen(&source, &repo, &baseline).map_err(|_| GIT_BINDING)?;
    let mut roots = BTreeSet::from([repo.clone()]);
    let mut authors = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut parents = BTreeSet::new();
    let mut expected = Vec::new();
    let mut gates = Vec::new();
    let mut previous: Vec<Task> = Vec::new();
    for (run_id, repo, state) in inputs {
        let input = reopen(&Binding {
            source: source.clone(),
            baseline: baseline.clone(),
            repo,
            state,
            run_id: run_id.clone(),
        })?;
        let snapshot = input.runtime.snapshot().map_err(|_| CHECKPOINT)?;
        let run = snapshot.run();
        let plan = run.validated_plan();
        let tasks = &plan.plan().tasks;
        if !ids.insert(run_id)
            || !roots.insert(input.repo.clone())
            || !parents.insert(input.head.clone())
            || run.run_state() != RunState::Running
            || run.occupied_slots() != 0
            || !run.unreconciled().is_empty()
            || plan.governance().rejected()
            || tasks
                .iter()
                .any(|t| run.state(&t.id).ok() != Some(TaskState::Verified))
        {
            return Err(NOT_READY);
        }
        if tasks
            .iter()
            .any(|t| previous.iter().any(|p| conflicts(t, p)))
        {
            return Err(Error(
                "normal.join_conflict",
                "Inputs must have disjoint declared access where either writes.",
            ));
        }
        previous.extend_from_slice(tasks);
        if driver.is_some() {
            for event in snapshot.events() {
                if let EventKind::WorkerReported(report) = &event.kind {
                    authors.insert(report.worker.actor.trim().to_owned());
                    authors.insert(report.worker.handle.trim().to_owned());
                }
            }
        }
        let tree = input
            .tree
            .with_verified_chain(verified_steps(&snapshot).map(|(_, oid)| oid))
            .map_err(|_| NOT_READY)?;
        if tree.comparison_base() != &input.head {
            return Err(NOT_READY);
        }
        let steps = verified_steps(&snapshot).map(|(id, oid)| {
            let task = tasks
                .iter()
                .find(|t| t.id == id)
                .expect("verified plan task");
            (oid, task.writes.as_slice(), planning(task))
        });
        expected.extend(tree.delivery_delta(steps).map_err(|_| NOT_READY)?);
        gates.push((input.runtime, snapshot.revision(), tree, input.repo));
    }
    let parents: Vec<_> = parents.into_iter().collect();
    let changes = integration
        .inspect_join(&candidate, &parents, expected)
        .map_err(|_| MISMATCH)?;
    let integration = integration
        .with_verified_chain([&candidate])
        .map_err(|_| MISMATCH)?;
    let revalidate = || {
        for (runtime, revision, tree, root) in &gates {
            tree.check_ready(root, &[], &[], false)
                .map_err(|_| NOT_READY)?;
            if runtime.snapshot().map_err(|_| CHECKPOINT)?.revision() != *revision {
                return Err(NOT_READY);
            }
        }
        integration
            .check_ready(&repo, &[], &[], false)
            .map_err(|_| MISMATCH)
    };
    revalidate()?;
    let mut out = json!({
        "next":"verify_join", "verified":false, "candidate":candidate, "parents":parents,
        "changed_paths":changes.iter().map(|c|c.path()).collect::<Vec<_>>()
    });
    if let Some(driver) = driver {
        let evidence = driver
            .verify_join(&JoinCandidate {
                root: &repo,
                head: &candidate,
                parents: &parents,
            })
            .map_err(|_| INVALID_EVIDENCE)?;
        evidence.validate(&candidate, &authors)?;
        revalidate()?;
        out["next"] = json!("deliver");
        out["verified"] = json!(true);
        out["delivery_commit"] = json!(candidate);
    }
    Ok(Response::Json(out))
}
