//! Community command implementation shared by the `metatron` binary and
//! downstream editions.
//!
//! [`run`] takes the arguments a foreign
//! binary received after its own `argv[0]`, executes the Community command,
//! and returns the process exit status. Responses go to standard output and
//! refusals to standard error, exactly as the shipped binary writes them.

#![forbid(unsafe_code)]

mod measure;
mod normal;
mod tui;
pub use normal::{BoundaryRefusal, Candidate, JoinCandidate, JoinEvidence, NormalHost};

use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};

use metatron_core::{
    lifecycle::{ObjectFormat, RouteBinding, RouteIntent, RoutingActivation, RunContext},
    plan::ValidatedPlan,
    routing::{
        capability::{self, HostSnapshot},
        compile::{self, CompileError, OverridesDocument, RefusalClass},
        preset::{self, Preset},
        preview::{self, PolicyArtifact, PreviewError},
    },
    runtime::{Runtime, RuntimeError},
    store::{CheckpointStore, StoreError},
};
use metatron_git::Worktree;
use metatron_host_opencode::telemetry::TelemetryWriter;
use rustix::fs::{Mode, OFlags};
use serde_json::{Value, json};

const MAX_PLAN_BYTES: u64 = 256 * 1024;

#[derive(Clone, Copy)]
struct Error(&'static str, &'static str);

const USAGE: Error = Error(
    "usage",
    "Use validate PLAN [--emit-v2|--governance], init PLAN, status, tui [--once], measure FILE, normal preview|step, normal recheck SEQUENCE, \
     routing compile --preset PRESET --plan PLAN [--snapshot FILE] [--overrides FILE] \
     [--out FILE] [--check], routing preview --policy POLICY --plan PLAN, \
     routing activate --policy POLICY --run-dir DIR --source SOURCE --baseline FULL_OID \
     --repo ASSIGNED --run-id ID, routing reserve --policy POLICY --task TASK \
     [--intent primary|fallback|escalation] [--index N] with the same run flags, or \
     routing status --run-dir DIR --source SOURCE --baseline FULL_OID --repo ASSIGNED \
     --run-id ID. \
     For normal wave|dispatch-wave use --source SOURCE --baseline FULL_OID and 2..10 --input RUN_ID ASSIGNED PRIVATE_DIR groups. \
     For normal join|verify-join add --repo JOINED to the wave arguments. \
     Init, status, tui and other normal actions require --source SOURCE --baseline FULL_OID \
     --repo ASSIGNED --state PRIVATE_DIR --run-id ID.",
);
const INVALID_PLAN: Error = Error("invalid_plan", "Expected a bounded regular JSON plan file.");
const INVALID_STATE: Error = Error(
    "invalid_state",
    "Expected an existing owner-controlled 0700 directory outside the checkouts and Git metadata.",
);
const STATE_NOT_EMPTY: Error = Error(
    "state_not_empty",
    "Init requires an unused empty state directory.",
);
const GIT_BINDING: Error = Error(
    "git_binding_rejected",
    "Expected a supported detached linked worktree at the supplied full baseline.",
);
const CHECKPOINT: Error = Error("checkpoint_unavailable", "Checkpoint is unavailable.");
const INVALID_UMASK: Error = Error(
    "invalid_umask",
    "Expected a umask that keeps owner read and write on new state files, such as 0077.",
);
const OUTPUT: Error = Error("output_failed", "Could not write the response.");

/// Executes one Community invocation.
///
/// `args` are the process arguments after `argv[0]`, in the order the process
/// received them. The result is the process exit status: `0` on success, `2`
/// for a usage refusal, `1` for every other Community refusal, and the §3.9
/// class code (`2`, `3`, `4` or `5`) for `routing compile`. JSON responses are
/// written to standard output and JSON refusals to standard error.
pub fn run(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    invoke(args.into_iter(), None, None)
}

/// Execute with a trusted driver supplied by the embedding binary, never by
/// plan data or a command-line switch. Only `normal step`, `normal dispatch-wave`,
/// `normal recheck` and `normal verify-join` can call this host.
pub fn run_with_host(args: impl IntoIterator<Item = OsString>, host: &dyn NormalHost) -> ExitCode {
    invoke(args.into_iter(), Some(host), None)
}

/// As [`run_with_host`], with an embedding-owned sidecar for dispatch and
/// reconciliation. Inspect `writer.health()` separately from the exit code.
pub fn run_observed(
    args: impl IntoIterator<Item = OsString>,
    host: &dyn NormalHost,
    writer: &mut TelemetryWriter,
) -> ExitCode {
    invoke(args.into_iter(), Some(host), Some(writer))
}

fn invoke(
    args: impl Iterator<Item = OsString>,
    host: Option<&dyn NormalHost>,
    writer: Option<&mut TelemetryWriter>,
) -> ExitCode {
    match execute(args, host, writer).and_then(write_response) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Community(Error(code, message))) => {
            let _ = write_json(
                io::stderr().lock(),
                &json!({"error": {"code": code, "message": message}}),
            );
            ExitCode::from(if code == USAGE.0 { 2 } else { 1 })
        }
        Err(Failure::Routing(refusal)) => {
            let RoutingFailure {
                class,
                code,
                message,
                task,
            } = refusal;
            let mut error = json!({"error": {"code": code, "message": message}});
            if let Some(task) = task {
                error["error"]["task"] = Value::String(task);
            }
            let _ = write_json(io::stderr().lock(), &error);
            ExitCode::from(class.exit_code())
        }
    }
}

/// One command's successful response.
enum Response {
    /// A JSON object written with the Community serialiser.
    Json(Value),
    /// Already-canonical bytes written verbatim plus one newline.
    Canonical(Vec<u8>),
    Interactive,
}

