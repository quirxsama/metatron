//! One real turn against a running `opencode serve`, for smoke testing.
//!
//! **This spends a small amount of real model usage.** It creates a session,
//! sends exactly one prompt, waits for a terminal event or a 120-second
//! deadline, and always deletes the session it created.
//!
//! ```text
//! OPENCODE_SERVER_PASSWORD=... \
//!   cargo run --offline --example live_smoke -p metatron-host-opencode
//! ```
//!
//! Environment:
//!
//! | Variable | Default |
//! |---|---|
//! | `OPENCODE_URL` | `http://127.0.0.1:4779` |
//! | `OPENCODE_SERVER_PASSWORD` | required |
//! | `METATRON_SMOKE_TAG` | `smoke` |
//! | `METATRON_SMOKE_MODEL` | `opencode-go/deepseek-v4.1-flash` (`providerID/id`) |
//! | `METATRON_SMOKE_PROMPT` | `Reply with the single word OK and nothing else.` |
//!
//! Output: one `info:` line, one compact JSON summary line, then
//! `delete: ok|failed`. Exit 0 only when a terminal event was observed and the
//! session was deleted; otherwise exit 1 with the typed error on stderr.
//!
//! Summary keys: `session_id`, `terminal_kind`, `outcome`, `confirmed_idle`,
//! `tokens` (object or `null`), `advisory_cost` (number or `null`; advisory only,
//! never actual spend), `events`, `duplicates`, `requires_sse_content_type` and
//! `deleted`. `requires_sse_content_type` is always `true`: the client refuses a
//! stream response whose content type is not `text/event-stream`, so reaching the
//! summary proves the host answered correctly.
//!
//! The session is created in the current working directory with an all-`allow`
//! permission ruleset, matching the probe's unattended worker; it applies to this
//! throwaway session only. If the run fails before the session exists (bad
//! environment, unreachable host, rejected create) there is nothing to delete and
//! no summary is printed.
//!
//! The event worker can outlive the deadline: it blocks in a read with no
//! per-read deadline, so `main` returns and the process exit stops it. That is
//! the documented cancellation model for the crate.

#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use metatron_host_opencode::{
    EventKind, ExecutionOutcome, HostError, HostEvent, HostInfo, ModelRef, OpenCodeHost,
    PermissionRule, Prompt, SessionId, SessionSpec, SessionState,
};
use serde_json::{Value, json};

const DEFAULT_URL: &str = "http://127.0.0.1:4779";
const DEFAULT_TAG: &str = "smoke";
const DEFAULT_MODEL: &str = "opencode-go/deepseek-v4.1-flash";
const DEFAULT_PROMPT: &str = "Reply with the single word OK and nothing else.";
const DEADLINE: Duration = Duration::from_secs(120);
const RECONCILE_WINDOW: Duration = Duration::from_secs(5);
const RECONCILE_STEP: Duration = Duration::from_millis(250);

type AnyError = Box<dyn std::error::Error>;

