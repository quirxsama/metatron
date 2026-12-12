//! A trusted-parent embedding of `metatron normal dispatch-wave|step|verify-join`.
//!
//! The Python parent owns the OpenCode host and the checkouts; this binary owns
//! the command. It runs the Community entry point in-process through
//! [`metatron_cli::run_with_host`] and answers the host seam with one synchronous
//! JSON line per call on standard output, reading exactly one bounded reply line
//! from standard input. Nothing here opens a socket, and no value the parent
//! sends is ever treated as a command: every request and reply is JSON data, and
//! the only identities that reach the journal are the ones the journal already
//! bound or that the operator supplies for a stage whose evidence is defined by
//! them.
//!
//! # Wire contract
//!
//! Both directions are private JSONL on the inherited standard streams. This
//! process writes `{"rpc":METHOD,...}\n`, flushes, and then reads exactly one
//! line of at most 256 KiB. A reply that is not a single JSON object with
//! `"ok": true` and exactly the expected fields is a refusal, and a refusal ends
//! the host conversation: the bridge writes one `{"error":{...}}` line to
//! standard error, refuses every later call without reading the stream again, and
//! lets the CLI turn that into its own refusal or operator need. Journal, exit
//! status and the CLI's own stderr refusal stay exactly the shipped binary's.
//!
//! The final standard-output line is the CLI's own response, byte for byte. It
//! is captured while the command runs so it can never interleave with an RPC
//! line, and it is handed to the parent only after the command returns.
//!
//! | RPC | request | reply |
//! | --- | --- | --- |
//! | `boundary` | `session,root,provider,model,run_id,task,bytes,sha256` | `root` |
//! | `create` | `session,root,provider,model` | `session,root,provider,model,busy,outcome` |
//! | `state` | `session` | `session,root,provider,model,busy,outcome` |
//! | `prompt` | `session,text` | `session,admission` |
//! | `report` | `session,root,head,base,run_id,task` | `session,head` |
//! | `integrate` | `session,root,head,base,run_id,task` | `integrator,head,evidence` |
//! | `verify` | `session,root,head,base,run_id,task` | `head,runner,reviewer,passed,accepted,check_evidence,review_evidence` (`integrator` is accepted and ignored) |
//! | `verify_join` | `root,head,parents` | `head,runner,reviewer,passed,accepted,check_evidence,review_evidence,integrator` |
//!
//! A `verify` reply may also carry `integrator`, because the trusted parent
//! reuses one evidence object for the per-file and the joint review; the bridge
//! ignores it. Every other unlisted field is refused.
//!
//! `outcome` is `null` or `completed|failed|stopped`; a busy session cannot also
//! carry an outcome. Only `opencode-go/deepseek-v4.1-flash` is admitted, both at
//! the boundary (before any reservation) and at create. There is no `set_model`
//! call and no recheck path: `normal recheck` is refused before anything runs.
//!
//! # What the bridge refuses to take from the parent
//!
//! The worker identity in a report is derived from the journal, not echoed: the
//! handle is `SessionId::for_attempt` of the journal's attempt and the actor is
//! the run's bound backend, which is exactly what reconciliation recorded when it
//! bound the session. The review role is derived from the task's own role
//! (`Oracle` reviews an Oracle task, `Sentinel` everything else). Only the
//! integrator, runner and reviewer names, and their evidence, cross as data, and
//! they must name three distinct actors, none of them the worker. Verification
//! carries exactly one check, named by the task's single declared check.

#![forbid(unsafe_code)]

use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    ffi::OsString,
    fs::File,
    io::{self, BufRead, Read, Seek, SeekFrom, Write},
    path::PathBuf,
    process::ExitCode,
};

use metatron_cli::{
    BoundaryRefusal, Candidate, JoinCandidate, JoinEvidence, NormalHost, run_with_host,
};
use metatron_core::{
    lifecycle::{
        CheckObservation, CheckOutcome, Integration, ReviewObservation, ReviewOutcome, RunContext,
        Usage, Verification, WorkerIdentity, WorkerReport,
    },
    plan::{Role, Task},
    prompt::PromptMetadata,
};
use metatron_host_opencode::{
    Admission, ExecutionOutcome, Host, HostError, ModelRef, Prompt, ReportedCost, SessionClock,
    SessionId, SessionSpec, SessionState,
};
use serde_json::{Value, json};