/// A refusal from one command.
enum Failure {
    /// The Community refusal shape used by `validate`, `init` and `status`.
    Community(Error),
    /// A structured `routing compile` refusal carrying its §3.9 exit class.
    Routing(RoutingFailure),
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self::Community(error)
    }
}

/// A `routing compile` refusal: stable code, bounded message and optional task.
struct RoutingFailure {
    class: RefusalClass,
    code: &'static str,
    message: String,
    task: Option<String>,
}

impl RoutingFailure {
    fn refusal(
        class: RefusalClass,
        code: &'static str,
        message: impl Into<String>,
        task: Option<&str>,
    ) -> Failure {
        Failure::Routing(Self {
            class,
            code,
            message: compile::bounded(&message.into()),
            task: task.map(str::to_owned),
        })
    }
}

fn write_response(response: Response) -> Result<(), Failure> {
    let stdout = io::stdout().lock();
    match response {
        Response::Json(value) => write_json(stdout, &value),
        Response::Interactive => Ok(()),
        Response::Canonical(bytes) => {
            let mut out = stdout;
            out.write_all(&bytes)
                .and_then(|()| out.write_all(b"\n"))
                .and_then(|()| out.flush())
        }
    }
    .map_err(|_| Failure::Community(OUTPUT))
}

fn write_json(mut out: impl Write, value: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut out, value)?;
    out.write_all(b"\n")?;
    out.flush()
}

fn execute(
    mut args: impl Iterator<Item = OsString>,
    host: Option<&dyn NormalHost>,
    writer: Option<&mut TelemetryWriter>,
) -> Result<Response, Failure> {
    match args.next().as_deref().and_then(|arg| arg.to_str()) {
        Some("validate") => {
            let path = PathBuf::from(operand(args.next())?);
            match args.next() {
                None => {
                    load_plan(&path)?;
                    Ok(Response::Json(json!({"valid": true})))
                }
                Some(flag) if flag == "--emit-v2" && args.next().is_none() => {
                    let plan = load_plan(&path)?;
                    Ok(Response::Json(
                        serde_json::to_value(plan.plan()).map_err(|_| INVALID_PLAN)?,
                    ))
                }
                Some(flag) if flag == "--governance" && args.next().is_none() => {
                    let plan = load_plan(&path)?;
                    Ok(Response::Json(
                        json!({"valid": true, "governance": plan.governance()}),
                    ))
                }
                _ => Err(USAGE.into()),
            }
        }
        Some("init") => {
            let path = PathBuf::from(operand(args.next())?);
            let binding = Binding::parse(args)?;
            let plan = load_plan(&path)?;
            Ok(Response::Json(binding.run(Some(plan))?))
        }
        Some("status") => Ok(Response::Json(Binding::parse(args)?.run(None)?)),
        Some("normal") => normal::command(args, host, writer),
        Some("measure") => measure::command(args),
        Some("tui") => tui::command(args),
        Some("routing") => routing(args),
        _ => Err(USAGE.into()),
    }
}

/// `metatron routing ...` (§3.9).
fn routing(mut args: impl Iterator<Item = OsString>) -> Result<Response, Failure> {
    match args.next().as_deref().and_then(|arg| arg.to_str()) {
        Some("compile") => routing_compile(args),
        Some("preview") => routing_preview(args),
        Some("activate") => routing_activate(args),
        Some("reserve") => routing_reserve(args),
        Some("status") => routing_status(args),
        _ => Err(USAGE.into()),
    }
}

/// `metatron routing compile` (§3.9): compile in memory, then report or write.
///
/// Nothing is written before compilation succeeds, and `--check` never writes.
fn routing_compile(mut args: impl Iterator<Item = OsString>) -> Result<Response, Failure> {
    let (mut preset_path, mut plan_path, mut snapshot_path, mut overrides_path, mut out) =
        (None, None, None, None, None);
    let mut check = false;

    while let Some(flag) = args.next() {
        match flag.to_str() {
            Some("--check") => {
                if check {
                    return Err(USAGE.into());
                }
                check = true;
            }
            Some("--preset") => assign(&mut preset_path, args.next())?,
            Some("--plan") => assign(&mut plan_path, args.next())?,
            Some("--snapshot") => assign(&mut snapshot_path, args.next())?,
            Some("--overrides") => assign(&mut overrides_path, args.next())?,
            Some("--out") => assign(&mut out, args.next())?,
            _ => return Err(USAGE.into()),
        }
    }

    let preset_path = preset_path.ok_or(USAGE)?;
    let plan_path = plan_path.ok_or(USAGE)?;

    let source = read_bounded(&preset_path, preset::MAX_PRESET_BYTES).map_err(|_| {
        RoutingFailure::refusal(
            RefusalClass::InvalidInput,
            preset::CODE_INVALID,
            "the preset is not a readable bounded regular file",
            None,
        )
    })?;
    let preset = Preset::parse(&source).map_err(|error| {
        RoutingFailure::refusal(
            RefusalClass::for_code(error.code()),
            error.code(),
            error.message(),
            None,
        )
    })?;

    // A plan refusal stays exit 2 inside `routing compile` (§3.9), while the
    // standalone `validate`/`init` commands keep their existing exit status.
    let plan = load_plan(&plan_path).map_err(|Error(code, message)| {
        RoutingFailure::refusal(RefusalClass::InvalidInput, code, message, None)
    })?;

    let snapshot = match snapshot_path {
        None => None,
        Some(path) => {
            let source = read_bounded(&path, capability::MAX_SNAPSHOT_BYTES).map_err(|_| {
                RoutingFailure::refusal(
                    RefusalClass::HostProbeUnavailable,
                    capability::CODE_SNAPSHOT_IO,
                    "the host snapshot is not a readable bounded regular file",
                    None,
                )
            })?;
            Some(
                HostSnapshot::parse(&source)
                    .map_err(|error| compile_failure(CompileError::from_snapshot(&error)))?,
            )
        }
    };

    let overrides = match overrides_path {
        None => None,
        Some(path) => {
            let source = read_bounded(&path, compile::MAX_OVERRIDES_BYTES).map_err(|_| {
                RoutingFailure::refusal(
                    RefusalClass::InvalidInput,
                    compile::CODE_OVERRIDE_INVALID,
                    "the override input is not a readable bounded regular file",
                    None,
                )
            })?;
            Some(OverridesDocument::parse(&source).map_err(compile_failure)?)
        }
    };

    let policy = compile::compile_with(&plan, &preset, snapshot.as_ref(), overrides.as_ref())
        .map_err(compile_failure)?;

    if check {
        return Ok(Response::Json(json!({
            "valid": true,
            "policy_digest": policy.policy_digest(),
            "decisions": policy.decisions(),
            "unknowns": policy.unknowns(),
            "diagnostics": policy.diagnostics(),
            "valid_until_unix_s": policy.valid_until_unix_s(),
        })));
    }

    if let Some(path) = out {
        fs::write(&path, policy.canonical_bytes()).map_err(|_| Failure::Community(OUTPUT))?;
        return Ok(Response::Json(json!({
            "policy_digest": policy.policy_digest(),
            "out": path.display().to_string(),
            "bytes": policy.canonical_bytes().len(),
        })));
    }

    Ok(Response::Canonical(policy.canonical_bytes().to_vec()))
}