fn main() -> std::process::ExitCode {
    match run() {
        Ok(true) => std::process::ExitCode::SUCCESS,
        Ok(false) => std::process::ExitCode::FAILURE,
        Err(error) => {
            eprintln!("error: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<bool, AnyError> {
    let config = Config::from_env()?;
    let host = OpenCodeHost::connect(&config.url, &config.password)?;
    println!("info: {}", info_json(host.info()));

    let session = SessionId::derive(&["live_smoke", &config.tag]);
    let directory = std::env::current_dir()?.display().to_string();
    let spec = SessionSpec::new(
        session.clone(),
        directory,
        config.model.clone(),
        vec![PermissionRule::allow_all()],
    );
    host.create_session(&spec)?;

    let mut observation = Observation::default();
    let flow = drive(&host, &config, &session, &mut observation);
    reconcile(&host, &session, &mut observation);

    // Delete on every path that has a session, including a failed turn.
    let deletion = host.delete_session(&session);
    observation.deleted = deletion.is_ok();
    println!("{}", summary(&session, &observation));
    println!(
        "delete: {}",
        if observation.deleted { "ok" } else { "failed" }
    );

    if let Err(error) = flow {
        eprintln!("error: {error}");
        return Ok(false);
    }
    if let Err(error) = deletion {
        eprintln!("error: {error}");
        return Ok(false);
    }
    if observation.outcome.is_none() {
        eprintln!("error: no terminal event within the {DEADLINE:?} deadline");
        return Ok(false);
    }
    Ok(true)
}

struct Config {
    url: String,
    password: String,
    tag: String,
    prompt: String,
    model: ModelRef,
}

impl Config {
    fn from_env() -> Result<Self, AnyError> {
        let url = env_or("OPENCODE_URL", DEFAULT_URL);
        let tag = env_or("METATRON_SMOKE_TAG", DEFAULT_TAG);
        let prompt = env_or("METATRON_SMOKE_PROMPT", DEFAULT_PROMPT);
        let model = parse_model(&env_or("METATRON_SMOKE_MODEL", DEFAULT_MODEL))?;
        let password = match std::env::var("OPENCODE_SERVER_PASSWORD") {
            Ok(value) if !value.is_empty() => value,
            _ => return Err("OPENCODE_SERVER_PASSWORD is not set or empty".into()),
        };
        Ok(Self {
            url,
            password,
            tag,
            prompt,
            model,
        })
    }
}

#[derive(Default)]
struct Observation {
    terminal_kind: Option<String>,
    outcome: Option<ExecutionOutcome>,
    events: u64,
    duplicates: u64,
    state: Option<SessionState>,
    deleted: bool,
}

fn drive(
    host: &OpenCodeHost,
    config: &Config,
    session: &SessionId,
    observation: &mut Observation,
) -> Result<(), AnyError> {
    // Exercise the session-scoped model switch as well: its response shape was
    // never probed, so a live run is the only check of that endpoint. The model
    // is already set at create; switching to the same reference is harmless.
    host.set_model(session, &config.model)?;
    let stream = host.stream(session)?;
    let (sender, receiver) = mpsc::channel::<Result<HostEvent, HostError>>();
    let stop = Arc::new(AtomicBool::new(false));
    let delivered = Arc::new(AtomicU64::new(0));
    let duplicates = Arc::new(AtomicU64::new(0));

    {
        let stop = Arc::clone(&stop);
        let delivered = Arc::clone(&delivered);
        let duplicates = Arc::clone(&duplicates);
        thread::spawn(move || {
            let mut stream = stream;
            // `while let Some(item) = stream.next()` would borrow the stream for
            // the whole loop, and the worker has to publish
            // `duplicates_suppressed()` between iterations.
            #[allow(clippy::while_let_loop)]
            loop {
                let Some(item) = stream.next() else { break };
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let terminal = match &item {
                    Ok(event) => {
                        delivered.fetch_add(1, Ordering::Relaxed);
                        event.outcome().is_some()
                    }
                    Err(_) => false,
                };
                duplicates.store(stream.duplicates_suppressed(), Ordering::Relaxed);
                if sender.send(item).is_err() {
                    break;
                }
                if terminal {
                    break;
                }
            }
            duplicates.store(stream.duplicates_suppressed(), Ordering::Relaxed);
        });
    }

    let result = prompt_and_wait(host, config, session, &receiver, observation);

    stop.store(true, Ordering::Relaxed);
    observation.events = delivered.load(Ordering::Relaxed);
    observation.duplicates = duplicates.load(Ordering::Relaxed);
    result
}

fn prompt_and_wait(
    host: &OpenCodeHost,
    config: &Config,
    session: &SessionId,
    receiver: &mpsc::Receiver<Result<HostEvent, HostError>>,
    observation: &mut Observation,
) -> Result<(), AnyError> {
    let _admitted = host.prompt(session, &Prompt::text(config.prompt.clone()))?;
    let deadline = Instant::now() + DEADLINE;
    while Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match receiver.recv_timeout(remaining) {
            Ok(Ok(event)) => {
                if let Some(outcome) = event.outcome() {
                    observation.terminal_kind = Some(kind_name(&event.kind));
                    observation.outcome = Some(outcome);
                    return Ok(());
                }
            }
            Ok(Err(error)) => return Err(Box::new(error)),
            Err(mpsc::RecvTimeoutError::Timeout | mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(())
}

/// Poll the session briefly so a terminal event is not read as "idle" before the
/// host has recorded the idle timestamp.
fn reconcile(host: &OpenCodeHost, session: &SessionId, observation: &mut Observation) {
    let deadline = Instant::now() + RECONCILE_WINDOW;
    loop {
        match host.state(session) {
            Ok(state) => {
                let idle = state.is_idle();
                observation.state = Some(state);
                if idle {
                    break;
                }
            }
            Err(error) => {
                eprintln!("warn: state: {error}");
                return;
            }
        }
        if Instant::now() >= deadline {
            break;
        }
        thread::sleep(RECONCILE_STEP);
    }
}

fn summary(session: &SessionId, observation: &Observation) -> Value {
    let tokens = observation
        .state
        .as_ref()
        .and_then(|state| state.tokens)
        .map(|tokens| {
            json!({
                "input": tokens.input,
                "output": tokens.output,
                "reasoning": tokens.reasoning,
                "cache_read": tokens.cache_read,
                "cache_write": tokens.cache_write,
            })
        });
    let confirmed_idle = observation
        .state
        .as_ref()
        .is_some_and(SessionState::is_idle);
    let advisory_cost = observation
        .state
        .as_ref()
        .and_then(|state| state.cost.advisory_amount());

    json!({
        "session_id": session.as_str(),
        "terminal_kind": observation.terminal_kind.as_deref(),
        "outcome": observation.outcome.as_ref().map(ExecutionOutcome::as_str),
        "confirmed_idle": confirmed_idle,
        "tokens": tokens,
        "advisory_cost": advisory_cost,
        "events": observation.events,
        "duplicates": observation.duplicates,
        "requires_sse_content_type": true,
        "deleted": observation.deleted,
    })
}

fn info_json(info: &HostInfo) -> Value {
    json!({
        "version": info.version.as_str(),
        "pid": info.pid,
        "hostname": info.hostname.as_deref(),
        "capabilities": info.capabilities.keys().map(String::as_str).collect::<Vec<_>>(),
    })
}

fn kind_name(kind: &EventKind) -> String {
    match kind {
        EventKind::ExecutionStarted => "session.execution.started",
        EventKind::ExecutionSucceeded => "session.execution.succeeded",
        EventKind::ExecutionFailed => "session.execution.failed",
        EventKind::ExecutionInterrupted { .. } => "session.execution.interrupted",
        EventKind::UsageUpdated { .. } => "session.usage.updated",
        EventKind::Unknown { kind, .. } => kind.as_str(),
    }
    .to_owned()
}

fn parse_model(value: &str) -> Result<ModelRef, AnyError> {
    match value.split_once('/') {
        Some((provider, id)) if !provider.is_empty() && !id.is_empty() => {
            Ok(ModelRef::new(provider, id))
        }
        _ => Err("METATRON_SMOKE_MODEL must be `providerID/id`".into()),
    }
}

fn env_or(name: &str, default: &str) -> String {
    match std::env::var(name) {
        Ok(value) if !value.is_empty() => value,
        _ => default.to_owned(),
    }
}