/// The largest reply line this process will read, in bytes.
const MAX_REPLY_BYTES: usize = 256 * 1024;
/// The largest captured CLI response this process will forward.
const MAX_RESPONSE_BYTES: u64 = 1024 * 1024;
/// The journal's bound evidence and identity cap (`metatron_core`).
const MAX_FIELD_BYTES: usize = 512;
/// Session, admission and provider identifiers.
const MAX_ID_BYTES: usize = 128;
/// One filesystem path, as `PATH_MAX`-adjacent practice.
const MAX_PATH_BYTES: usize = 4096;
/// A Git object id: 40 hex (SHA-1) or 64 hex (SHA-256).
const MAX_DIGEST_BYTES: usize = 64;

/// The only provider this bridge admits.
const PROVIDER: &str = "opencode-go";
/// The only model this bridge admits.
const MODEL: &str = "deepseek-v4.1-flash";

const BOUNDARY_KEYS: &[&str] = &["ok", "root"];
const SESSION_KEYS: &[&str] = &[
    "ok", "session", "root", "provider", "model", "busy", "outcome",
];
const PROMPT_KEYS: &[&str] = &["ok", "session", "admission"];
const REPORT_KEYS: &[&str] = &["ok", "session", "head"];
const INTEGRATE_KEYS: &[&str] = &["ok", "integrator", "head", "evidence"];
const VERIFY_KEYS: &[&str] = &[
    "ok",
    "head",
    "runner",
    "reviewer",
    "passed",
    "accepted",
    "check_evidence",
    "review_evidence",
];
/// The one field the trusted parent adds to a `verify` reply because its file
/// and joint evidence share a shape. Accepted and ignored.
const VERIFY_EXTRA: &[&str] = &["integrator"];
/// No reply may carry anything the contract does not name.
const NO_EXTRA: &[&str] = &[];
const JOIN_KEYS: &[&str] = &[
    "ok",
    "head",
    "runner",
    "reviewer",
    "passed",
    "accepted",
    "check_evidence",
    "review_evidence",
    "integrator",
];

/// One stable refusal. Both halves are static so no parent or worker text can
/// reach a diagnostic.
#[derive(Clone, Copy)]
struct Refusal {
    code: &'static str,
    message: &'static str,
}

impl Refusal {
    const fn new(code: &'static str, message: &'static str) -> Self {
        Self { code, message }
    }
}

const USAGE: Refusal = Refusal::new(
    "bridge.usage",
    "This bridge runs only `normal dispatch-wave`, `normal step` or `normal verify-join`.",
);
const NOT_PRIVATE: Refusal = Refusal::new(
    "bridge.not_private",
    "Expected private, non-terminal standard streams carrying the parent's JSONL protocol.",
);
const START: Refusal = Refusal::new(
    "bridge.start",
    "Could not isolate the command's standard output for this embedding.",
);
const WRITE: Refusal = Refusal::new(
    "bridge.write",
    "Could not deliver the host request to the parent.",
);
const STDIN_CLOSED: Refusal = Refusal::new(
    "bridge.stdin_closed",
    "The parent closed standard input before answering.",
);
const STDIN_BOUNDED: Refusal = Refusal::new(
    "bridge.stdin_bounded",
    "The parent's reply exceeded the 256 KiB line bound.",
);
const STDIN_ENCODING: Refusal = Refusal::new(
    "bridge.stdin_encoding",
    "The parent's reply was not UTF-8 text.",
);
const REPLY_JSON: Refusal = Refusal::new(
    "bridge.reply_json",
    "The parent's reply was not one JSON line.",
);
const REPLY_SHAPE: Refusal = Refusal::new(
    "bridge.reply_shape",
    "The parent's reply did not carry exactly the agreed fields and types.",
);
const REPLY_REFUSED: Refusal = Refusal::new(
    "bridge.reply_refused",
    "The parent did not affirm the request with `ok: true`.",
);
const MODEL_NOT_ALLOWED: Refusal = Refusal::new(
    "bridge.model_not_allowed",
    "Only opencode-go/deepseek-v4.1-flash may be addressed by this bridge.",
);
const SESSION_MISMATCH: Refusal = Refusal::new(
    "bridge.session_mismatch",
    "The parent answered for a different session than the one requested.",
);
const ROOT_MISMATCH: Refusal = Refusal::new(
    "bridge.root_mismatch",
    "The parent answered for a different checkout root than the one requested.",
);
const MODEL_MISMATCH: Refusal = Refusal::new(
    "bridge.model_mismatch",
    "The parent answered with a different provider or model than the one requested.",
);
const HEAD_MISMATCH: Refusal = Refusal::new(
    "bridge.head_mismatch",
    "The parent's observation names a different commit than the journal's candidate.",
);
const OUTCOME_SHAPE: Refusal = Refusal::new(
    "bridge.outcome_shape",
    "A busy session must have no terminal outcome, and an outcome must be one of completed, failed or stopped.",
);
const STATE_MISMATCH: Refusal = Refusal::new(
    "bridge.state_mismatch",
    "The session state disagrees with the identity recorded when this bridge created it.",
);
const ACTOR_CONFLICT: Refusal = Refusal::new(
    "bridge.actor_conflict",
    "Integrator, runner and reviewer must be distinct and none may be the worker.",
);
const CHECK_SHAPE: Refusal = Refusal::new(
    "bridge.check_shape",
    "This bridge records exactly one check, named by the task's single declared check.",
);
const CREATE_SHAPE: Refusal = Refusal::new(
    "bridge.create_shape",
    "This bridge carries no permission rules or agent override on create.",
);
const PROMPT_SHAPE: Refusal = Refusal::new(
    "bridge.prompt_shape",
    "This bridge carries the prompt text only.",
);
const OUTPUT: Refusal = Refusal::new(
    "bridge.output",
    "The command did not produce exactly one JSON response line.",
);
const OUTPUT_BOUNDED: Refusal = Refusal::new(
    "bridge.output_bounded",
    "The command's response exceeded the 1 MiB forwarding bound.",
);

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if !allowed(&args) {
        report(&USAGE);
        return ExitCode::from(2);
    }
    let bridge = match Bridge::start() {
        Ok(bridge) => bridge,
        Err(refusal) => {
            report(&refusal);
            return ExitCode::FAILURE;
        }
    };
    let code = run_with_host(args, &bridge);
    bridge.finish(code)
}