fn compile_failure(error: CompileError) -> Failure {
    RoutingFailure::refusal(error.class(), error.code(), error.message(), error.task())
}

/// Expiry checks require a wall clock for both reports and mutations.
const CLOCK_UNAVAILABLE: &str = "routing.clock.unavailable";
/// The run directory carries more than one archived policy.
const POLICY_AMBIGUOUS: &str = "routing.status.policy_ambiguous";
/// The run directory's `routing/` archive could not be enumerated.
const ARCHIVE_UNREADABLE: &str = "routing.status.archive_unreadable";
/// `routing activate`: the compiled policy belongs to another plan.
const ROUTING_PLAN_MISMATCH: &str = "routing.activate.plan_mismatch";
/// `routing activate`: the run plan cannot be summarized.
const ROUTING_PLAN_DIGEST: &str = "routing.activate.plan_digest_unavailable";
/// `routing activate`: the immutable artifact could not be published.
const ROUTING_ARCHIVE_FAILED: &str = "routing.activate.archive_failed";
/// `routing reserve` before an activation.
const ROUTING_ACTIVATION_REQUIRED: &str = "routing.reserve.activation_required";
/// `routing reserve` with a policy other than the active one.
const ROUTING_POLICY_MISMATCH: &str = "routing.reserve.policy_mismatch";
/// `routing reserve` for a slot the policy does not freeze.
const ROUTING_ROUTE_UNAVAILABLE: &str = "routing.reserve.route_unavailable";
/// The archived file does not match the digest the journal activated.
const ROUTING_ARCHIVE_MISMATCH: &str = "routing.status.policy_mismatch";

/// `metatron routing preview --policy POLICY --plan PLAN` (§3.4, §3.5, §3.9).
///
/// Reads one compiled artifact and one plan, verifies the plan binding and the
/// artifact's own digest, and reports the frozen chain per task. Nothing is
/// activated, recompiled or written.
fn routing_preview(mut args: impl Iterator<Item = OsString>) -> Result<Response, Failure> {
    let (mut policy_path, mut plan_path) = (None, None);
    while let Some(flag) = args.next() {
        match flag.to_str() {
            Some("--policy") => assign(&mut policy_path, args.next())?,
            Some("--plan") => assign(&mut plan_path, args.next())?,
            _ => return Err(USAGE.into()),
        }
    }
    let policy_path = policy_path.ok_or(USAGE)?;
    let plan_path = plan_path.ok_or(USAGE)?;

    let source = read_artifact(&policy_path)?;
    let artifact = PolicyArtifact::parse(&source).map_err(preview_failure)?;
    // A plan refusal stays exit 2 inside `routing preview`, exactly as it does
    // inside `routing compile`.
    let plan = load_plan(&plan_path).map_err(|Error(code, message)| {
        RoutingFailure::refusal(RefusalClass::InvalidInput, code, message, None)
    })?;
    let report = artifact
        .preview(&plan, now_unix_s()?)
        .map_err(preview_failure)?;

    let decisions: Vec<Value> = report
        .decisions()
        .iter()
        .map(|decision| {
            json!({
                "task": decision.task(),
                "intent": decision.intent().as_str(),
                "chain_index": decision.chain_index(),
                "ref": {
                    "provider": decision.provider(),
                    "model": decision.model(),
                },
                "reason": decision.reason(),
            })
        })
        .collect();
    Ok(Response::Json(json!({
        "policy_digest": report.policy_digest(),
        "plan_digest": report.plan_digest(),
        "valid_until_unix_s": report.valid_until_unix_s(),
        "expired": report.expired(),
        "decisions": decisions,
    })))
}

