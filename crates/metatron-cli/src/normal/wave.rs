//! Admit the first worker of each independent run before starting any of them.
//! The embedding keeps the checkouts and their host boundaries exclusive.
use super::{
    BOUNDARY_REFUSED, Binding, CHECKPOINT, Error, Failure, GIT_BINDING, NormalHost, OsString,
    PathBuf, Response, USAGE, check_root, describe_worker, dispatch_error, prepare_worker,
    recheck_policy, reopen,
};
use crate::{TelemetryWriter, operand};
use metatron_core::plan::conflicts;
use serde_json::json;
use std::{collections::BTreeSet, path::Path};

pub(super) struct Group {
    pub joined: Option<PathBuf>,
    pub inputs: Vec<Binding>,
}

impl Group {
    pub fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Self, Error> {
        let (mut source, mut joined, mut baseline) = (None, None, None);
        let mut inputs = Vec::new();
        while let Some(flag) = args.next() {
            let slot = match flag.to_str() {
                Some("--source") => &mut source,
                Some("--repo") => &mut joined,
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
        let baseline = baseline.ok_or(USAGE)?.into_string().map_err(|_| USAGE)?;
        Ok(Self {
            joined: joined.map(PathBuf::from),
            inputs: inputs
                .into_iter()
                .map(|(run_id, repo, state)| Binding {
                    run_id,
                    repo,
                    state,
                    source: source.clone(),
                    baseline: baseline.clone(),
                })
                .collect(),
        })
    }
}

const NOT_READY: Error = Error(
    "normal.wave_not_ready",
    "Use distinct, fresh, dispatchable runs. Preview each run separately after any submission.",
);

pub(super) fn command(
    args: impl Iterator<Item = OsString>,
    driver: Option<&dyn NormalHost>,
    mut writer: Option<&mut TelemetryWriter>,
) -> Result<Response, Failure> {
    let group = Group::parse(args)?;
    if group.joined.is_some() {
        return Err(USAGE.into());
    }
    let mut ids = BTreeSet::new();
    let mut roots = Vec::<PathBuf>::new();
    let mut entries = Vec::new();
    for binding in group.inputs {
        let checkout = reopen(&binding)?;
        let snapshot = checkout.runtime.snapshot().map_err(|_| CHECKPOINT)?;
        let run = snapshot.run();
        if !ids.insert(binding.run_id)
            || run.dispatches() != 0
            || run.validated_plan().governance().rejected()
        {
            return Err(NOT_READY.into());
        }
        for path in [checkout.repo.as_path(), Path::new(&checkout.state)] {
            if roots
                .iter()
                .any(|other| path.starts_with(other) || other.starts_with(path))
            {
                return Err(NOT_READY.into());
            }
            roots.push(path.to_owned());
        }
        entries.push((checkout, snapshot));
    }

    let mut workers = Vec::new();
    let mut prepared = Vec::new();
    let mut previous = Vec::new();
    for (checkout, snapshot) in &mut entries {
        let run = snapshot.run();
        let tasks = &run.validated_plan().plan().tasks;
        // Check future tasks too: a launched pair must be eligible to join.
        if tasks
            .iter()
            .any(|t| previous.iter().any(|&other| conflicts(t, other)))
        {
            return Err(Error(
                "normal.wave_conflict",
                "Inputs overlap where at least one task writes.",
            )
            .into());
        }
        previous.extend(tasks);
        let wave = prepare_worker(snapshot, &checkout.state)?;
        let (task, spec, meta) = wave.tasks().next().ok_or(NOT_READY)?;
        check_root(&checkout.tree, &checkout.repo, task)?;
        let mut worker = json!({"run_id":run.context().run_id,"revision":snapshot.revision(),
                                "policy_digest":run.routing_policy_digest()});
        describe_worker(&mut worker, task, spec, meta);
        workers.push(worker);
        prepared.push((checkout, &*snapshot, wave));
    }
    let Some(host) = driver else {
        return Ok(Response::Json(json!({"workers":workers,"submitted":0})));
    };

    for (checkout, snapshot, wave) in &prepared {
        let (task, spec, meta) = wave.tasks().next().ok_or(NOT_READY)?;
        let root = host
            .check_boundary(snapshot.run().context(), task, spec, meta)
            .map_err(|_| BOUNDARY_REFUSED)?;
        check_root(&checkout.tree, &root, task)?;
    }
    // A later boundary check may have invalidated an earlier input.
    for (checkout, snapshot, wave) in &prepared {
        let (task, _, _) = wave.tasks().next().ok_or(NOT_READY)?;
        check_root(&checkout.tree, &checkout.repo, task)?;
        recheck_policy(snapshot, &checkout.state)?;
        wave.check_current(&checkout.runtime)
            .map_err(dispatch_error)?;
    }
    // No cross-journal transaction: stop on the first refusal. Each accepted
    // prompt may still be running while we submit the next.
    for (index, (checkout, snapshot, wave)) in prepared.into_iter().enumerate() {
        let (task, _, _) = wave.tasks().next().ok_or(NOT_READY)?;
        check_root(&checkout.tree, &checkout.repo, task)?;
        recheck_policy(snapshot, &checkout.state)?;
        let report = wave
            .dispatch_observed(&mut checkout.runtime, host, writer.as_deref_mut())
            .map_err(dispatch_error)?;
        workers[index]["boundary"] = json!("driver_checked");
        workers[index]["revision"] = json!(report.revision);
    }
    Ok(Response::Json(
        json!({"submitted":workers.len(),"workers":workers}),
    ))
}