/// The command gate. Only the three host-bearing normal actions reach the
/// embedding; `normal recheck` and every other command are refused here, before
/// a checkpoint is opened.
fn allowed(args: &[OsString]) -> bool {
    matches!(
        args.first().and_then(|value| value.to_str()),
        Some("normal")
    ) && matches!(
        args.get(1).and_then(|value| value.to_str()),
        Some("dispatch-wave" | "step" | "verify-join")
    )
}

fn report(refusal: &Refusal) {
    let line = json!({
        "error": {"code": refusal.code, "message": refusal.message},
    });
    let Ok(text) = serde_json::to_string(&line) else {
        return;
    };
    let mut err = io::stderr().lock();
    let _ = err
        .write_all(text.as_bytes())
        .and_then(|()| err.write_all(b"\n"))
        .and_then(|()| err.flush());
}

/// The host seam, answered over the parent's private JSONL protocol.
struct Bridge {
    /// The original standard output, used for RPC requests and the final line.
    wire: File,
    /// The command's standard output, held until the command returns.
    capture: File,
    /// Sessions this process created, so a later state answer cannot be rebound.
    sessions: RefCell<BTreeMap<String, Session>>,
    /// The first refusal, once the protocol is no longer trustworthy. A
    /// reconciliation pass continues past a failed observation, so a refused or
    /// desynchronised exchange must not be followed by a second read.
    poisoned: Cell<Option<Refusal>>,
    /// Whether this process has already reported its own refusal.
    reported: Cell<bool>,
}

#[derive(Clone)]
struct Session {
    root: String,
    provider: String,
    model: String,
}

impl Bridge {
    /// Take the two standard streams and redirect the command's output.
    ///
    /// `dup` of the original descriptor happens first so an RPC channel exists
    /// independently of the redirection; the captured output is an anonymous
    /// memory file, so nothing is written to the filesystem and no temporary name
    /// can be raced.
    fn start() -> Result<Self, Refusal> {
        if rustix::termios::isatty(rustix::stdio::stdin())
            || rustix::termios::isatty(rustix::stdio::stdout())
        {
            return Err(NOT_PRIVATE);
        }
        let _ = io::stdout().flush();
        let wire = rustix::io::dup(rustix::stdio::stdout()).map_err(|_| START)?;
        let capture =
            rustix::fs::memfd_create(c"metatron-team-bridge", rustix::fs::MemfdFlags::CLOEXEC)
                .map_err(|_| START)?;
        rustix::stdio::dup2_stdout(&capture).map_err(|_| START)?;
        Ok(Self {
            wire: File::from(wire),
            capture: File::from(capture),
            sessions: RefCell::default(),
            poisoned: Cell::new(None),
            reported: Cell::new(false),
        })
    }

    /// Report the first bridge refusal once; later refusals of the same command
    /// are the same failure.
    fn announce(&self, refusal: Refusal) -> Refusal {
        if !self.reported.get() {
            self.reported.set(true);
            report(&refusal);
        }
        refusal
    }

