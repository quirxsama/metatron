//! Opt-in transport probe, deliberately not an implementation of NormalHost.
use super::*;
use metatron_core::{
    lifecycle::{Checkpoint, ObjectFormat, RouteBinding, RouteIntent, WorkerExit},
    runtime::Runtime,
    store::CheckpointStore,
};
use metatron_host_opencode::{
    Admission, ExecutionOutcome, Host, HostError, ModelRef, OpenCodeHost, OperatorReason,
    PermissionEffect, PermissionRule, Prompt, ReconcileOutcome, RouteTable, SessionId, SessionSpec,
    SessionState,
    conductor::{poll_checkout, prepare_checkout},
    reconcile,
};
use std::{
    cell::Cell,
    env,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const PROVIDER: &str = "opencode-go";
const MODEL: &str = "deepseek-v4.1-flash";

struct Probe {
    client: OpenCodeHost,
    session: SessionId,
    created: Cell<bool>,
    submitted: Cell<bool>,
}

impl Drop for Probe {
    fn drop(&mut self) {
        if self.created.get() {
            let _ = self.client.interrupt(&self.session);
            let _ = self.client.delete_session(&self.session);
        }
    }
}

impl Host for Probe {
    fn create_session(&self, spec: &SessionSpec) -> Result<SessionState, HostError> {
        assert_eq!(spec.id, self.session);
        assert_eq!(spec.model, ModelRef::new(PROVIDER, MODEL));
        let mut spec = spec.clone();
        spec.agent = Some("build".into());
        spec.permissions = vec![PermissionRule::new("*", "*", PermissionEffect::Deny)];
        let state = self.client.create_session(&spec)?;
        self.created.set(true);
        // OpenCode 2.5.0 fills an omitted variant with "default".
        if !state.model.as_ref().is_some_and(|m| {
            m.provider_id == PROVIDER
                && m.id == MODEL
                && matches!(m.variant.as_deref(), None | Some("default"))
        }) {
            return Err(HostError::InvalidInput("unconfirmed session model"));
        }
        Ok(state)
    }
    fn set_model(&self, _: &SessionId, _: &ModelRef) -> Result<(), HostError> {
        panic!("no model change permitted")
    }
    fn prompt(&self, session: &SessionId, prompt: &Prompt) -> Result<Admission, HostError> {
        assert_eq!(session, &self.session);
        assert!(self.created.get() && !self.submitted.replace(true));
        self.client.prompt(session, prompt)
    }
    fn state(&self, session: &SessionId) -> Result<SessionState, HostError> {
        self.client.state(session)
    }
}

fn connect() -> OpenCodeHost {
    let port = env::var("METATRON_LIVE_PORT")
        .unwrap()
        .parse::<u16>()
        .unwrap();
    let client = OpenCodeHost::connect(
        &format!("http://127.0.0.1:{port}"),
        &env::var("OPENCODE_SERVER_PASSWORD").unwrap(),
    )
    .unwrap();
    assert_eq!(client.info().version, "2.5.0");
    client
}

fn reopen_repo(repo: &Repo, version: u32) -> Runtime {
    let store = CheckpointStore::new(&repo.state).unwrap();
    let checkpoint: Checkpoint = store.read().unwrap();
    assert_eq!(checkpoint.version(), version);
    Runtime::open(store, checkpoint.context().clone(), ObjectFormat::Sha1)
}

fn supervisor(request: &str, response: &str) {
    let control = PathBuf::from(env::var_os("METATRON_LOSS_CONTROL").unwrap());
    fs::write(control.join(request), b"").unwrap();
    let start = Instant::now();
    while !control.join(response).exists() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "no {response} signal"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
#[ignore = "requires the disposable OpenCode service supervisor; submits no prompt"]
fn session_loss() {
    let repo = Repo::new("sha1");
    let id = format!(
        "loss-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    success(output(&mut repo.command(
        "init",
        &repo.source,
        &repo.assigned,
        &repo.baseline,
        &repo.state,
        &id,
    )));
    let reopen = || reopen_repo(&repo, 3);
    let attempt = reopen().reserve(0, "build").unwrap().value.attempt;
    let client = connect();
    let session = SessionId::for_attempt(&attempt);
    let spec = SessionSpec::new(
        session.clone(),
        repo.assigned.to_str().unwrap(),
        ModelRef::new(PROVIDER, MODEL),
        vec![PermissionRule::new("*", "*", PermissionEffect::Deny)],
    );
    client.create_session(&spec).unwrap();
    client.delete_session(&session).unwrap();
    let checkpoint = repo.state.join("checkpoint.json");
    let before = fs::read(&checkpoint).unwrap();
    let check = |expected| {
        let mut runtime = reopen();
        let report = reconcile(&mut runtime, &client, None).unwrap();
        assert!(report.reconciled.is_empty());
        assert_eq!(report.needs_operator.len(), 1);
        assert_eq!(report.needs_operator[0].attempt, attempt);
        assert_eq!(report.needs_operator[0].reason, expected);
        let snapshot = runtime.snapshot().unwrap();
        assert_eq!(snapshot.run().dispatches(), 1);
        assert!(snapshot.run().unreconciled().contains(&attempt));
        assert_eq!(
            prepare_checkout(&snapshot, None).unwrap().tasks().count(),
            0
        );
        assert_eq!(fs::read(&checkpoint).unwrap(), before);
    };
    check(OperatorReason::SessionNotFound);
    supervisor("stop", "stopped");
    assert!(matches!(client.state(&session), Err(HostError::Io(_))));
    check(OperatorReason::HostUnavailable);
    println!(
        "Deleted session and offline service: one fenced reservation, unchanged checkpoint, no prompt."
    );
}