/// `metatron routing activate --policy POLICY --run-dir DIR ...` (§6.3, §6.4).
///
/// Verifies the artifact against the run plan, publishes the immutable
/// content-addressed copy first, and only then commits the activation event that
/// opts this run into checkpoint version 4. Nothing is dispatched, and live
/// routing still needs the host's served-model proof.
fn routing_activate(mut args: impl Iterator<Item = OsString>) -> Result<Response, Failure> {
    let mut policy_path = None;
    let mut rest = Vec::new();
    while let Some(arg) = args.next() {
        if arg.to_str() == Some("--policy") {
            assign(&mut policy_path, args.next())?;
        } else {
            rest.push(arg);
        }
    }
    let policy_path = policy_path.ok_or(USAGE)?;
    let binding = Binding::parse_run_dir(rest.into_iter())?;

    let source = read_artifact(&policy_path)?;
    let artifact = PolicyArtifact::parse(&source).map_err(preview_failure)?;

    let (store, state, context, format) = binding.bound()?;
    require_native_checkpoint(&state)?;
    let mut runtime = Runtime::open(store, context, format);
    let (revision, plan_digest) = {
        let snapshot = runtime.snapshot().map_err(|_| CHECKPOINT)?;
        let plan_digest = compile::plan_digest(snapshot.run().validated_plan()).map_err(|_| {
            status_refusal(
                ROUTING_PLAN_DIGEST,
                "the run plan could not be summarized for the activation",
            )
        })?;
        (snapshot.revision(), plan_digest)
    };
    if artifact.plan_digest() != plan_digest {
        return Err(RoutingFailure::refusal(
            RefusalClass::UnsupportedEdition,
            ROUTING_PLAN_MISMATCH,
            "the policy was compiled for a different plan",
            None,
        ));
    }

    if artifact.is_expired(now_unix_s()?) {
        return Err(expired_policy());
    }
    let digest = artifact.policy_digest().to_owned();
    // §6.4: the immutable artifact is archived before the journal names it. A
    // later journal refusal leaves an unreferenced artifact, which is inert.
    let artifact_name = archive_policy(&state, &source, &digest)?;
    let activation = RoutingActivation {
        policy_digest: digest.clone(),
        plan_digest: plan_digest.clone(),
        actor: "cli".to_owned(),
        evidence: artifact_name.clone(),
    };
    let committed = runtime
        .activate_routing(revision, activation)
        .map_err(routing_runtime_error)?;
    Ok(Response::Json(json!({
        "activated": true,
        "policy_digest": digest,
        "plan_digest": plan_digest,
        "revision": committed.revision,
        "artifact": format!("routing/{artifact_name}"),
    })))
}

/// `metatron routing reserve --policy POLICY --task TASK ...` (§6.3, §6.4).
///
/// Reserves one ready task under the run's already active policy. The frozen
/// route is chosen from the same artifact's preview; a slot the artifact does not
/// freeze is refused rather than inferred. Reservation, route marker and the
/// persistence acknowledgement publish in one journal transaction. No worker is
/// launched here.
fn routing_reserve(mut args: impl Iterator<Item = OsString>) -> Result<Response, Failure> {
    let (mut policy_path, mut task) = (None, None);
    let (mut intent, mut chain_index) = (RouteIntent::Primary, 0u8);
    let mut rest = Vec::new();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--policy") => assign(&mut policy_path, args.next())?,
            Some("--task") => {
                if task.is_some() {
                    return Err(USAGE.into());
                }
                task = Some(operand(args.next())?.into_string().map_err(|_| USAGE)?);
            }
            Some("--intent") => {
                let value = operand(args.next())?.into_string().map_err(|_| USAGE)?;
                intent = match value.as_str() {
                    "primary" => RouteIntent::Primary,
                    "fallback" => RouteIntent::Fallback,
                    "escalation" => RouteIntent::Escalation,
                    _ => return Err(USAGE.into()),
                };
            }
            Some("--index") => {
                let value = operand(args.next())?.into_string().map_err(|_| USAGE)?;
                chain_index = value.parse().map_err(|_| USAGE)?;
            }
            _ => rest.push(arg),
        }
    }
    let policy_path = policy_path.ok_or(USAGE)?;
    let task = task.ok_or(USAGE)?;
    let binding = Binding::parse_run_dir(rest.into_iter())?;

    let source = read_artifact(&policy_path)?;
    let artifact = PolicyArtifact::parse(&source).map_err(preview_failure)?;

    let (store, state, context, format) = binding.bound()?;
    require_native_checkpoint(&state)?;
    let mut runtime = Runtime::open(store, context, format);
    let (revision, active, route, provider, model) = {
        let snapshot = runtime.snapshot().map_err(|_| CHECKPOINT)?;
        let run = snapshot.run();
        let active = run.routing_policy_digest().ok_or_else(|| {
            RoutingFailure::refusal(
                RefusalClass::InvalidInput,
                ROUTING_ACTIVATION_REQUIRED,
                "the run has no active routing policy; activate one first",
                None,
            )
        })?;
        if active != artifact.policy_digest() {
            return Err(RoutingFailure::refusal(
                RefusalClass::InvalidInput,
                ROUTING_POLICY_MISMATCH,
                "the policy is not the run's active policy",
                None,
            ));
        }
        // The staging copy identifies the requested policy; only the run's
        // own digest-verified archive supplies the reservation decision.
        let report = verified_preview(&state, active, run.validated_plan())?;
        let wanted = preview_intent(intent);
        let decision = report
            .decisions()
            .iter()
            .find(|decision| {
                decision.task() == task
                    && decision.intent() == wanted
                    && decision.chain_index() == chain_index
            })
            .ok_or_else(|| {
                RoutingFailure::refusal(
                    RefusalClass::InvalidInput,
                    ROUTING_ROUTE_UNAVAILABLE,
                    "the policy freezes no matching route for this task",
                    Some(&task),
                )
            })?;
        let (provider, model) = (decision.provider().to_owned(), decision.model().to_owned());
        (
            snapshot.revision(),
            active.to_owned(),
            RouteBinding {
                intent,
                chain_index,
                provider: provider.clone(),
                model: model.clone(),
            },
            provider,
            model,
        )
    };

    let committed = runtime
        .reserve_routed(revision, &task, route)
        .map_err(routing_runtime_error)?;
    Ok(Response::Json(json!({
        "reserved": true,
        "policy_digest": active,
        "revision": committed.revision,
        "attempt": {
            "task": committed.value.attempt.task,
            "number": committed.value.attempt.number,
        },
        "intent": intent.as_str(),
        "chain_index": chain_index,
        "ref": {"provider": provider, "model": model},
    })))
}