    fn refused_host(&self, refusal: Refusal) -> HostError {
        self.announce(refusal);
        HostError::InvalidInput("the embedded host driver refused this request")
    }

    fn refused_boundary(&self, refusal: Refusal) -> BoundaryRefusal {
        self.announce(refusal);
        BoundaryRefusal
    }

    /// Restore the command's standard output and hand the parent its one
    /// response line.
    fn finish(&self, code: ExitCode) -> ExitCode {
        if rustix::stdio::dup2_stdout(&self.wire).is_err() {
            report(&START);
            return ExitCode::FAILURE;
        }
        let captured = match self.captured() {
            Ok(captured) => captured,
            Err(refusal) => {
                report(&refusal);
                return ExitCode::FAILURE;
            }
        };
        let Some(bytes) = captured else {
            // A successful command always answers with one JSON line; anything
            // else is a contract violation rather than an empty success.
            if code == ExitCode::SUCCESS {
                report(&OUTPUT);
                return ExitCode::FAILURE;
            }
            return code;
        };
        let mut wire = &self.wire;
        if wire.write_all(&bytes).and_then(|()| wire.flush()).is_err() {
            report(&WRITE);
            return ExitCode::FAILURE;
        }
        code
    }

    /// The captured output, only when it is exactly one JSON object line.
    fn captured(&self) -> Result<Option<Vec<u8>>, Refusal> {
        let mut capture = &self.capture;
        capture.seek(SeekFrom::Start(0)).map_err(|_| OUTPUT)?;
        let mut bytes = Vec::new();
        capture
            .take(MAX_RESPONSE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| OUTPUT)?;
        if bytes.len() as u64 > MAX_RESPONSE_BYTES {
            return Err(OUTPUT_BOUNDED);
        }
        if bytes.is_empty() {
            return Ok(None);
        }
        let body = bytes.strip_suffix(b"\n").ok_or(OUTPUT)?;
        if body.contains(&b'\n') || body.contains(&b'\r') {
            return Err(OUTPUT);
        }
        let value: Value = serde_json::from_slice(body).map_err(|_| OUTPUT)?;
        if !value.is_object() {
            return Err(OUTPUT);
        }
        Ok(Some(bytes))
    }

    /// One synchronous exchange: write the request, flush, read one reply.
    ///
    /// The first failure poisons the channel. A reconciliation pass reports a
    /// failed observation and moves on, so a second read after an overrun, a
    /// closed stream or a parent refusal would consume a line that is not the
    /// answer to its request.
    fn call(&self, request: Value, keys: &[&str]) -> Result<Value, Refusal> {
        self.call_extended(request, keys, NO_EXTRA)
    }

    fn call_extended(
        &self,
        request: Value,
        keys: &[&str],
        optional: &[&str],
    ) -> Result<Value, Refusal> {
        if let Some(refusal) = self.poisoned.get() {
            return Err(refusal);
        }
        let result = self.exchange(request, keys, optional);
        if let Err(refusal) = &result {
            self.poisoned.set(Some(*refusal));
        }
        result
    }

    fn exchange(&self, request: Value, keys: &[&str], optional: &[&str]) -> Result<Value, Refusal> {
        let line = serde_json::to_vec(&request).map_err(|_| WRITE)?;
        let mut wire = &self.wire;
        wire.write_all(&line)
            .and_then(|()| wire.write_all(b"\n"))
            .and_then(|()| wire.flush())
            .map_err(|_| WRITE)?;
        let reply = read_reply(&mut io::stdin().lock())?;
        let value: Value = serde_json::from_str(&reply).map_err(|_| REPLY_JSON)?;
        let Value::Object(fields) = &value else {
            return Err(REPLY_SHAPE);
        };
        if fields.len() < keys.len()
            || fields.len() > keys.len() + optional.len()
            || keys.iter().any(|key| !fields.contains_key(*key))
            || fields
                .keys()
                .any(|key| !keys.contains(&key.as_str()) && !optional.contains(&key.as_str()))
        {
            return Err(REPLY_SHAPE);
        }
        if fields.get("ok") != Some(&Value::Bool(true)) {
            return Err(REPLY_REFUSED);
        }
        Ok(value)
    }