#[test]
#[ignore = "requires a disposable loopback OpenCode 2.5.0 server and one paid model turn"]
fn routed_restart() {
    exercise(false);
}

#[test]
#[ignore = "requires a disposable loopback OpenCode 2.5.0 server and one interrupted paid turn"]
fn interrupt_restart() {
    exercise(true);
}

#[test]
#[ignore = "requires the disposable crash supervisor and one explicitly approved paid prompt"]
fn service_loss() {
    assert!(env::var_os("METATRON_LOSS_CONTROL").is_some());
    let repo = Repo::new("sha1");
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let (probe, mut preview) = prepare_probe(
        &repo,
        &format!("crash-{nonce}"),
        "No tools or changes. Write 300 words about organizing library books.",
    );
    submit(&repo, &probe);
    observe_busy(&repo, &probe);
    let checkpoint = repo.state.join("checkpoint.json");
    let before = fs::read(&checkpoint).unwrap();
    supervisor("stop", "stopped");
    let offline = {
        let mut runtime = reopen_repo(&repo, 4);
        let report = poll_checkout(&mut runtime, &probe, None).unwrap();
        let snapshot = runtime.snapshot().unwrap();
        report.reconciled.is_empty()
            && report.needs_operator.len() == 1
            && report.needs_operator[0].reason == OperatorReason::HostUnavailable
            && snapshot.run().unreconciled().len() == 1
            && snapshot.run().dispatches() == 1
            && success(output(&mut preview))["next"] == "reconcile"
            && fs::read(&checkpoint).unwrap() == before
    };
    supervisor("restart", "ready");
    assert!(
        offline,
        "offline observation did not preserve the original attempt"
    );

    let mut runtime = reopen_repo(&repo, 4);
    let report = poll_checkout(&mut runtime, &probe, None).unwrap();
    let snapshot = reopen_repo(&repo, 4).snapshot().unwrap();
    assert_eq!(snapshot.run().dispatches(), 1);
    let next = success(output(&mut preview));
    if report.reconciled.is_empty() {
        assert_eq!(report.observed_busy.len() + report.needs_operator.len(), 1);
        assert_eq!(next["next"], "reconcile");
        assert_eq!(fs::read(&checkpoint).unwrap(), before);
    } else {
        assert_eq!(report.reconciled[0].outcome, ReconcileOutcome::Stopped);
        assert!(snapshot.run().pending_exit("build").is_some());
    }
    let state = probe.state(&probe.session).unwrap();
    assert_eq!(state.id, probe.session.as_str());
    assert_eq!(state.directory.as_deref(), repo.assigned.to_str());
    let messages = probe.client.messages(&probe.session, 16).unwrap();
    assert_eq!(messages.iter().filter(|m| m.kind == "user").count(), 1);
    if state.terminal_outcome().is_none() {
        probe.client.interrupt(&probe.session).unwrap();
    }
    probe.client.delete_session(&probe.session).unwrap();
    probe.created.set(false);
    assert_eq!(
        strings(&repo.assigned, &["rev-parse", "HEAD"]),
        repo.baseline
    );
    assert_eq!(
        strings(&repo.assigned, &["status", "--porcelain", "--ignored"]),
        ""
    );
    println!(
        "{}",
        json!({
            "offline_checkpoint_unchanged":offline,"dispatches":snapshot.run().dispatches(),
            "revision":snapshot.revision(),"next":next["next"],"deleted":true,
            "user_messages":1, "terminal":state.terminal_outcome().map(|o|o.as_str()),
            "observed_busy":report.observed_busy.len(),
            "reconciliation":report.reconciled.iter().map(|r|r.outcome.as_str()).collect::<Vec<_>>(),
            "needs_operator":report.needs_operator.iter().map(|r|r.reason.as_str()).collect::<Vec<_>>()
        })
    );
}

