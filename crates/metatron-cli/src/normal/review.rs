//! One evidence event per invocation, selected from replay, never from a file
//! supplied by the worker. The driver must keep the checkout quiescent.

use super::{Candidate, HOST_REQUIRED, NormalHost, planning};
use crate::{CHECKPOINT, Error, runtime_error};
use metatron_core::{
    lifecycle::TrustedAction,
    runtime::{Attestation, AuthenticatedReport, Runtime, Snapshot},
};
use metatron_git::{Change, Worktree};
use serde_json::{Value, json};
use std::path::Path;

pub(super) const STALE_RECHECK: Error = Error(
    "normal.recheck_unavailable",
    "Expected the latest negative sequence for an open candidate with a remaining recheck.",
);
const MISMATCH: Error = Error(
    "normal.candidate_mismatch",
    "The attempt or detached commit differs from the evidence.",
);
const MISSING: Error = Error(
    "normal.evidence_unavailable",
    "The driver could not establish independent evidence for this stage.",
);

pub(super) struct Request<'a> {
    pub step: bool,
    pub host: Option<&'a dyn NormalHost>,
    pub recheck: Option<u64>,
}

impl Candidate<'_> {
    fn inspect(&self, tree: &Worktree) -> Result<Vec<Change>, Error> {
        if self.base != tree.comparison_base() {
            return Err(MISMATCH);
        }
        tree.require_descendant(self.head).map_err(|_| {
            Error(
                "normal.ancestry_unproven",
                "Could not establish descent from the last verified commit.",
            )
        })?;
        tree.inspect_candidate(
            Path::new(&self.context.worktree),
            self.head.as_str(),
            &self.task.reads,
            &self.task.writes,
            planning(self.task),
        )
        .map_err(|_| {
            Error(
                "normal.candidate_rejected",
                "The detached candidate is dirty, out of scope or cannot be inspected.",
            )
        })
    }

    pub(super) fn review(
        &self,
        tree: &Worktree,
        snapshot: &Snapshot,
        runtime: &mut Runtime,
        request: Request<'_>,
        out: &mut Value,
    ) -> Result<(), Error> {
        let Request {
            step,
            host,
            recheck,
        } = request;
        let pending = snapshot
            .run()
            .pending_review(self.attempt)
            .ok_or(CHECKPOINT)?;
        if pending
            .reported
            .is_some_and(|oid| oid != self.head.as_str())
            || pending
                .integration
                .is_some_and(|item| item.artifact != *self.head)
        {
            return Err(MISMATCH);
        }
        if recheck.is_some()
            && (pending.negative_sequence != recheck || pending.verifications_remaining == 0)
        {
            return Err(STALE_RECHECK);
        }
        let changes = self.inspect(tree)?;
        out["candidate"] = json!(self.head);
        out["changed_paths"] = json!(changes.iter().map(Change::path).collect::<Vec<_>>());
        out["next"] = json!("review");
        if let Some(sequence) = pending.negative_sequence
            && recheck.is_none()
        {
            out["negative_sequence"] = json!(sequence);
            out["rechecks_remaining"] = json!(pending.verifications_remaining);
            out["next"] = json!("operator");
            return Ok(());
        }

        let revision = snapshot.revision();
        let driver = step.then(|| host.ok_or(HOST_REQUIRED)).transpose()?;
        let action = if pending.reported.is_none() {
            out["stage"] = json!("report");
            let Some(driver) = driver else { return Ok(()) };
            let (observed, report) = driver.worker_report(self).map_err(|_| MISSING)?;
            if report.attempt != *self.attempt || report.artifact != self.head.as_str() {
                return Err(MISMATCH);
            }
            self.inspect(tree)?;
            let result = runtime
                .report(revision, AuthenticatedReport::new(observed, report))
                .map_err(runtime_error)?;
            out["revision"] = json!(result.revision);
            return Ok(());
        } else if pending.integration.is_none() {
            out["stage"] = json!("integrate");
            let Some(driver) = driver else { return Ok(()) };
            let item = driver.integration(self).map_err(|_| MISSING)?;
            if item.attempt != *self.attempt
                || item.artifact != *self.head
                || item.candidate != self.head.as_str()
            {
                return Err(MISMATCH);
            }
            TrustedAction::Integrate(item)
        } else if let Some(supersedes) = recheck {
            out["stage"] = json!("recheck");
            out["supersedes"] = json!(supersedes);
            let (reason, verification) = driver
                .ok_or(MISSING)?
                .recheck(self, supersedes)
                .map_err(|_| MISSING)?;
            TrustedAction::Recheck {
                supersedes,
                reason,
                verification,
            }
        } else {
            out["stage"] = json!("verify");
            let Some(driver) = driver else { return Ok(()) };
            TrustedAction::Verify(driver.verification(self).map_err(|_| MISSING)?)
        };
        // Core validates the complete observation against the attested
        // integration and author, including fresh evidence on a recheck.
        let passed = match &action {
            TrustedAction::Verify(item)
            | TrustedAction::Recheck {
                verification: item, ..
            } => {
                if item.attempt != *self.attempt {
                    return Err(MISMATCH);
                }
                Some(item.outcomes_passed())
            }
            _ => None,
        };
        self.inspect(tree)?;
        let result = runtime
            .attest(revision, Attestation::from_trusted_driver(action))
            .map_err(runtime_error)?;
        out["revision"] = json!(result.revision);
        if let Some(passed) = passed {
            out["verified"] = json!(passed);
            if passed {
                out["verified_tasks"][&self.task.id] = json!(self.head);
            } else {
                out["next"] = json!("operator");
                out["negative_sequence"] = json!(result.revision);
                out["rechecks_remaining"] = json!(pending.verifications_remaining - 1);
            }
        }
        Ok(())
    }
}