    /// `boundary`: the parent establishes the effective root for this exact
    /// session, task and prompt, and echoes it.
    fn rpc_boundary(
        &self,
        context: &RunContext,
        task: &Task,
        spec: &SessionSpec,
        prompt: &PromptMetadata,
    ) -> Result<PathBuf, Refusal> {
        require_model(&spec.model)?;
        require_path(&spec.directory)?;
        let request = json!({
            "rpc": "boundary",
            "session": spec.id.as_str(),
            "root": spec.directory,
            "provider": spec.model.provider_id,
            "model": spec.model.id,
            "run_id": context.run_id,
            "task": task,
            "bytes": prompt.bytes,
            "sha256": prompt.sha256,
        });
        let reply = self.call(request, BOUNDARY_KEYS)?;
        let root = ident(&reply, "root", MAX_PATH_BYTES)?;
        if root != spec.directory {
            return Err(ROOT_MISMATCH);
        }
        Ok(PathBuf::from(root))
    }

    /// `create`: the parent creates exactly the requested session in exactly the
    /// requested checkout on exactly the requested model.
    fn rpc_create(&self, spec: &SessionSpec) -> Result<SessionState, Refusal> {
        require_model(&spec.model)?;
        require_path(&spec.directory)?;
        if !spec.permissions.is_empty() || spec.agent.is_some() {
            return Err(CREATE_SHAPE);
        }
        let request = json!({
            "rpc": "create",
            "session": spec.id.as_str(),
            "root": spec.directory,
            "provider": spec.model.provider_id,
            "model": spec.model.id,
        });
        let reply = self.call(request, SESSION_KEYS)?;
        let session = ident(&reply, "session", MAX_ID_BYTES)?;
        if session != spec.id.as_str() {
            return Err(SESSION_MISMATCH);
        }
        let root = ident(&reply, "root", MAX_PATH_BYTES)?;
        if root != spec.directory {
            return Err(ROOT_MISMATCH);
        }
        let provider = ident(&reply, "provider", MAX_ID_BYTES)?;
        let model = ident(&reply, "model", MAX_ID_BYTES)?;
        if provider != spec.model.provider_id || model != spec.model.id {
            return Err(MODEL_MISMATCH);
        }
        let busy = flag(&reply, "busy")?;
        let outcome = reported_outcome(&reply)?;
        if busy && outcome.is_some() {
            return Err(OUTCOME_SHAPE);
        }
        self.sessions.borrow_mut().insert(
            session.to_owned(),
            Session {
                root: root.to_owned(),
                provider: provider.to_owned(),
                model: model.to_owned(),
            },
        );
        Ok(SessionState {
            id: session.to_owned(),
            directory: Some(root.to_owned()),
            model: Some(ModelRef::new(provider, model)),
            cost: ReportedCost::Unavailable,
            tokens: None,
            project_id: None,
            outcome,
            time: clock(busy),
        })
    }

    /// `state`: reconciliation truth for one session. A session this process
    /// created is pinned to its creation identity; a session from an earlier
    /// invocation still has to name this bridge's one route and an absolute root,
    /// and the conductor re-checks the root against the journal's worktree.
    fn rpc_state(&self, session: &SessionId) -> Result<SessionState, Refusal> {
        let request = json!({"rpc": "state", "session": session.as_str()});
        let reply = self.call(request, SESSION_KEYS)?;
        let id = ident(&reply, "session", MAX_ID_BYTES)?;
        if id != session.as_str() {
            return Err(SESSION_MISMATCH);
        }
        let root = ident(&reply, "root", MAX_PATH_BYTES)?;
        require_path(root)?;
        let provider = ident(&reply, "provider", MAX_ID_BYTES)?;
        let model = ident(&reply, "model", MAX_ID_BYTES)?;
        let known = self.sessions.borrow();
        match known.get(id) {
            Some(record) => {
                if record.root != root || record.provider != provider || record.model != model {
                    return Err(STATE_MISMATCH);
                }
            }
            None => {
                if provider != PROVIDER || model != MODEL {
                    return Err(MODEL_NOT_ALLOWED);
                }
            }
        }
        drop(known);
        let busy = flag(&reply, "busy")?;
        let outcome = reported_outcome(&reply)?;
        if busy && outcome.is_some() {
            return Err(OUTCOME_SHAPE);
        }
        Ok(SessionState {
            id: id.to_owned(),
            directory: Some(root.to_owned()),
            model: Some(ModelRef::new(provider, model)),
            cost: ReportedCost::Unavailable,
            tokens: None,
            project_id: None,
            outcome,
            time: clock(busy),
        })
    }