fn prepare_probe(repo: &Repo, id: &str, goal: &str) -> (Probe, Command) {
    assert_eq!(
        env::var("METATRON_LIVE_MODEL").unwrap(),
        format!("{PROVIDER}/{MODEL}")
    );
    let selected = format!("{PROVIDER}/{MODEL}");
    fs::write(
        repo._scratch.path().join("opencode.json"),
        json!({
            "model":selected,
            "permissions":[{"action":"*","resource":"*","effect":"deny"}],
            "policies":[
                {"action":"provider.use","resource":"*","effect":"deny"},
                {"action":"provider.use","resource":PROVIDER,"effect":"allow"},
                {"action":"tool.use","resource":"*","effect":"deny"}
            ],
            "agents":{
                "build":{"model":selected}, "title":{"model":selected},
                "summary":{"model":selected}, "compaction":{"model":selected}
            }
        })
        .to_string(),
    )
    .unwrap();
    let plan = PLAN.replace("Implement", goal);
    fs::write(&repo.plan, &plan).unwrap();
    let routing = Routing::new();
    fs::write(&routing.plan, plan).unwrap();
    let mut preset = routing_preset();
    preset["models"] =
        json!([{"id":"m-a","provider":PROVIDER,"model":MODEL,"cost_tier":"standard"}]);
    preset["routes"][0]["fallbacks"] = json!([]);
    preset["spend"]["max_dispatches"] = json!(1);
    fs::write(&routing.preset, preset.to_string()).unwrap();
    let (policy, compiled) = routing.compiled("probe.json", None);
    success(output(&mut repo.command(
        "init",
        &repo.source,
        &repo.assigned,
        &repo.baseline,
        &repo.state,
        id,
    )));
    let mut activate = cli();
    activate
        .args(["routing", "activate", "--policy"])
        .arg(&policy)
        .arg("--run-dir")
        .arg(&repo.state)
        .arg("--repo")
        .arg(&repo.assigned)
        .arg("--source")
        .arg(&repo.source)
        .arg("--baseline")
        .arg(&repo.baseline)
        .arg("--run-id")
        .arg(id);
    success(output(&mut activate));
    fs::remove_file(policy).unwrap();
    let mut preview = cli();
    preview.args(["normal", "preview"]).args(
        repo.command(
            "status",
            &repo.source,
            &repo.assigned,
            &repo.baseline,
            &repo.state,
            id,
        )
        .get_args()
        .skip(1),
    );
    let next = success(output(&mut preview));
    assert_eq!(next["policy_digest"], compiled["policy_digest"]);
    assert_eq!(next["provider"], PROVIDER);
    assert_eq!(next["model"], MODEL);
    let probe = Probe {
        client: connect(),
        session: SessionId::parse(next["session"].as_str().unwrap()).unwrap(),
        created: Cell::new(false),
        submitted: Cell::new(false),
    };
    (probe, preview)
}

fn submit(repo: &Repo, probe: &Probe) {
    let routes = RouteTable::new().with(
        "build",
        RouteBinding {
            provider: PROVIDER.into(),
            model: MODEL.into(),
            intent: RouteIntent::Primary,
            chain_index: 0,
        },
    );
    let mut runtime = reopen_repo(repo, 4);
    let snapshot = runtime.snapshot().unwrap();
    let wave = prepare_checkout(&snapshot, Some(&routes)).unwrap();
    assert_eq!(
        wave.dispatch(&mut runtime, probe).unwrap().reserved.len(),
        1
    );
}

fn exercise(interrupt: bool) {
    let repo = Repo::new("sha1");
    let id = format!(
        "smoke-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let goal = if interrupt {
        "No tools or changes. Write a 300-word summary of how to organize a library."
    } else {
        "No tools or changes. Reply OK to this transport check."
    };
    let (probe, mut preview) = prepare_probe(&repo, &id, goal);
    submit(&repo, &probe);
    let start = Instant::now();
    if interrupt {
        observe_busy(&repo, &probe);
        assert!(probe.client.interrupt(&probe.session).unwrap().confirmed());
    }
    finish(&repo, &probe, &mut preview, start, interrupt);
}