fn verified_preview(
    state: &str,
    active: &str,
    plan: &ValidatedPlan,
) -> Result<preview::PreviewReport, Failure> {
    let dir = Path::new(state).join("routing");
    let archived = load_active_policy(&dir, active)
        .ok()
        .flatten()
        .ok_or_else(|| {
            status_refusal(
                compile::CODE_EVIDENCE_MISSING,
                "the run's archived policy is missing or cannot be verified",
            )
        })?;
    let report = archived
        .preview(plan, now_unix_s()?)
        .map_err(preview_failure)?;
    if report.expired() {
        return Err(expired_policy());
    }
    Ok(report)
}

fn preview_intent(intent: RouteIntent) -> preview::PreviewIntent {
    match intent {
        RouteIntent::Primary => preview::PreviewIntent::Primary,
        RouteIntent::Fallback => preview::PreviewIntent::Fallback,
        RouteIntent::Escalation => preview::PreviewIntent::Escalation,
    }
}

/// `metatron routing status --run-dir DIR ...`.
///
/// Reuses the existing checkpoint binding: the private run directory holds
/// `checkpoint.json`, and the run identity the journal was created with is the
/// same five-part binding `status` uses, so `--run-dir` replaces `--state` and
/// the other four flags are unchanged. The checkpoint is opened read-only
/// through [`Runtime`]; the archived policy is read from
/// `<run-dir>/routing/` (§6.4). Nothing is activated, written or launched.
fn routing_status(args: impl Iterator<Item = OsString>) -> Result<Response, Failure> {
    let binding = Binding::parse_run_dir(args)?;
    let (store, state, context, format) = binding.bound()?;
    require_native_checkpoint(&state)?;
    let snapshot = Runtime::open(store, context, format)
        .snapshot()
        .map_err(|_| CHECKPOINT)?;
    let run = snapshot.run();
    let now = now_unix_s()?;
    let dir = Path::new(&state).join("routing");
    let active = run.routing_policy_digest();
    let policy = match active {
        Some(digest) => activated_policy(dir, digest, now)?,
        None => archived_policy(dir, now)?,
    };
    Ok(Response::Json(json!({
        "run_id": run.context().run_id,
        "state": run.run_state(),
        "revision": snapshot.revision(),
        "ready": run.ready(),
        "active_policy_digest": active,
        "policy": policy,
    })))
}

/// The artifact the journal's activation names.
///
/// Once a run is activated the journal, not the directory, says which policy is
/// authoritative: only `policy-<digest>.json` for that digest is considered. A
/// missing artifact is reported as missing rather than substituted with another
/// archived file.
fn load_active_policy(dir: &Path, digest: &str) -> Result<Option<PolicyArtifact>, Failure> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => verify_policy_dir(&meta).map_err(|_| unreadable_archive())?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(unreadable_archive()),
    }
    let path = dir.join(format!("policy-{digest}.json"));
    let source = match read_bounded(&path, preview::MAX_ARTIFACT_BYTES) {
        Ok(source) => source,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(artifact_unreadable()),
    };
    let artifact = PolicyArtifact::parse(&source).map_err(preview_failure)?;
    if artifact.policy_digest() != digest {
        return Err(status_refusal(
            ROUTING_ARCHIVE_MISMATCH,
            "the archived artifact does not match the active policy digest",
        ));
    }
    Ok(Some(artifact))
}

fn activated_policy(dir: PathBuf, digest: &str, now_unix_s: u64) -> Result<Value, Failure> {
    let Some(artifact) = load_active_policy(&dir, digest)? else {
        return Ok(json!({"policy_digest": digest, "artifact_missing": true}));
    };
    Ok(json!({
        "policy_digest": artifact.policy_digest(),
        "valid_until_unix_s": artifact.valid_until_unix_s(),
        "expired": artifact.is_expired(now_unix_s),
    }))
}

/// The unique archived policy under `<run-dir>/routing/`, or `null`.
///
/// §6.4 content-addresses a policy artifact as `policy-<digest>.json`. A run
/// without one has no routing policy to report, which is reported as `null`
/// rather than guessed. Two are ambiguous in this slice because no activation
/// event exists that could name the authoritative digest, so status refuses to
/// choose. `preset-*`, `snapshot-*`, `overrides-*` and the Pro artifacts in the
/// same directory are not policies and are ignored.
fn archived_policy(dir: PathBuf, now_unix_s: u64) -> Result<Value, Failure> {
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Value::Null),
        Err(_) => return Err(unreadable_archive()),
    };
    let mut candidates = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| unreadable_archive())?;
        if entry.file_name().to_str().is_some_and(is_policy_artifact) {
            candidates.push(entry.path());
        }
    }
    candidates.sort();
    match candidates.as_slice() {
        [] => Ok(Value::Null),
        [policy] => {
            let source = read_bounded(policy, preview::MAX_ARTIFACT_BYTES)
                .map_err(|_| artifact_unreadable())?;
            let artifact = PolicyArtifact::parse(&source).map_err(preview_failure)?;
            Ok(json!({
                "policy_digest": artifact.policy_digest(),
                "valid_until_unix_s": artifact.valid_until_unix_s(),
                "expired": artifact.is_expired(now_unix_s),
            }))
        }
        _ => Err(status_refusal(
            POLICY_AMBIGUOUS,
            format!(
                "the run directory carries {} archived policies; status does not choose \
                 between them",
                candidates.len()
            ),
        )),
    }
}