    /// `prompt`: one admission for the exact prepared text.
    fn rpc_prompt(&self, session: &SessionId, prompt: &Prompt) -> Result<Admission, Refusal> {
        if prompt.delivery.is_some()
            || prompt.resume.is_some()
            || prompt.id.is_some()
            || prompt.metadata.is_some()
        {
            return Err(PROMPT_SHAPE);
        }
        let request = json!({
            "rpc": "prompt",
            "session": session.as_str(),
            "text": prompt.text,
        });
        let reply = self.call(request, PROMPT_KEYS)?;
        let id = ident(&reply, "session", MAX_ID_BYTES)?;
        if id != session.as_str() {
            return Err(SESSION_MISMATCH);
        }
        let admission = ident(&reply, "admission", MAX_ID_BYTES)?;
        Ok(Admission {
            id: admission.to_owned(),
            session_id: Some(session.to_string()),
            seq: None,
        })
    }

    /// `report`: the parent observed this exact session at this exact commit and
    /// has quiesced it. The worker identity is the journal's, not the parent's.
    fn rpc_report(
        &self,
        candidate: &Candidate<'_>,
    ) -> Result<(WorkerIdentity, WorkerReport), Refusal> {
        let session = SessionId::for_attempt(candidate.attempt);
        let request = json!({
            "rpc": "report",
            "session": session.as_str(),
            "root": candidate.context.worktree,
            "head": candidate.head.as_str(),
            "base": candidate.base.as_str(),
            "run_id": candidate.context.run_id,
            "task": candidate.task,
        });
        let reply = self.call(request, REPORT_KEYS)?;
        let echoed = ident(&reply, "session", MAX_ID_BYTES)?;
        if echoed != session.as_str() {
            return Err(SESSION_MISMATCH);
        }
        let head = ident(&reply, "head", MAX_DIGEST_BYTES)?;
        if head != candidate.head.as_str() {
            return Err(HEAD_MISMATCH);
        }
        let worker = WorkerIdentity {
            handle: session.to_string(),
            actor: candidate.context.backend.clone(),
        };
        Ok((
            worker.clone(),
            WorkerReport {
                attempt: candidate.attempt.clone(),
                worker,
                artifact: candidate.head.as_str().to_owned(),
                usage: Usage::Unknown,
            },
        ))
    }

    /// `integrate`: an independent integrator selected this exact commit.
    fn rpc_integrate(&self, candidate: &Candidate<'_>) -> Result<Integration, Refusal> {
        let session = SessionId::for_attempt(candidate.attempt);
        let request = json!({
            "rpc": "integrate",
            "session": session.as_str(),
            "root": candidate.context.worktree,
            "head": candidate.head.as_str(),
            "base": candidate.base.as_str(),
            "run_id": candidate.context.run_id,
            "task": candidate.task,
        });
        let reply = self.call(request, INTEGRATE_KEYS)?;
        let head = ident(&reply, "head", MAX_DIGEST_BYTES)?;
        if head != candidate.head.as_str() {
            return Err(HEAD_MISMATCH);
        }
        let integrator = ident(&reply, "integrator", MAX_FIELD_BYTES)?;
        let evidence = evidence(&reply, "evidence")?;
        if integrator == candidate.context.backend {
            return Err(ACTOR_CONFLICT);
        }
        Ok(Integration {
            attempt: candidate.attempt.clone(),
            candidate: candidate.head.as_str().to_owned(),
            artifact: candidate.head.clone(),
            integrator: integrator.to_owned(),
            evidence: evidence.to_owned(),
        })
    }

    /// `verify`: one named acceptance check plus one independent review, both
    /// attributed to `head`, with the reviewer role derived from the task.
    fn rpc_verify(&self, candidate: &Candidate<'_>) -> Result<Verification, Refusal> {
        // A plan this bridge cannot express never reaches the parent.
        let [name] = candidate.task.checks.as_slice() else {
            return Err(CHECK_SHAPE);
        };
        let session = SessionId::for_attempt(candidate.attempt);
        let request = json!({
            "rpc": "verify",
            "session": session.as_str(),
            "root": candidate.context.worktree,
            "head": candidate.head.as_str(),
            "base": candidate.base.as_str(),
            "run_id": candidate.context.run_id,
            "task": candidate.task,
        });
        let reply = self.call_extended(request, VERIFY_KEYS, VERIFY_EXTRA)?;
        let head = ident(&reply, "head", MAX_DIGEST_BYTES)?;
        if head != candidate.head.as_str() {
            return Err(HEAD_MISMATCH);
        }
        let runner = ident(&reply, "runner", MAX_FIELD_BYTES)?;
        let reviewer = ident(&reply, "reviewer", MAX_FIELD_BYTES)?;
        if runner == reviewer
            || runner == candidate.context.backend
            || reviewer == candidate.context.backend
        {
            return Err(ACTOR_CONFLICT);
        }
        let passed = flag(&reply, "passed")?;
        let accepted = flag(&reply, "accepted")?;
        let check_evidence = evidence(&reply, "check_evidence")?;
        let review_evidence = evidence(&reply, "review_evidence")?;
        let role = match candidate.task.role {
            Role::Oracle => Role::Oracle,
            _ => Role::Sentinel,
        };
        Ok(Verification {
            attempt: candidate.attempt.clone(),
            checks: vec![CheckObservation {
                attempt: candidate.attempt.clone(),
                artifact: candidate.head.clone(),
                name: name.clone(),
                runner: runner.to_owned(),
                outcome: if passed {
                    CheckOutcome::Passed
                } else {
                    CheckOutcome::Failed
                },
                evidence: check_evidence.to_owned(),
            }],
            review: ReviewObservation {
                attempt: candidate.attempt.clone(),
                artifact: candidate.head.clone(),
                reviewer: reviewer.to_owned(),
                role,
                outcome: if accepted {
                    ReviewOutcome::Accepted
                } else {
                    ReviewOutcome::Rejected
                },
                evidence: review_evidence.to_owned(),
            },
        })
    }