fn observe_busy(repo: &Repo, probe: &Probe) {
    let start = Instant::now();
    loop {
        let state = probe.state(&probe.session).unwrap();
        assert!(state.terminal_outcome().is_none(), "turn already ended");
        if state.time.busy.is_some() && !state.is_idle() {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "no busy observation"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut runtime = reopen_repo(repo, 4);
    let live = reconcile(&mut runtime, probe, None).unwrap();
    assert_eq!(live.reconciled.len(), 1);
    assert_eq!(live.reconciled[0].outcome, ReconcileOutcome::Resumed);
}

fn finish(repo: &Repo, probe: &Probe, preview: &mut Command, start: Instant, interrupt: bool) {
    let reopen = || reopen_repo(repo, 4);
    let terminal = loop {
        let state = probe.state(&probe.session).unwrap();
        if state.terminal_outcome().is_some() {
            break state;
        }
        assert!(
            start.elapsed() < Duration::from_secs(120),
            "turn did not settle"
        );
        std::thread::sleep(Duration::from_millis(500));
    };
    let mut runtime = reopen();
    assert_eq!(runtime.snapshot().unwrap().run().unreconciled().len(), 1);
    let report = reconcile(&mut runtime, probe, None).unwrap();
    assert_eq!(report.reconciled.len(), 1);
    assert_eq!(report.reconciled[0].outcome, ReconcileOutcome::Stopped);
    let snapshot = reopen().snapshot().unwrap();
    let run = snapshot.run();
    assert_eq!(run.dispatches(), 1);
    assert!(run.unreconciled().is_empty());
    let messages = probe.client.messages(&probe.session, 16).unwrap();
    let assistant = messages.iter().find_map(|m| m.assistant_evidence());
    let model = assistant.as_ref().and_then(|m| m.resolved_model());
    let matches = model.is_some_and(|m| m.id == MODEL && m.provider_id == PROVIDER);
    probe.client.delete_session(&probe.session).unwrap();
    probe.created.set(false);
    println!(
        "{}",
        json!({"dispatches":run.dispatches(), "revision":snapshot.revision(),
        "outcome":terminal.terminal_outcome().unwrap().as_str(), "assistant_model_matches":matches,
        "served_model":null, "tokens":terminal.tokens.map(|t| t.total()),
        "assistant_tokens":assistant.as_ref().and_then(|m| m.reported_tokens()).map(|t| t.total()), "deleted":true})
    );
    let exit = run.pending_exit("build").unwrap().1;
    if interrupt {
        assert_eq!(
            terminal.terminal_outcome(),
            Some(&ExecutionOutcome::Interrupted)
        );
        assert_eq!(exit, WorkerExit::Stopped);
        assert!(model.is_none() || matches);
        assert_eq!(success(output(preview))["next"], "operator");
    } else {
        assert_eq!(
            terminal.terminal_outcome(),
            Some(&ExecutionOutcome::Succeeded)
        );
        assert_eq!(exit, WorkerExit::Completed);
        assert!(matches);
    }
    assert_eq!(
        strings(&repo.assigned, &["rev-parse", "HEAD"]),
        repo.baseline
    );
    assert_eq!(
        strings(&repo.assigned, &["status", "--porcelain", "--ignored"]),
        ""
    );
}

#[test]
#[ignore = "requires an isolated service and explicit permission for two paid prompts"]
fn overlapping_workers() {
    assert_eq!(
        env::var("METATRON_LIVE_PAIR").unwrap(),
        format!("{PROVIDER}/{MODEL}")
    );
    let left = Repo::new("sha1");
    let right = normal::sibling(&left);
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let left_id = format!("left-{nonce}");
    let right_id = format!("right-{nonce}");
    let (a, mut first) = prepare_probe(
        &left,
        &left_id,
        "No tools or changes. Write 120 words about library shelving.",
    );
    let (b, mut second) = prepare_probe(
        &right,
        &right_id,
        "No tools or changes. Write 120 words about library catalogs.",
    );
    let mut command = cli();
    command
        .args(["normal", "wave", "--source"])
        .arg(&left.source)
        .arg("--baseline")
        .arg(&left.baseline);
    for (repo, id) in [(&left, &left_id), (&right, &right_id)] {
        command
            .arg("--input")
            .arg(id)
            .arg(&repo.assigned)
            .arg(&repo.state);
    }
    let preview = success(output(&mut command));
    assert_ne!(a.session, b.session);
    for (i, probe) in [&a, &b].iter().enumerate() {
        assert_eq!(preview["workers"][i]["session"], probe.session.as_str());
        assert_eq!(preview["workers"][i]["provider"], PROVIDER);
        assert_eq!(preview["workers"][i]["model"], MODEL);
    }
    let start = Instant::now();
    submit(&left, &a);
    submit(&right, &b);
    let busy = |p: &Probe| {
        let state = p.state(&p.session).unwrap();
        assert!(
            state.terminal_outcome().is_none(),
            "no overlapping activity observed"
        );
        state.time.busy.filter(|_| !state.is_idle())
    };
    loop {
        if let Some(clock) = busy(&a)
            && busy(&b).is_some()
            && busy(&a) == Some(clock)
        {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "busy observations did not overlap"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    refusal(output(&mut command), 1, "normal.wave_not_ready");
    finish(&left, &a, &mut first, start, false);
    finish(&right, &b, &mut second, start, false);
    println!("Overlapping host activity: two distinct sessions, one dispatch per journal.");
}