/// §6.4's archived policy name: `policy-<64 lowercase hex>.json`.
fn is_policy_artifact(name: &str) -> bool {
    name.strip_prefix("policy-")
        .and_then(|rest| rest.strip_suffix(".json"))
        .is_some_and(|digest| {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
}

fn read_artifact(path: &Path) -> Result<String, Failure> {
    read_bounded(path, preview::MAX_ARTIFACT_BYTES).map_err(|_| artifact_unreadable())
}

fn artifact_unreadable() -> Failure {
    status_refusal(
        preview::CODE_INVALID,
        "the execution policy is not a readable bounded regular file",
    )
}

fn unreadable_archive() -> Failure {
    status_refusal(
        ARCHIVE_UNREADABLE,
        "the run directory's routing archive could not be read",
    )
}

fn status_refusal(code: &'static str, message: impl Into<String>) -> Failure {
    RoutingFailure::refusal(RefusalClass::for_code(code), code, message, None)
}

fn preview_failure(error: PreviewError) -> Failure {
    RoutingFailure::refusal(error.class(), error.code(), error.message(), None)
}

/// Publishes the §6.4 content-addressed artifact before the activation event.
///
/// The directory and file are owner-only, the write is one create-new file
/// followed by a rename, and an existing file is accepted only when it parses to
/// the same digest. A temp file from an interrupted run is left alone: the next
/// attempt uses its own process id.
fn archive_policy(state: &str, source: &str, digest: &str) -> Result<String, Failure> {
    let dir = Path::new(state).join("routing");
    ensure_policy_dir(&dir)?;
    let name = format!("policy-{digest}.json");
    let path = dir.join(&name);
    match fs::symlink_metadata(&path) {
        Ok(meta) => {
            if !meta.is_file() {
                return Err(archive_failed());
            }
            let existing = read_bounded(&path, preview::MAX_ARTIFACT_BYTES)
                .map_err(|_| artifact_unreadable())?;
            let artifact = PolicyArtifact::parse(&existing).map_err(preview_failure)?;
            if artifact.policy_digest() != digest {
                return Err(archive_failed());
            }
            return Ok(name);
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err(archive_failed()),
    }

    let temp = dir.join(format!(".policy-{digest}.{}.tmp", std::process::id()));
    let written = (|| -> io::Result<()> {
        let mut file = File::from(rustix::fs::open(
            &temp,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::from(0o600),
        )?);
        file.write_all(source.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temp, &path)?;
        File::open(&dir)?.sync_all()?;
        Ok(())
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temp);
        return Err(archive_failed());
    }
    Ok(name)
}

fn ensure_policy_dir(dir: &Path) -> Result<(), Failure> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => verify_policy_dir(&meta),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            rustix::fs::mkdir(dir, Mode::from(0o700)).map_err(|_| archive_failed())?;
            let meta = fs::symlink_metadata(dir).map_err(|_| archive_failed())?;
            verify_policy_dir(&meta)
        }
        Err(_) => Err(archive_failed()),
    }
}

fn verify_policy_dir(meta: &fs::Metadata) -> Result<(), Failure> {
    if !meta.is_dir()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o7777 != 0o700
    {
        return Err(archive_failed());
    }
    Ok(())
}

fn archive_failed() -> Failure {
    status_refusal(
        ROUTING_ARCHIVE_FAILED,
        "the policy artifact could not be published under the run directory",
    )
}

fn expired_policy() -> Failure {
    status_refusal(
        compile::CODE_POLICY_EXPIRED,
        "the routing policy has reached its validity deadline",
    )
}

/// Compilation and journal replay stay clock-free.
fn now_unix_s() -> Result<u64, Failure> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .map_err(|_| {
            status_refusal(
                CLOCK_UNAVAILABLE,
                "the system clock is before the Unix epoch, so no read time exists",
            )
        })
}

fn assign(slot: &mut Option<PathBuf>, arg: Option<OsString>) -> Result<(), Failure> {
    if slot.is_some() {
        return Err(USAGE.into());
    }
    *slot = Some(PathBuf::from(operand(arg)?));
    Ok(())
}

/// Reads one bounded regular file without following a final symlink or blocking
/// on a replaced FIFO, matching the plan loader's discipline.
fn read_bounded(path: &Path, max: usize) -> io::Result<String> {
    let max = u64::try_from(max).map_err(|_| io::ErrorKind::InvalidInput)?;
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let file = File::from(rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW,
        Mode::empty(),
    )?);
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > max {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut text = String::new();
    file.take(max + 1).read_to_string(&mut text)?;
    Ok(text)
}

fn operand(arg: Option<OsString>) -> Result<OsString, Error> {
    arg.filter(|value| {
        let bytes = value.as_encoded_bytes();
        !bytes.is_empty() && !bytes.starts_with(b"-")
    })
    .ok_or(USAGE)
}