    /// `verify_join`: the operator suite and an independent review for the exact
    /// merge the CLI inspected, with three distinct actors.
    fn rpc_join(&self, candidate: &JoinCandidate<'_>) -> Result<JoinEvidence, Refusal> {
        let root = candidate.root.to_str().ok_or(ROOT_MISMATCH)?;
        let parents: Vec<&str> = candidate
            .parents
            .iter()
            .map(|parent| parent.as_str())
            .collect();
        let request = json!({
            "rpc": "verify_join",
            "root": root,
            "head": candidate.head.as_str(),
            "parents": parents,
        });
        let reply = self.call(request, JOIN_KEYS)?;
        let head = ident(&reply, "head", MAX_DIGEST_BYTES)?;
        if head != candidate.head.as_str() {
            return Err(HEAD_MISMATCH);
        }
        let integrator = ident(&reply, "integrator", MAX_FIELD_BYTES)?;
        let runner = ident(&reply, "runner", MAX_FIELD_BYTES)?;
        let reviewer = ident(&reply, "reviewer", MAX_FIELD_BYTES)?;
        if integrator == runner || integrator == reviewer || runner == reviewer {
            return Err(ACTOR_CONFLICT);
        }
        let passed = flag(&reply, "passed")?;
        let accepted = flag(&reply, "accepted")?;
        let check_evidence = evidence(&reply, "check_evidence")?;
        let review_evidence = evidence(&reply, "review_evidence")?;
        Ok(JoinEvidence {
            artifact: candidate.head.clone(),
            integrator: integrator.to_owned(),
            runner: runner.to_owned(),
            check: if passed {
                CheckOutcome::Passed
            } else {
                CheckOutcome::Failed
            },
            check_evidence: check_evidence.to_owned(),
            reviewer: reviewer.to_owned(),
            role: Role::Sentinel,
            review: if accepted {
                ReviewOutcome::Accepted
            } else {
                ReviewOutcome::Rejected
            },
            review_evidence: review_evidence.to_owned(),
        })
    }
}

impl Host for Bridge {
    fn create_session(&self, spec: &SessionSpec) -> Result<SessionState, HostError> {
        self.rpc_create(spec)
            .map_err(|refusal| self.refused_host(refusal))
    }

    /// Never called by these commands, and never forwarded: the model travels on
    /// create.
    fn set_model(&self, _: &SessionId, _: &ModelRef) -> Result<(), HostError> {
        Err(self.refused_host(Refusal::new(
            "bridge.set_model",
            "This bridge never switches a session model.",
        )))
    }

    fn prompt(&self, session: &SessionId, prompt: &Prompt) -> Result<Admission, HostError> {
        self.rpc_prompt(session, prompt)
            .map_err(|refusal| self.refused_host(refusal))
    }

    fn state(&self, session: &SessionId) -> Result<SessionState, HostError> {
        self.rpc_state(session)
            .map_err(|refusal| self.refused_host(refusal))
    }
}

impl NormalHost for Bridge {
    fn check_boundary(
        &self,
        context: &RunContext,
        task: &Task,
        spec: &SessionSpec,
        prompt: &PromptMetadata,
    ) -> Result<PathBuf, BoundaryRefusal> {
        self.rpc_boundary(context, task, spec, prompt)
            .map_err(|refusal| self.refused_boundary(refusal))
    }

    fn worker_report(
        &self,
        candidate: &Candidate<'_>,
    ) -> Result<(WorkerIdentity, WorkerReport), BoundaryRefusal> {
        self.rpc_report(candidate)
            .map_err(|refusal| self.refused_boundary(refusal))
    }

    fn integration(&self, candidate: &Candidate<'_>) -> Result<Integration, BoundaryRefusal> {
        self.rpc_integrate(candidate)
            .map_err(|refusal| self.refused_boundary(refusal))
    }

    fn verification(&self, candidate: &Candidate<'_>) -> Result<Verification, BoundaryRefusal> {
        self.rpc_verify(candidate)
            .map_err(|refusal| self.refused_boundary(refusal))
    }

    fn verify_join(&self, candidate: &JoinCandidate<'_>) -> Result<JoinEvidence, BoundaryRefusal> {
        self.rpc_join(candidate)
            .map_err(|refusal| self.refused_boundary(refusal))
    }
}

fn require_model(model: &ModelRef) -> Result<(), Refusal> {
    if model.provider_id == PROVIDER && model.id == MODEL {
        Ok(())
    } else {
        Err(MODEL_NOT_ALLOWED)
    }
}

fn require_path(path: &(impl AsRef<str> + ?Sized)) -> Result<(), Refusal> {
    let path = path.as_ref();
    if path.is_empty() || path.len() > MAX_PATH_BYTES || path.contains('\0') {
        return Err(REPLY_SHAPE);
    }
    Ok(())
}

/// A trimmed bounded identifier or path; surrounding whitespace is refused so a
/// name cannot hide a second spelling of itself.
fn ident<'a>(reply: &'a Value, key: &'static str, max: usize) -> Result<&'a str, Refusal> {
    match reply.get(key) {
        Some(Value::String(text))
            if !text.is_empty() && text.len() <= max && text.trim() == text =>
        {
            Ok(text)
        }
        _ => Err(REPLY_SHAPE),
    }
}

/// Evidence is data, never a command: it must be non-blank and within the
/// journal's bound, and whitespace inside or around it is ordinary text.
fn evidence<'a>(reply: &'a Value, key: &'static str) -> Result<&'a str, Refusal> {
    match reply.get(key) {
        Some(Value::String(text)) if text.len() <= MAX_FIELD_BYTES && !text.trim().is_empty() => {
            Ok(text)
        }
        _ => Err(REPLY_SHAPE),
    }
}

fn flag(reply: &Value, key: &'static str) -> Result<bool, Refusal> {
    match reply.get(key) {
        Some(Value::Bool(value)) => Ok(*value),
        _ => Err(REPLY_SHAPE),
    }
}

fn reported_outcome(reply: &Value) -> Result<Option<ExecutionOutcome>, Refusal> {
    match reply.get("outcome") {
        Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => match text.as_str() {
            "completed" => Ok(Some(ExecutionOutcome::Succeeded)),
            "failed" => Ok(Some(ExecutionOutcome::Failed)),
            "stopped" => Ok(Some(ExecutionOutcome::Interrupted)),
            _ => Err(OUTCOME_SHAPE),
        },
        _ => Err(OUTCOME_SHAPE),
    }
}

/// A busy session must look live to reconciliation; a settled one must look
/// idle, so the host contract's stale-idle rule can confirm the outcome.
fn clock(busy: bool) -> SessionClock {
    if busy {
        SessionClock {
            created: Some(1),
            updated: Some(2),
            busy: Some(2),
            idle: None,
        }
    } else {
        SessionClock {
            created: Some(1),
            updated: Some(2),
            busy: None,
            idle: Some(2),
        }
    }
}

/// One bounded UTF-8 line, without its terminator.
fn read_reply(reader: &mut impl BufRead) -> Result<String, Refusal> {
    let mut line = Vec::new();
    loop {
        let (consumed, complete) = {
            let chunk = reader.fill_buf().map_err(|_| STDIN_CLOSED)?;
            if chunk.is_empty() {
                return Err(STDIN_CLOSED);
            }
            match chunk.iter().position(|byte| *byte == b'\n') {
                Some(index) => {
                    if line.len() + index > MAX_REPLY_BYTES {
                        return Err(STDIN_BOUNDED);
                    }
                    line.extend_from_slice(&chunk[..index]);
                    (index + 1, true)
                }
                None => {
                    if line.len() + chunk.len() > MAX_REPLY_BYTES {
                        return Err(STDIN_BOUNDED);
                    }
                    line.extend_from_slice(chunk);
                    (chunk.len(), false)
                }
            }
        };
        reader.consume(consumed);
        if complete {
            break;
        }
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    String::from_utf8(line).map_err(|_| STDIN_ENCODING)
}