fn load_plan(path: &Path) -> Result<ValidatedPlan, Error> {
    let opened = || -> io::Result<String> {
        if !fs::symlink_metadata(path)?.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // NONBLOCK also covers replacement with a FIFO between stat and open.
        let file = File::from(rustix::fs::open(
            path,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW,
            Mode::empty(),
        )?);
        let meta = file.metadata()?;
        if !meta.is_file() || meta.len() > MAX_PLAN_BYTES {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut text = String::new();
        file.take(MAX_PLAN_BYTES + 1).read_to_string(&mut text)?;
        Ok(text)
    };
    ValidatedPlan::parse(&opened().map_err(|_| INVALID_PLAN)?).map_err(|_| INVALID_PLAN)
}

struct Binding {
    source: PathBuf,
    repo: PathBuf,
    baseline: String,
    state: PathBuf,
    run_id: String,
}

impl Binding {
    fn parse(args: impl Iterator<Item = OsString>) -> Result<Self, Error> {
        Self::parse_with(args, "--state")
    }

    /// `routing status` names the same private directory `--run-dir` (§6.4).
    fn parse_run_dir(args: impl Iterator<Item = OsString>) -> Result<Self, Error> {
        Self::parse_with(args, "--run-dir")
    }

    fn parse_with(
        mut args: impl Iterator<Item = OsString>,
        directory_flag: &str,
    ) -> Result<Self, Error> {
        let (mut source, mut repo, mut baseline, mut state, mut run_id) =
            (None, None, None, None, None);
        while let Some(flag) = args.next() {
            let slot = match flag.to_str() {
                Some("--source") => &mut source,
                Some("--repo") => &mut repo,
                Some("--baseline") => &mut baseline,
                Some(flag) if flag == directory_flag => &mut state,
                Some("--run-id") => &mut run_id,
                _ => return Err(USAGE),
            };
            if slot.is_some() {
                return Err(USAGE);
            }
            *slot = Some(operand(args.next())?);
        }
        Ok(Self {
            source: source.ok_or(USAGE)?.into(),
            repo: repo.ok_or(USAGE)?.into(),
            baseline: baseline.ok_or(USAGE)?.into_string().map_err(|_| USAGE)?,
            state: state.ok_or(USAGE)?.into(),
            run_id: run_id.ok_or(USAGE)?.into_string().map_err(|_| USAGE)?,
        })
    }

    /// Revalidates the checkout and binds the private state directory.
    ///
    /// The run context and object format come from the same binding `init`
    /// created the checkpoint with, so a replayed read cannot be re-bound to a
    /// different actor. Nothing here writes.
    fn bound(&self) -> Result<(CheckpointStore, String, RunContext, ObjectFormat), Error> {
        let source = self.source.canonicalize().map_err(|_| GIT_BINDING)?;
        let repo = self.repo.canonicalize().map_err(|_| GIT_BINDING)?;
        let tree = Worktree::bind(&source, &repo, &self.baseline).map_err(|error| match error {
            metatron_git::Error::Dirty(_) => Error("worktree_dirty", "Assigned worktree is dirty."),
            _ => GIT_BINDING,
        })?;
        self.bind_state(&tree, &repo)
    }

    fn bind_state(
        &self,
        tree: &Worktree,
        repo: &Path,
    ) -> Result<(CheckpointStore, String, RunContext, ObjectFormat), Error> {
        let (store, state) = private_store(&self.state, tree)?;
        let context = RunContext {
            run_id: self.run_id.clone(),
            backend: format!("git-observer-v1:{}", tree.binding_id()),
            worktree: repo.to_str().ok_or(GIT_BINDING)?.to_owned(),
        };
        Ok((store, state, context, tree.object_format()))
    }

    fn run(self, plan: Option<ValidatedPlan>) -> Result<Value, Error> {
        let (store, state, context, format) = self.bound()?;

        if let Some(plan) = plan {
            if let Some(entry) = fs::read_dir(&state).map_err(|_| INVALID_STATE)?.next() {
                entry.map_err(|_| INVALID_STATE)?;
                return Err(STATE_NOT_EMPTY);
            }
            check_umask()?;
            // The store serializes creation and publishes without clobbering.
            Runtime::create(store, plan, context, format).map_err(runtime_error)?;
            return Ok(json!({"revision": 0}));
        }

        require_native_checkpoint(&state)?;
        let observer = json!([
            "metatron-mcp",
            state,
            "observer",
            context.run_id,
            context.backend,
            context.worktree,
            match format {
                ObjectFormat::Sha1 => "sha1",
                ObjectFormat::Sha256 => "sha256",
            },
        ]);
        let snapshot = Runtime::open(store, context, format)
            .snapshot()
            .map_err(|_| CHECKPOINT)?;
        let run = snapshot.run();
        Ok(json!({
            "revision": snapshot.revision(),
            "state": run.run_state(),
            "dispatches": run.dispatches(),
            "occupiedSlots": run.occupied_slots(),
            "unreconciledAttempts": run.unreconciled().len(),
            "ready": run.ready(),
            "observerCommand": observer,
        }))
    }
}

/// A native run publishes both files. Without the native lock, the directory
/// holds a legacy or foreign checkpoint; reject it untouched rather than letting
/// the store create a lock beside it.
fn require_native_checkpoint(state: &str) -> Result<(), Error> {
    for name in ["checkpoint.json", "checkpoint.lock"] {
        if !fs::symlink_metadata(Path::new(state).join(name)).is_ok_and(|meta| meta.is_file()) {
            return Err(CHECKPOINT);
        }
    }
    Ok(())
}

/// A umask that strips owner read or write would publish `0600` state files
/// without the access a later status needs, so init fails closed instead.
fn check_umask() -> Result<(), Error> {
    // Single-threaded and between file operations; restore before any write.
    let umask = rustix::process::umask(Mode::empty());
    rustix::process::umask(umask);
    if 0o600 & !umask.bits() != 0o600 {
        return Err(INVALID_UMASK);
    }
    Ok(())
}

fn private_store(path: &Path, tree: &Worktree) -> Result<(CheckpointStore, String), Error> {
    let leaf: PathBuf = path.components().collect();
    if leaf.components().any(|part| part == Component::ParentDir) {
        return Err(INVALID_STATE);
    }
    let meta = fs::symlink_metadata(&leaf).map_err(|_| INVALID_STATE)?;
    if !meta.is_dir()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o7777 != 0o700
    {
        return Err(INVALID_STATE);
    }
    // Pass the uncanonicalized leaf to the store's own symlink check.
    let store = CheckpointStore::new(&leaf).map_err(|_| INVALID_STATE)?;
    let canonical = leaf.canonicalize().map_err(|_| INVALID_STATE)?;
    if tree.contains_managed_path(&canonical) {
        return Err(INVALID_STATE);
    }
    Ok((
        store,
        canonical
            .into_os_string()
            .into_string()
            .map_err(|_| INVALID_STATE)?,
    ))
}

fn runtime_error(error: RuntimeError) -> Error {
    match error {
        RuntimeError::Store(StoreError::AlreadyExists) => STATE_NOT_EMPTY,
        RuntimeError::Store(StoreError::Conflict) => Error(
            "checkpoint_conflict",
            "The checkpoint changed. Preview the latest revision before continuing.",
        ),
        RuntimeError::Store(StoreError::DurabilityUncertain(_)) => Error(
            "durability_uncertain",
            "Publication may have occurred. Reread and reconcile; do not retry blindly.",
        ),
        RuntimeError::Store(StoreError::TooLarge) => {
            Error("checkpoint_limit", "Checkpoint capacity limit reached.")
        }
        RuntimeError::Lifecycle(_) | RuntimeError::FieldTooLarge => {
            Error("lifecycle_rejected", "Run or plan identity was rejected.")
        }
        _ => CHECKPOINT,
    }
}

/// Surfaces a journal refusal by its own stable code instead of collapsing every
/// lifecycle error into one Community refusal.
fn routing_runtime_error(error: RuntimeError) -> Failure {
    match error {
        RuntimeError::Lifecycle(refusal) => RoutingFailure::refusal(
            RefusalClass::for_code(refusal.code()),
            refusal.code(),
            refusal.to_string(),
            None,
        ),
        other => Failure::Community(runtime_error(other)),
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Seek, SeekFrom, Write},
        path::{Path, PathBuf},
        process::Command,
    };

    use super::*;

    fn example_plan() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../metatron/examples/feature.json")
    }

    /// The integration tests receive `CARGO_BIN_EXE_metatron`; a unit test does
    /// not, so fall back to the binary next to the test executable's `deps`.
    fn binary() -> PathBuf {
        if let Some(path) = option_env!("CARGO_BIN_EXE_metatron") {
            return PathBuf::from(path);
        }
        let mut path = std::env::current_exe().expect("test executable path");
        path.pop();
        if path.file_name().is_some_and(|name| name == "deps") {
            path.pop();
        }
        path.join("metatron")
    }

    fn read(mut file: std::fs::File) -> Vec<u8> {
        file.seek(SeekFrom::Start(0)).unwrap();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        bytes
    }

    /// Runs the public entry point with the process stdout and stderr
    /// redirected into temporary files.
    fn capture(args: Vec<OsString>) -> (ExitCode, Vec<u8>, Vec<u8>) {
        let out = tempfile::tempfile().unwrap();
        let err = tempfile::tempfile().unwrap();
        let saved_out = rustix::io::dup(rustix::stdio::stdout()).unwrap();
        let saved_err = rustix::io::dup(rustix::stdio::stderr()).unwrap();
        io::stdout().flush().unwrap();
        io::stderr().flush().unwrap();
        rustix::stdio::dup2_stdout(&out).unwrap();
        rustix::stdio::dup2_stderr(&err).unwrap();
        let code = run(args);
        io::stdout().flush().unwrap();
        io::stderr().flush().unwrap();
        rustix::stdio::dup2_stdout(&saved_out).unwrap();
        rustix::stdio::dup2_stderr(&saved_err).unwrap();
        (code, read(out), read(err))
    }

    fn spawn(args: &[OsString]) -> Option<(i32, Vec<u8>, Vec<u8>)> {
        let path = binary();
        if !path.is_file() {
            // `cargo test --lib` does not build the binary target. The contract
            // assertions below still run; the workspace test suite compares
            // byte-for-byte against the binary.
            return None;
        }
        let result = Command::new(path)
            .args(args)
            .output()
            .expect("run the metatron binary");
        Some((
            result.status.code().expect("normal exit status"),
            result.stdout,
            result.stderr,
        ))
    }

    #[test]
    fn public_entry_point_matches_the_binary() {
        let validate = vec![OsString::from("validate"), example_plan().into_os_string()];
        let mut governance = validate.clone();
        governance.push("--governance".into());
        let usage = Vec::new();

        let (code, stdout, stderr) = capture(validate.clone());
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(stdout, b"{\"valid\":true}\n");
        assert!(stderr.is_empty());

        let (code, stdout, stderr) = capture(governance.clone());
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(stderr.is_empty());
        let report: Value = serde_json::from_slice(&stdout).unwrap();
        assert_eq!(report["valid"], true);
        assert_eq!(report["governance"]["policy_version"], 1);
        assert!(report["governance"]["findings"].is_array());

        let (code, stdout, stderr) = capture(usage.clone());
        assert_eq!(code, ExitCode::from(2));
        assert!(stdout.is_empty());
        let error: Value = serde_json::from_slice(&stderr).unwrap();
        assert_eq!(error["error"]["code"], "usage");
        assert_eq!(error["error"]["message"], USAGE.1);

        for args in [validate, governance, usage] {
            let (code, stdout, stderr) = capture(args.clone());
            if let Some((status, binary_stdout, binary_stderr)) = spawn(&args) {
                assert_eq!(code, ExitCode::from(status as u8), "{args:?}");
                assert_eq!(stdout, binary_stdout, "{args:?}");
                assert_eq!(stderr, binary_stderr, "{args:?}");
            }
        }
    }
}
