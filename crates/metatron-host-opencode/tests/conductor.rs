//! The conductor's one-wave loop: admitted wave -> durable reservation -> host
//! session and prompt.
//!
//! Every test drives `dispatch_wave` through a [`FakeHost`], so no socket, no
//! clock and no network is involved: the host seam is the only external effect
//! and it is recorded. The run state lives in a private `0700` directory under
//! the process temporary directory (`TMPDIR`) and is removed when the guard
//! drops, matching the pattern in `metatron-core/tests/runtime.rs`. `tempfile`
//! is not a dependency of this crate, so the directory is created here.

use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

use metatron_core::{
    lifecycle::{
        AttemptId, EventKind, ObjectFormat, RouteBinding, RouteIntent, RoutingActivation,
        RoutingEvent, Run, RunContext, TaskState, TrustedAction, WorkerExit,
    },
    plan::{Mode, ValidatedPlan},
    routing::{
        preset::Preset,
        profile::{HermesProfile, ProfileSpec, ResolvedProfile, resolve_spec},
        swarm::HoldReason,
    },
    runtime::{Attestation, Runtime, RuntimeError},
    store::{CheckpointStore, StoreError},
};
use metatron_host_opencode::{
    Admission, DispatchError, ExecutionOutcome, Host, HostError, MAX_PROMPT_BYTES, ModelRef,
    OperatorNeed, OperatorReason, Prompt, ReconcileOutcome, ReconcileReport, ReconciledAttempt,
    ReportedCost, ReservedTask, RouteEvidence, RouteTable, SessionClock, SessionId, SessionSpec,
    SessionState, SpawnRecord, WaveReport, dispatch_routed_wave, dispatch_wave, reconcile,
    telemetry::{Event as TelemetryEvent, TelemetryReader, TelemetryWriter, TokenSource},
};
use serde_json::json;

const RUN_ID: &str = "run";
const BACKEND: &str = "opencode";
const WORKTREE: &str = "/tmp/opencode/worktree";

// ---------------------------------------------------------------------------
// Private state directory
// ---------------------------------------------------------------------------

/// A `0700` directory under `TMPDIR`, removed on drop.
struct StateDir {
    path: PathBuf,
}

impl StateDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        for _ in 0..8 {
            let attempt = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "metatron-conductor-{}-{label}-{attempt}",
                std::process::id()
            ));
            match create_private(&path) {
                Ok(()) => return Self { path },
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => panic!("could not create {}: {err}", path.display()),
            }
        }
        panic!("could not create a private state directory under TMPDIR");
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(unix)]
fn create_private(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700);
    builder.create(path)
}

#[cfg(not(unix))]
fn create_private(path: &Path) -> std::io::Result<()> {
    fs::create_dir(path)
}

impl Drop for StateDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

fn context() -> RunContext {
    RunContext {
        run_id: RUN_ID.into(),
        backend: BACKEND.into(),
        worktree: WORKTREE.into(),
    }
}

/// Two independent FORGE tasks with disjoint write scopes.
///
/// `approvals` is the plan-level approval list: a declared approval that is
/// never attested keeps `Run::ready` empty, and an attested one doubles as the
/// capacity filler for the exhaustion test.
fn plan_source(approvals: &[&str]) -> String {
    let mut value = json!({
        "mode": "Standard",
        "run_id": RUN_ID,
        "max_parallel": 2,
        "max_dispatches": 6,
        "tasks": [
            {
                "id": "a", "role": "FORGE", "archangel": "MICHAEL",
                "goal": "implement the alpha slice",
                "depends_on": [], "reads": ["src/shared.rs"],
                "writes": ["src/alpha.rs"], "checks": ["cargo test -p alpha"],
                "skills": []
            },
            {
                "id": "b", "role": "FORGE", "archangel": "MICHAEL",
                "goal": "implement the beta slice",
                "depends_on": [], "reads": [],
                "writes": ["src/beta.rs"], "checks": ["cargo test -p beta"],
                "skills": []
            }
        ]
    });
    if !approvals.is_empty() {
        value["approvals"] = json!(approvals);
    }
    value.to_string()
}

fn parse_plan(source: &str) -> ValidatedPlan {
    ValidatedPlan::parse(source).expect("plan fixture parses")
}

fn preset() -> Preset {
    let value = json!({
        "preset_version": 1,
        "preset_id": "conductor",
        "selection_mode": "preferred",
        "unknown_capability_policy": "allow_unknown",
        "fallback": {
            "on_route_failure": "next_fallback",
            "on_attempt_failure": "retry_same",
            "max_fallbacks": 1,
            "max_escalations": 1
        },
        "spend": {},
        "models": [{
            "id": "worker",
            "provider": "opencode",
            "model": "host-model",
            "cost_tier": "standard",
            "family": { "value": "fam", "source": "operator_declared" }
        }],
        "routes": [{
            "route_id": "forge",
            "role": "FORGE",
            "primary": "worker",
            "independence": "identity_only"
        }]
    });
    Preset::parse(&value.to_string()).expect("preset fixture parses")
}

fn profile(source: &str, target_parallel: Option<usize>) -> ResolvedProfile {
    let spec = ProfileSpec::new(HermesProfile::LightningFast, Mode::Standard, 2, 6, 1, 1);
    let spec = match target_parallel {
        Some(target) => spec.with_target_parallel(target),
        None => spec,
    };
    resolve_spec(&spec, &parse_plan(source), &preset()).expect("profile resolves")
}

/// A fresh run plus the plan value the conductor needs.
///
/// `Runtime::create` consumes its plan and a live run only exposes the plan
/// through the journal, so the fixture parses the same source twice; the two
/// values are equal by construction.
fn run_fixture(source: &str) -> (StateDir, Runtime, ValidatedPlan) {
    let dir = StateDir::new("run");
    let runtime = Runtime::create(
        CheckpointStore::new(dir.path()).expect("store"),
        parse_plan(source),
        context(),
        ObjectFormat::Sha1,
    )
    .expect("run created");
    (dir, runtime, parse_plan(source))
}

/// A primary route for `model`, with the provider the fixtures use.
fn route(model: &str) -> RouteBinding {
    RouteBinding {
        intent: RouteIntent::Primary,
        chain_index: 0,
        provider: BACKEND.into(),
        model: model.into(),
    }
}

/// The same fixture with a routing policy already activated.
///
/// Activation is the only way into checkpoint version 4, so a routed wave needs
/// this preamble before it can reserve at all.
fn activated_run(source: &str) -> (StateDir, Runtime, ValidatedPlan) {
    let (dir, mut runtime, plan) = run_fixture(source);
    let digest = metatron_core::routing::compile::plan_digest(&plan).expect("plan digest");
    let revision = runtime.snapshot().expect("snapshot").revision();
    runtime
        .activate_routing(
            revision,
            RoutingActivation {
                policy_digest: "a".repeat(64),
                plan_digest: digest,
                actor: "operator".into(),
                evidence: "policy-file".into(),
            },
        )
        .expect("activation commits");
    (dir, runtime, plan)
}

/// The routing records the journal holds, in order.
fn routing_events(run: &Run) -> Vec<&RoutingEvent> {
    run.events()
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::Routing(event) => Some(event),
            _ => None,
        })
        .collect()
}

/// A run whose checkpoint is filled with one attested run-level approval.
///
/// The approval actor carries the filler bytes, so the fill granularity is one
/// byte and no capacity constant has to be known. `None` means the fill itself
/// does not fit, which also means no reservation can.
fn filled_run(source: &str, filler: usize) -> Option<(StateDir, Runtime, ValidatedPlan)> {
    let dir = StateDir::new("filled");
    let mut runtime = Runtime::create(
        CheckpointStore::new(dir.path()).expect("store"),
        parse_plan(source),
        context(),
        ObjectFormat::Sha1,
    )
    .expect("run created");
    let approval = TrustedAction::Approve {
        task: None,
        approval: "start".into(),
        actor: format!("x{}", "y".repeat(filler)),
    };
    runtime
        .attest(0, Attestation::from_trusted_driver(approval))
        .ok()?;
    Some((dir, runtime, parse_plan(source)))
}

// ---------------------------------------------------------------------------
// Fake host
// ---------------------------------------------------------------------------

#[derive(Default)]
struct FakeInner {
    created: Vec<SessionSpec>,
    models: Vec<(SessionId, ModelRef)>,
    prompts: Vec<(SessionId, String)>,
    states: BTreeMap<String, View>,
    state_calls: Vec<SessionId>,
    unreachable: bool,
    session_missing: bool,
    fail_create_at: Option<usize>,
    fail_prompt_at: Option<usize>,
    fail_state_at: Option<usize>,
    /// Answer create with no model identity at all.
    omit_model: bool,
    /// Answer create with this model instead of the requested one.
    create_model: Option<ModelRef>,
    foreign_state: bool,
    foreign_admission: bool,
}

/// What the fake host's own view of one session says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum View {
    NoClock,
    /// A session that is working: `busy` is newer than `idle` and no outcome is
    /// recorded, so [`SessionState::terminal_outcome`] is `None`.
    #[default]
    Live,
    /// An idle session with no outcome. It is known to the host, but "never
    /// started" and "finished without a settlement" cannot be told apart.
    Idle,
    /// A confirmed idle session with a terminal outcome.
    Terminal(ExecutionOutcome),
}

fn view_state(session: &SessionId, view: &View) -> SessionState {
    let (outcome, time) = match view {
        View::Live => (
            None,
            SessionClock {
                created: Some(1),
                updated: Some(2),
                busy: Some(2),
                idle: Some(1),
            },
        ),
        View::NoClock => (None, SessionClock::default()),
        View::Idle => (
            None,
            SessionClock {
                created: Some(1),
                updated: Some(2),
                busy: Some(1),
                idle: Some(2),
            },
        ),
        View::Terminal(outcome) => (
            Some(outcome.clone()),
            SessionClock {
                created: Some(1),
                updated: Some(3),
                busy: Some(2),
                idle: Some(3),
            },
        ),
    };
    SessionState {
        id: session.as_str().to_owned(),
        model: None,
        cost: ReportedCost::Unavailable,
        tokens: None,
        outcome,
        project_id: None,
        directory: Some(WORKTREE.to_owned()),
        time,
    }
}

/// Records every host call and synthesises the host's answers.
///
/// An admission without an id would not be an admission, so the fake answers
/// with a stable per-prompt id, exactly as the live host does.
#[derive(Default)]
struct FakeHost {
    inner: RefCell<FakeInner>,
}

impl FakeHost {
    fn fail_create_at(&mut self, index: usize) {
        self.inner.get_mut().fail_create_at = Some(index);
    }

    fn fail_prompt_at(&mut self, index: usize) {
        self.inner.get_mut().fail_prompt_at = Some(index);
    }

    fn fail_state_at(&mut self, index: usize) {
        self.inner.get_mut().fail_state_at = Some(index);
    }

    /// Answer every later `state` call with a transport failure.
    fn unreachable(&mut self) {
        self.inner.get_mut().unreachable = true;
    }

    /// Set the session view the host reports for `state`.
    fn view(&mut self, session: &SessionId, view: View) {
        self.inner
            .get_mut()
            .states
            .insert(session.as_str().to_owned(), view);
    }

    fn created(&self) -> Vec<SessionSpec> {
        self.inner.borrow().created.clone()
    }

    /// Answer every create with no model identity.
    fn omit_model(&mut self) {
        self.inner.get_mut().omit_model = true;
    }

    /// Answer every create with `model` instead of the requested one.
    fn create_model(&mut self, model: ModelRef) {
        self.inner.get_mut().create_model = Some(model);
    }

    fn models(&self) -> Vec<(SessionId, ModelRef)> {
        self.inner.borrow().models.clone()
    }

    fn prompts(&self) -> Vec<(SessionId, String)> {
        self.inner.borrow().prompts.clone()
    }

    fn state_calls(&self) -> Vec<SessionId> {
        self.inner.borrow().state_calls.clone()
    }
}

fn state_for(spec: &SessionSpec, model: Option<ModelRef>) -> SessionState {
    SessionState {
        id: spec.id.as_str().to_owned(),
        model,
        cost: metatron_host_opencode::ReportedCost::Unavailable,
        tokens: None,
        outcome: None,
        project_id: None,
        directory: Some(spec.directory.clone()),
        time: metatron_host_opencode::SessionClock::default(),
    }
}

impl Host for FakeHost {
    fn create_session(&self, spec: &SessionSpec) -> Result<SessionState, HostError> {
        let mut inner = self.inner.borrow_mut();
        let index = inner.created.len();
        if inner.fail_create_at == Some(index) {
            return Err(HostError::Status { status: 500 });
        }
        inner.created.push(spec.clone());
        let model = match &inner.create_model {
            Some(model) => Some(model.clone()),
            None if inner.omit_model => None,
            None => Some(spec.model.clone()),
        };
        Ok(state_for(spec, model))
    }

    fn set_model(&self, session: &SessionId, model: &ModelRef) -> Result<(), HostError> {
        self.inner
            .borrow_mut()
            .models
            .push((session.clone(), model.clone()));
        Ok(())
    }

    fn prompt(&self, session: &SessionId, prompt: &Prompt) -> Result<Admission, HostError> {
        let mut inner = self.inner.borrow_mut();
        let index = inner.prompts.len();
        if inner.fail_prompt_at == Some(index) {
            return Err(HostError::Timeout);
        }
        inner.prompts.push((session.clone(), prompt.text.clone()));
        Ok(Admission {
            id: format!("in_{index}"),
            session_id: Some(if inner.foreign_admission {
                "another-session".into()
            } else {
                session.to_string()
            }),
            seq: Some(index as u64),
        })
    }

    fn state(&self, session: &SessionId) -> Result<SessionState, HostError> {
        let mut inner = self.inner.borrow_mut();
        if inner.session_missing {
            return Err(HostError::Status { status: 404 });
        }
        let index = inner.state_calls.len();
        if inner.unreachable || inner.fail_state_at == Some(index) {
            return Err(HostError::Status { status: 503 });
        }
        inner.state_calls.push(session.clone());
        let view = inner
            .states
            .get(session.as_str())
            .cloned()
            .unwrap_or_default();
        let mut state = view_state(session, &view);
        if inner.foreign_state {
            state.directory = Some("/another/worktree".into());
        }
        Ok(state)
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn a_two_task_wave_reserves_both_and_creates_two_sessions() {
    let source = plan_source(&[]);
    let (_dir, mut runtime, plan) = run_fixture(&source);
    let profile = profile(&source, None);
    let host = FakeHost::default();

    let report: WaveReport =
        dispatch_wave(&mut runtime, &plan, &profile, &host, 0, None).expect("the wave dispatches");

    assert_eq!(report.reserved.len(), 2);
    let tasks: Vec<&str> = report
        .reserved
        .iter()
        .map(|reserved| reserved.task.as_str())
        .collect();
    assert_eq!(tasks, ["a", "b"], "the wave keeps the ready order");
    assert!(report.held.is_empty());

    let created = host.created();
    assert_eq!(created.len(), 2);
    assert!(
        host.models().is_empty(),
        "the conductor must not switch a model"
    );
    let prompts = host.prompts();
    assert_eq!(prompts.len(), 2);

    for (index, reserved) in report.reserved.iter().enumerate() {
        let expected = SessionId::derive(&[RUN_ID, reserved.task.as_str(), "1"]);
        assert_eq!(reserved.session, expected);
        assert_eq!(created[index].id, expected);
        assert_eq!(created[index].directory, WORKTREE);
        assert_eq!(created[index].model, ModelRef::new(BACKEND, "default"));
        assert!(
            created[index].permissions.is_empty(),
            "this slice installs no permission rules of its own"
        );
        assert_eq!(prompts[index].0, expected);
        assert_eq!(reserved.prompt_bytes, prompts[index].1.len());
        let (compiled, metadata) = metatron_core::prompt::compile(
            RUN_ID,
            &plan.plan().tasks[index],
            &plan.plan().approvals,
        )
        .unwrap();
        assert_eq!(prompts[index].1, compiled);
        assert_eq!(reserved.prompt_metadata, metadata);
        assert!(reserved.prompt_bytes <= MAX_PROMPT_BYTES);
        assert!(
            reserved.route.is_none(),
            "an unrouted wave carries no route"
        );
    }

    let text = &prompts[0].1;
    for expected in [
        "\"id\":\"a\"",
        "\"role\":\"FORGE\"",
        "# FORGE",
        "implement the alpha slice",
        "\"writes\":[\"src/alpha.rs\"]",
        "\"reads\":[\"src/shared.rs\"]",
        "\"checks\":[\"cargo test -p alpha\"]",
        "## Standard handoff JSON",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in: {text}");
    }

    let snapshot = runtime.snapshot().expect("snapshot");
    assert_eq!(snapshot.revision(), report.revision);
    assert_eq!(snapshot.run().occupied_slots(), 2);
    assert_eq!(snapshot.run().dispatches(), 2);
}

#[test]
fn a_held_task_is_reported_and_never_reserved() {
    let source = plan_source(&[]);
    let (_dir, mut runtime, plan) = run_fixture(&source);
    // A target of one holds the second ready task back for capacity.
    let profile = profile(&source, Some(1));
    let host = FakeHost::default();

    let report =
        dispatch_wave(&mut runtime, &plan, &profile, &host, 0, None).expect("the wave dispatches");

    assert_eq!(report.reserved.len(), 1);
    assert_eq!(report.reserved[0].task, "a");
    assert_eq!(report.held.len(), 1);
    assert_eq!(report.held[0].task(), "b");
    assert_eq!(report.held[0].reason(), HoldReason::Capacity);
    assert_eq!(host.prompts().len(), 1, "a held task is never prompted");

    let snapshot = runtime.snapshot().expect("snapshot");
    assert_eq!(snapshot.run().occupied_slots(), 1);
    assert_eq!(snapshot.run().dispatches(), 1);
}

#[test]
fn a_host_failure_after_a_reservation_keeps_it() {
    let source = plan_source(&[]);
    let (_dir, mut runtime, plan) = run_fixture(&source);
    let profile = profile(&source, None);
    let mut host = FakeHost::default();
    host.fail_create_at(1);

    let error = dispatch_wave(&mut runtime, &plan, &profile, &host, 0, None)
        .expect_err("the second create fails");

    assert_eq!(error.code(), "routing.dispatch.host");
    assert_eq!(error.reserved().len(), 1);
    assert_eq!(error.reserved()[0].task, "a");
    match &error {
        DispatchError::Host {
            task,
            session,
            error,
            ambiguity,
            reserved,
        } => {
            assert_eq!(task, "b");
            assert_eq!(
                session.as_ref(),
                Some(&SessionId::derive(&[RUN_ID, "b", "1"]))
            );
            assert!(matches!(error, HostError::Status { status: 500 }));
            assert!(
                matches!(ambiguity, SpawnRecord::Recorded),
                "the journal must state that the host may have acted"
            );
            assert_eq!(reserved.len(), 1);
        }
        other => panic!("expected a host error, got {other:?}"),
    }

    let snapshot = runtime.snapshot().expect("snapshot");
    assert_eq!(
        snapshot.run().occupied_slots(),
        2,
        "the reservation made before the host failure stays committed"
    );
    assert_eq!(snapshot.run().dispatches(), 2);
    assert!(
        snapshot.run().events().iter().any(|event| matches!(
            &event.kind,
            EventKind::Trusted(TrustedAction::SpawnAmbiguous(id)) if id.task == "b"
        )),
        "the ambiguous spawn is in the journal, not only in the report"
    );
}

#[test]
fn contradictory_prompt_acknowledgement_stops_the_wave_and_keeps_the_slot() {
    let source = plan_source(&[]);
    let (_dir, mut runtime, plan) = run_fixture(&source);
    let mut host = FakeHost::default();
    host.inner.get_mut().foreign_admission = true;
    let result = dispatch_wave(&mut runtime, &plan, &profile(&source, None), &host, 0, None);
    assert!(matches!(
        result,
        Err(DispatchError::Host {
            ambiguity: SpawnRecord::Recorded,
            ..
        })
    ));
    assert_eq!(host.prompts().len(), 1);
    assert_eq!(summarize(&runtime).occupied, 1);
}

#[test]
fn a_prepared_checkout_cannot_dispatch_after_a_competing_reservation() {
    use metatron_host_opencode::conductor::prepare_checkout;
    let (_dir, mut runtime, _) = run_fixture(&plan_source(&[]));
    let host = FakeHost::default();
    let snapshot = runtime.snapshot().unwrap();
    let wave = prepare_checkout(&snapshot, None).unwrap();
    assert_eq!(wave.tasks().count(), 1);
    runtime.reserve(snapshot.revision(), "b").unwrap();
    let before = summarize(&runtime);
    assert!(wave.dispatch(&mut runtime, &host).is_err());
    assert_eq!(summarize(&runtime), before);
    assert!(host.created().is_empty());
}

#[test]
fn a_prompt_failure_also_keeps_the_reservation() {
    let source = plan_source(&[]);
    let (_dir, mut runtime, plan) = run_fixture(&source);
    let profile = profile(&source, None);
    let mut host = FakeHost::default();
    host.fail_prompt_at(0);

    let error = dispatch_wave(&mut runtime, &plan, &profile, &host, 0, None)
        .expect_err("the first prompt fails");

    match &error {
        DispatchError::Host {
            task,
            session,
            error,
            ambiguity,
            reserved,
        } => {
            assert_eq!(task, "a");
            assert_eq!(
                session.as_ref(),
                Some(&SessionId::derive(&[RUN_ID, "a", "1"]))
            );
            assert!(matches!(error, HostError::Timeout));
            assert!(
                matches!(ambiguity, SpawnRecord::Recorded),
                "a transport failure may still have reached the host"
            );
            assert!(reserved.is_empty(), "the failed task is not in the prefix");
        }
        other => panic!("expected a host error, got {other:?}"),
    }
    let snapshot = runtime.snapshot().expect("snapshot");
    assert_eq!(snapshot.run().occupied_slots(), 1);
}

#[test]
fn an_empty_ready_batch_dispatches_nothing_and_leaves_the_host_alone() {
    // The plan declares a plan-level approval that is never attested, so
    // `Run::ready` selects nothing.
    let source = plan_source(&["start"]);
    let (_dir, mut runtime, plan) = run_fixture(&source);
    let profile = profile(&source, None);
    let host = FakeHost::default();
    let before = runtime.snapshot().expect("snapshot").revision();

    let report = dispatch_wave(&mut runtime, &plan, &profile, &host, 0, None)
        .expect("an empty wave is not an error");

    assert!(report.reserved.is_empty());
    assert!(report.held.is_empty());
    assert_eq!(report.revision, before, "no write, no revision change");
    assert!(host.created().is_empty());
    assert!(host.prompts().is_empty());
}

#[test]
fn the_same_fixture_produces_identical_prompt_bytes() {
    let source = plan_source(&[]);

    let (_first_dir, mut first_runtime, first_plan) = run_fixture(&source);
    let first_profile = profile(&source, None);
    let first_host = FakeHost::default();
    let first = dispatch_wave(
        &mut first_runtime,
        &first_plan,
        &first_profile,
        &first_host,
        0,
        None,
    )
    .expect("first wave");

    let (_second_dir, mut second_runtime, second_plan) = run_fixture(&source);
    let second_profile = profile(&source, None);
    let second_host = FakeHost::default();
    let second = dispatch_wave(
        &mut second_runtime,
        &second_plan,
        &second_profile,
        &second_host,
        0,
        None,
    )
    .expect("second wave");

    let texts = |host: &FakeHost| -> Vec<(SessionId, String)> { host.prompts() };
    assert_eq!(texts(&first_host), texts(&second_host));
    assert_eq!(
        first
            .reserved
            .iter()
            .map(|task: &ReservedTask| (task.task.clone(), task.session.clone(), task.prompt_bytes))
            .collect::<Vec<_>>(),
        second
            .reserved
            .iter()
            .map(|task: &ReservedTask| (task.task.clone(), task.session.clone(), task.prompt_bytes))
            .collect::<Vec<_>>(),
    );
    assert_eq!(first.revision, second.revision);
}

#[test]
fn preflight_rejects_changed_work_even_when_task_ids_match() {
    let source = plan_source(&[]);
    let (_dir, mut runtime, _) = run_fixture(&source);
    let mut changed: serde_json::Value = serde_json::from_str(&source).unwrap();
    changed["tasks"][1]["goal"] = json!("A different assignment");
    let plan = parse_plan(&changed.to_string());
    let host = FakeHost::default();
    let before = summarize(&runtime);
    let error =
        dispatch_wave(&mut runtime, &plan, &profile(&source, None), &host, 0, None).unwrap_err();
    assert_eq!(error.code(), "routing.dispatch.plan_mismatch");
    assert!(host.created().is_empty());
    assert_eq!(summarize(&runtime), before);
}

#[test]
fn preflight_rejects_an_invalid_second_route_before_starting_the_first() {
    let source = plan_source(&[]);
    let (_dir, mut runtime, plan) = activated_run(&source);
    let host = FakeHost::default();
    let before = summarize(&runtime);
    let mut invalid = route("host-b");
    invalid.chain_index = 1;
    let routes = RouteTable::new()
        .with("a", route("host-a"))
        .with("b", invalid);
    let error = dispatch_routed_wave(
        &mut runtime,
        &plan,
        &profile(&source, None),
        &host,
        0,
        &routes,
        None,
    )
    .unwrap_err();
    assert_eq!(error.code(), "routing.dispatch.route");
    assert_eq!(error.task(), Some("b"));
    assert!(host.created().is_empty());
    assert_eq!(summarize(&runtime), before);
}

#[test]
fn an_oversized_second_prompt_refuses_the_entire_wave() {
    let mut source: serde_json::Value = serde_json::from_str(&plan_source(&[])).unwrap();
    source["tasks"][1]["writes"] = json!(
        (0..10)
            .map(|index| format!("src/part-{index}-{}.rs", "w".repeat(950)))
            .collect::<Vec<_>>()
    );
    let source = source.to_string();
    let (_dir, mut runtime, plan) = run_fixture(&source);
    let before = summarize(&runtime);
    let host = FakeHost::default();
    let result = dispatch_wave(&mut runtime, &plan, &profile(&source, None), &host, 0, None);
    let error = result.unwrap_err();
    assert_eq!(error.code(), metatron_host_opencode::CODE_PROMPT);
    assert!(matches!(
        &error,
        DispatchError::PromptTooLarge { task, bytes } if task == "b" && *bytes > MAX_PROMPT_BYTES
    ));
    assert!(error.reserved().is_empty());
    assert!(host.created().is_empty());
    assert!(host.prompts().is_empty());
    assert_eq!(summarize(&runtime), before);

    let replacement = metatron_host_opencode::dispatch_selected_wave(
        &mut runtime,
        &plan,
        &profile(&source, None),
        &host,
        0,
        metatron_host_opencode::WaveSelection {
            routes: None,
            exclude_task: error.task(),
        },
        None,
    )
    .unwrap();
    assert_eq!(replacement.reserved.len(), 1);
    assert_eq!(replacement.reserved[0].task, "a");
    assert_eq!(host.created().len(), 1);
    assert_eq!(host.prompts().len(), 1);
}

#[test]
fn a_reserve_failure_keeps_the_earlier_commitments_and_reports_them() {
    // Fill the checkpoint until exactly one reservation still fits. The fill is
    // one run-level approval whose actor carries the bytes, so the boundary can
    // be found by bisection without restating the capacity model here.
    let source = plan_source(&["start"]);

    let fits = |filler: usize| -> bool {
        let Some((_dir, mut runtime, plan)) = filled_run(&source, filler) else {
            return false;
        };
        let profile = profile(&source, None);
        let host = FakeHost::default();
        match dispatch_wave(&mut runtime, &plan, &profile, &host, 0, None) {
            Ok(report) => !report.reserved.is_empty(),
            Err(error) => !error.reserved().is_empty(),
        }
    };

    let mut good = 0usize;
    let mut bad = 1024 * 1024;
    assert!(fits(good), "an empty run must fit one reservation");
    assert!(
        !fits(bad),
        "a one-mebibyte actor cannot fit, so nothing can be reserved"
    );
    while bad - good > 1 {
        let middle = good + (bad - good) / 2;
        if fits(middle) {
            good = middle;
        } else {
            bad = middle;
        }
    }

    // Step back from the edge: one reservation costs several kilobytes, so a
    // kilobyte of slack lets the first one commit and leaves the second one
    // short.
    let filler = good.saturating_sub(1024);
    let (_dir, mut runtime, plan) = filled_run(&source, filler).expect("the fill fits");
    let profile = profile(&source, None);
    let host = FakeHost::default();

    let error = dispatch_wave(&mut runtime, &plan, &profile, &host, 0, None)
        .expect_err("the second reservation does not fit");

    assert_eq!(error.code(), "routing.dispatch.reserve");
    assert_eq!(error.reserved().len(), 1);
    match &error {
        DispatchError::Reserve {
            task,
            error,
            reserved,
        } => {
            assert_eq!(task, "b");
            assert!(
                matches!(error, RuntimeError::Store(StoreError::TooLarge)),
                "{error:?}"
            );
            assert_eq!(reserved.len(), 1);
            assert_eq!(reserved[0].task, "a");
        }
        other => panic!("expected a reserve error, got {other:?}"),
    }

    let snapshot = runtime.snapshot().expect("snapshot");
    assert_eq!(
        snapshot.run().occupied_slots(),
        1,
        "the committed reservation survives the failed one"
    );
    assert_eq!(snapshot.run().dispatches(), 1);
}

// ---------------------------------------------------------------------------
// Crash boundaries
// ---------------------------------------------------------------------------

/// The same store, opened as a fresh live session.
///
/// This is the boundary a crash leaves: the old driver is gone, and the new one
/// has published nothing, so its first snapshot projects the recovery fence.
fn reopen(dir: &StateDir, runtime: Runtime) -> Runtime {
    drop(runtime);
    Runtime::open(
        CheckpointStore::new(dir.path()).expect("store"),
        context(),
        ObjectFormat::Sha1,
    )
}

/// Reservations the journal holds for one task, across all attempts.
fn reservations(run: &Run, task: &str) -> usize {
    run.events()
        .iter()
        .filter(|event| {
            matches!(
                &event.kind,
                EventKind::Reserved(reservation) if reservation.attempt.task == task
            )
        })
        .count()
}

/// The create spec the conductor would send for one task's session.
fn spec_for(session: &SessionId, task: &str) -> SessionSpec {
    let mut spec = SessionSpec::new(
        session.clone(),
        WORKTREE,
        ModelRef::new(BACKEND, "default"),
        Vec::new(),
    );
    spec.title = Some(format!("metatron: {task}"));
    spec
}

/// Everything a no-write assertion needs from one snapshot.
#[derive(Debug, PartialEq)]
struct RunSummary {
    revision: u64,
    occupied: usize,
    dispatches: usize,
    ready: Vec<String>,
    unreconciled: Vec<AttemptId>,
    states: Vec<(String, TaskState)>,
    events: usize,
}

fn summarize(runtime: &Runtime) -> RunSummary {
    let snapshot = runtime.snapshot().expect("snapshot");
    let run = snapshot.run();
    RunSummary {
        revision: snapshot.revision(),
        occupied: run.occupied_slots(),
        dispatches: run.dispatches(),
        ready: run.ready().into_iter().map(str::to_owned).collect(),
        unreconciled: run.unreconciled().iter().cloned().collect(),
        states: ["a", "b"]
            .into_iter()
            .map(|task| (task.to_owned(), run.state(task).expect("state")))
            .collect(),
        events: run.events().len(),
    }
}

fn attempt(task: &str, number: u8) -> AttemptId {
    AttemptId {
        run_id: RUN_ID.into(),
        task: task.into(),
        number,
    }
}

#[test]
fn a_crash_after_reserve_before_create_reconciles_to_an_operator_need() {
    let source = plan_source(&[]);
    let (dir, mut runtime, _plan) = run_fixture(&source);
    let revision = runtime.snapshot().expect("snapshot").revision();
    let reserved = runtime.reserve(revision, "a").expect("reserve commits");
    let attempt = reserved.value.attempt.clone();
    let session = SessionId::for_attempt(&attempt);

    let mut runtime = reopen(&dir, runtime);
    {
        let snapshot = runtime.snapshot().expect("snapshot");
        assert!(
            snapshot.run().unreconciled().contains(&attempt),
            "reopening an open attempt fences it"
        );
    }

    let mut host = FakeHost::default();
    host.view(&session, View::Idle);
    let report = reconcile(&mut runtime, &host, None).expect("reconcile runs");

    assert!(report.reconciled.is_empty());
    assert_eq!(
        report.needs_operator,
        vec![OperatorNeed {
            attempt: attempt.clone(),
            reason: OperatorReason::AmbiguousOutcome,
        }],
        "an idle session without an outcome is not this pass's decision"
    );
    assert_eq!(report.revision, reserved.revision, "nothing was written");

    let snapshot = runtime.snapshot().expect("snapshot");
    let run = snapshot.run();
    assert_eq!(run.dispatches(), 1, "no second reservation was created");
    assert_eq!(run.occupied_slots(), 1);
    assert_eq!(reservations(run, "a"), 1);
    assert!(!run.ready().contains(&"a"));
    assert!(host.created().is_empty(), "reconcile starts nothing");
    assert!(host.prompts().is_empty());
    assert_eq!(host.state_calls(), vec![session]);
}

#[test]
fn a_crash_after_create_before_prompt_resumes_the_live_session() {
    let source = plan_source(&[]);
    let (dir, mut runtime, _plan) = run_fixture(&source);
    let revision = runtime.snapshot().expect("snapshot").revision();
    let reserved = runtime.reserve(revision, "a").expect("reserve commits");
    let attempt = reserved.value.attempt.clone();
    let session = SessionId::for_attempt(&attempt);

    let mut host = FakeHost::default();
    host.create_session(&spec_for(&session, "a"))
        .expect("the host creates the session");

    let mut runtime = reopen(&dir, runtime);
    {
        let snapshot = runtime.snapshot().expect("snapshot");
        assert!(snapshot.run().unreconciled().contains(&attempt));
    }
    // The host proves the session exists; the journal never marked the spawn
    // ambiguous because the crash came before any prompt was admitted.
    host.view(&session, View::Live);
    let report = reconcile(&mut runtime, &host, None).expect("reconcile runs");

    assert_eq!(
        report.reconciled,
        vec![ReconciledAttempt {
            attempt: attempt.clone(),
            outcome: ReconcileOutcome::Resumed,
        }]
    );
    assert_eq!(
        report.needs_operator,
        vec![OperatorNeed {
            attempt: attempt.clone(),
            reason: OperatorReason::AmbiguityUnrecorded,
        }],
        "the host acted while the journal carries no unsettled-spawn marker"
    );
    assert!(report.revision > reserved.revision, "the resume committed");

    let snapshot = runtime.snapshot().expect("snapshot");
    let run = snapshot.run();
    assert_eq!(run.state("a").expect("state"), TaskState::Running);
    assert!(run.unreconciled().is_empty(), "the fence is cleared");
    assert_eq!(run.dispatches(), 1, "no second reservation was created");
    assert_eq!(reservations(run, "a"), 1);
    assert!(!run.ready().contains(&"a"));
    assert_eq!(host.created().len(), 1, "reconcile creates no session");
    assert!(host.prompts().is_empty(), "reconcile starts no turn");
}

#[test]
fn a_terminal_answer_for_another_checkout_leaves_the_fence_intact() {
    let (dir, mut runtime, _) = run_fixture(&plan_source(&[]));
    let reserved = runtime.reserve(0, "a").unwrap();
    let mut host = FakeHost::default();
    host.inner.get_mut().foreign_state = true;
    host.view(
        &SessionId::for_attempt(&reserved.value.attempt),
        View::Terminal(ExecutionOutcome::Succeeded),
    );
    let mut runtime = reopen(&dir, runtime);
    let report = reconcile(&mut runtime, &host, None).unwrap();
    assert_eq!(report.revision, reserved.revision);
    assert!(report.reconciled.is_empty());
    assert_eq!(report.needs_operator[0].reason.as_str(), "session_mismatch");
    assert_eq!(runtime.snapshot().unwrap().run().unreconciled().len(), 1);
}

#[test]
fn no_activity_clock_is_not_evidence_of_a_live_worker() {
    let (dir, mut runtime, _) = run_fixture(&plan_source(&[]));
    let reservation = runtime.reserve(0, "a").unwrap();
    let session = SessionId::for_attempt(&reservation.value.attempt);
    let mut host = FakeHost::default();
    host.view(&session, View::NoClock);
    let mut runtime = reopen(&dir, runtime);
    let before = summarize(&runtime);
    let report = reconcile(&mut runtime, &host, None).unwrap();
    assert!(report.reconciled.is_empty());
    assert_eq!(
        report.needs_operator[0].reason,
        OperatorReason::AmbiguousOutcome
    );
    assert_eq!(summarize(&runtime), before);
}

#[test]
fn a_resumed_worker_can_stop_after_a_second_restart_without_another_prompt() {
    let source = plan_source(&[]);
    let (dir, mut runtime, plan) = run_fixture(&source);
    let mut host = FakeHost::default();
    let wave = dispatch_wave(
        &mut runtime,
        &plan,
        &profile(&source, Some(1)),
        &host,
        0,
        None,
    )
    .unwrap();
    let session = &wave.reserved[0].session;
    host.view(session, View::Live);
    let mut runtime = reopen(&dir, runtime);
    let first = reconcile(&mut runtime, &host, None).unwrap();
    assert_eq!(first.reconciled[0].outcome, ReconcileOutcome::Resumed);

    host.view(session, View::Terminal(ExecutionOutcome::Interrupted));
    let mut runtime = reopen(&dir, runtime);
    let second = reconcile(&mut runtime, &host, None).unwrap();
    assert_eq!(second.reconciled[0].outcome, ReconcileOutcome::Stopped);
    let mut runtime = reopen(&dir, runtime);
    let again = reconcile(&mut runtime, &host, None).unwrap();
    assert_eq!(again.revision, second.revision);
    assert!(again.reconciled.is_empty());
    assert_eq!(summarize(&runtime).dispatches, 1);
    assert_eq!(host.prompts().len(), 1);
}

#[test]
fn a_crash_after_prompt_settles_the_observed_terminal_outcome() {
    let source = plan_source(&[]);
    let (dir, mut runtime, _plan) = run_fixture(&source);
    let revision = runtime.snapshot().expect("snapshot").revision();
    let reserved = runtime.reserve(revision, "a").expect("reserve commits");
    let attempt = reserved.value.attempt.clone();
    let session = SessionId::for_attempt(&attempt);

    let mut host = FakeHost::default();
    host.create_session(&spec_for(&session, "a"))
        .expect("the host creates the session");
    host.prompt(&session, &Prompt::text("work"))
        .expect("the host admits the prompt");

    let mut runtime = reopen(&dir, runtime);
    host.view(&session, View::Terminal(ExecutionOutcome::Succeeded));
    let report = reconcile(&mut runtime, &host, None).expect("reconcile runs");

    assert_eq!(
        report.reconciled,
        vec![ReconciledAttempt {
            attempt: attempt.clone(),
            outcome: ReconcileOutcome::Stopped,
        }]
    );
    assert!(
        report.needs_operator.is_empty(),
        "a confirmed terminal outcome is settled, not handed back"
    );

    let snapshot = runtime.snapshot().expect("snapshot");
    let run = snapshot.run();
    assert!(
        run.events().iter().any(|event| matches!(
            &event.kind,
            EventKind::Trusted(TrustedAction::ReconcileStopped {
                attempt: id,
                outcome: WorkerExit::Completed,
                ..
            }) if id == &attempt
        )),
        "the terminal observation is in the journal"
    );
    assert_eq!(run.dispatches(), 1, "the task is not re-dispatched");
    assert_eq!(reservations(run, "a"), 1);
    assert!(!run.ready().contains(&"a"));
    assert_eq!(host.created().len(), 1);
    assert_eq!(host.prompts().len(), 1);
}

#[test]
fn an_ambiguous_prompt_is_resumed_instead_of_retried() {
    let source = plan_source(&[]);
    let (_dir, mut runtime, plan) = run_fixture(&source);
    let profile = profile(&source, None);
    let mut host = FakeHost::default();
    host.fail_prompt_at(0);

    let error = dispatch_wave(&mut runtime, &plan, &profile, &host, 0, None)
        .expect_err("the first prompt fails");
    match &error {
        DispatchError::Host {
            task, ambiguity, ..
        } => {
            assert_eq!(task, "a");
            assert!(
                matches!(ambiguity, SpawnRecord::Recorded),
                "the journal records the unsettled spawn"
            );
        }
        other => panic!("expected a host error, got {other:?}"),
    }

    let attempt = attempt("a", 1);
    let session = SessionId::for_attempt(&attempt);
    let before = runtime.snapshot().expect("snapshot");
    assert!(
        before.run().events().iter().any(|event| matches!(
            &event.kind,
            EventKind::Trusted(TrustedAction::SpawnAmbiguous(id)) if id == &attempt
        )),
        "the ambiguous spawn is in the journal"
    );
    assert_eq!(before.run().dispatches(), 1);

    // The ambiguous spawn blocks the next wave before the host is consulted.
    let blocked = dispatch_wave(&mut runtime, &plan, &profile, &host, 0, None)
        .expect("an empty wave is not an error");
    assert!(blocked.is_empty());
    assert_eq!(host.created().len(), 1, "no session is created again");
    assert_eq!(
        host.prompts().len(),
        0,
        "the failed prompt was not recorded"
    );

    host.view(&session, View::Live);
    let report = reconcile(&mut runtime, &host, None).expect("reconcile runs");
    assert_eq!(
        report.reconciled,
        vec![ReconciledAttempt {
            attempt: attempt.clone(),
            outcome: ReconcileOutcome::Resumed,
        }]
    );
    assert!(
        report.needs_operator.is_empty(),
        "the journal already carries the ambiguity marker"
    );

    let snapshot = runtime.snapshot().expect("snapshot");
    let run = snapshot.run();
    assert_eq!(run.state("a").expect("state"), TaskState::Running);
    assert_eq!(run.dispatches(), 1, "the task is not retried");
    assert_eq!(reservations(run, "a"), 1);
    assert!(!run.ready().contains(&"a"));
    assert_eq!(host.created().len(), 1);
    assert_eq!(host.prompts().len(), 0);

    // A second pass finds no candidate and rewrites nothing.
    let again = reconcile(&mut runtime, &host, None).expect("reconcile runs");
    assert!(again.reconciled.is_empty());
    assert_eq!(again.revision, report.revision);
}

#[test]
fn a_missing_session_keeps_the_attempt_fenced_without_resubmission() {
    let (dir, mut runtime, _) = run_fixture(&plan_source(&[]));
    let attempt = runtime.reserve(0, "a").unwrap().value.attempt;
    let mut runtime = reopen(&dir, runtime);
    let before = summarize(&runtime);
    let mut host = FakeHost::default();
    host.inner.get_mut().session_missing = true;
    for _ in 0..2 {
        let report = reconcile(&mut runtime, &host, None).unwrap();
        assert_eq!(report.needs_operator.len(), 1);
        assert_eq!(
            report.needs_operator[0].reason.as_str(),
            "session_not_found"
        );
        assert_eq!(report.needs_operator[0].attempt, attempt);
        assert!(report.reconciled.is_empty());
        assert_eq!(summarize(&runtime), before);
        assert!(
            runtime
                .snapshot()
                .unwrap()
                .run()
                .unreconciled()
                .contains(&attempt)
        );
    }
    assert!(host.created().is_empty() && host.prompts().is_empty());
}

#[test]
fn an_unreachable_host_writes_nothing_and_reports_the_need() {
    let source = plan_source(&[]);
    let (dir, mut runtime, _plan) = run_fixture(&source);
    let revision = runtime.snapshot().expect("snapshot").revision();
    let reserved = runtime.reserve(revision, "a").expect("reserve commits");
    let attempt = reserved.value.attempt.clone();

    let mut runtime = reopen(&dir, runtime);
    let mut host = FakeHost::default();
    host.fail_state_at(0);

    let before = summarize(&runtime);
    let report = reconcile(&mut runtime, &host, None).expect("reconcile runs");
    let after = summarize(&runtime);

    assert_eq!(before, after, "an unreachable host changes nothing");
    assert_eq!(report.revision, before.revision);
    assert!(report.reconciled.is_empty());
    assert_eq!(
        report.needs_operator,
        vec![OperatorNeed {
            attempt: attempt.clone(),
            reason: OperatorReason::HostUnavailable,
        }]
    );

    // A host that stays unreachable is classified the same way, forever: this
    // need is durable, not a one-shot failure.
    host.unreachable();
    let again = reconcile(&mut runtime, &host, None).expect("reconcile runs");
    assert_eq!(again, report);
    assert_eq!(summarize(&runtime), before, "still nothing written");
}

#[test]
fn reconciling_the_same_journal_twice_reaches_the_same_classification() {
    let source = plan_source(&[]);
    let (dir, mut runtime, _plan) = run_fixture(&source);
    let revision = runtime.snapshot().expect("snapshot").revision();
    let reserved = runtime.reserve(revision, "a").expect("reserve commits");
    let session = SessionId::for_attempt(&reserved.value.attempt);

    let mut runtime = reopen(&dir, runtime);
    let mut host = FakeHost::default();
    host.view(&session, View::Idle);

    let before = summarize(&runtime);
    let first: ReconcileReport = reconcile(&mut runtime, &host, None).expect("first reconcile");
    let second: ReconcileReport = reconcile(&mut runtime, &host, None).expect("second reconcile");
    let after = summarize(&runtime);

    assert_eq!(first, second, "the same journal yields the same report");
    assert_eq!(before, after, "a no-op reconcile writes nothing");
    assert_eq!(first.needs_operator.len(), 1);
    assert_eq!(
        host.state_calls().len(),
        2,
        "each pass consults the host once"
    );
}

// ---------------------------------------------------------------------------
// Telemetry sidecar
// ---------------------------------------------------------------------------

#[test]
fn telemetry_never_changes_the_wave_or_the_checkpoint() {
    let source = plan_source(&[]);

    let (plain_dir, mut plain_runtime, plain_plan) = run_fixture(&source);
    let plain_profile = profile(&source, None);
    let plain_host = FakeHost::default();
    let plain = dispatch_wave(
        &mut plain_runtime,
        &plain_plan,
        &plain_profile,
        &plain_host,
        0,
        None,
    )
    .expect("the untraced wave dispatches");

    let (traced_dir, mut traced_runtime, traced_plan) = run_fixture(&source);
    let traced_profile = profile(&source, None);
    let traced_host = FakeHost::default();
    let mut writer = TelemetryWriter::open(traced_dir.path()).expect("open telemetry");
    let traced = dispatch_wave(
        &mut traced_runtime,
        &traced_plan,
        &traced_profile,
        &traced_host,
        0,
        Some(&mut writer),
    )
    .expect("the traced wave dispatches");

    assert_eq!(plain, traced, "every field of the report is unchanged");
    assert_eq!(
        fs::read(plain_dir.path().join("checkpoint.json")).expect("plain checkpoint"),
        fs::read(traced_dir.path().join("checkpoint.json")).expect("traced checkpoint"),
        "the ledger is byte-identical with and without telemetry"
    );
    assert!(writer.health().degraded.is_none());
    assert!(writer.health().observations_written > 0);
}

#[cfg(target_os = "linux")]
#[test]
fn a_broken_telemetry_path_leaves_the_wave_and_the_checkpoint_intact() {
    let source = plan_source(&[]);
    let (_plain_dir, mut plain_runtime, plain_plan) = run_fixture(&source);
    let plain_profile = profile(&source, None);
    let plain_host = FakeHost::default();
    let plain = dispatch_wave(
        &mut plain_runtime,
        &plain_plan,
        &plain_profile,
        &plain_host,
        0,
        None,
    )
    .expect("the untraced wave dispatches");

    let (_broken_dir, mut broken_runtime, broken_plan) = run_fixture(&source);
    let broken_profile = profile(&source, None);
    let broken_host = FakeHost::default();
    // `/dev/full` accepts the open and fails every write with ENOSPC.
    let mut writer = TelemetryWriter::open_file("/dev/full").expect("open /dev/full");
    let broken = dispatch_wave(
        &mut broken_runtime,
        &broken_plan,
        &broken_profile,
        &broken_host,
        0,
        Some(&mut writer),
    )
    .expect("a telemetry failure cannot fail the wave");

    assert_eq!(plain, broken);
    assert!(writer.health().failed_writes > 0);
    assert!(writer.health().degraded.is_some());
    let snapshot = broken_runtime.snapshot().expect("snapshot");
    assert_eq!(
        snapshot.run().dispatches(),
        2,
        "the ledger committed both reservations"
    );
}

#[test]
fn a_wave_writes_the_expected_observations() {
    let source = plan_source(&[]);
    let (dir, mut runtime, plan) = run_fixture(&source);
    let profile = profile(&source, None);
    let host = FakeHost::default();
    let mut writer = TelemetryWriter::open(dir.path()).expect("open telemetry");
    dispatch_wave(&mut runtime, &plan, &profile, &host, 0, Some(&mut writer))
        .expect("the wave dispatches");
    let report = TelemetryReader::read(writer.path()).expect("read telemetry");
    assert!(report.is_clean(), "{:?}", report.faults);

    let kinds: Vec<&str> = report
        .observations
        .iter()
        .map(|observation| observation.event.kind())
        .collect();
    assert_eq!(
        kinds,
        [
            "dispatch_wave_started",
            "spawn_requested",
            "spawn_confirmed",
            "prompt_requested",
            "prompt_accepted",
            "spawn_requested",
            "spawn_confirmed",
            "prompt_requested",
            "prompt_accepted",
            "conductor_usage",
            "dispatch_wave_finished",
        ]
    );
    for observation in &report.observations {
        assert_eq!(
            observation.role,
            metatron_host_opencode::telemetry::Role::Conductor
        );
        assert_eq!(observation.run_id, RUN_ID);
        assert!(
            observation.attempt_id.is_some()
                || observation.event.kind().contains("wave")
                || observation.event.kind() == "conductor_usage"
        );
    }

    assert!(matches!(
        &report.observations[2].event,
        TelemetryEvent::SpawnConfirmed { .. }
    ));

    let TelemetryEvent::ConductorUsage { usage } = &report.observations[9].event else {
        panic!("expected conductor usage");
    };
    assert_eq!(usage.tokens, None, "the conductor owns no host session");
    assert_eq!(usage.token_source, TokenSource::Unknown);
    assert_eq!(
        usage.unknown,
        Some(metatron_host_opencode::telemetry::UnknownReason::ConductorNotHosted)
    );

    let TelemetryEvent::DispatchWaveFinished {
        outcome,
        reserved,
        held,
    } = &report.observations[10].event
    else {
        panic!("expected a finished wave");
    };
    assert_eq!(*outcome, metatron_host_opencode::telemetry::PassOutcome::Ok);
    assert_eq!(*reserved, Some(2));
    assert_eq!(*held, Some(0));
}

#[test]
fn reconcile_writes_the_observed_session_state() {
    let source = plan_source(&[]);
    let (dir, mut runtime, _plan) = run_fixture(&source);
    let revision = runtime.snapshot().expect("snapshot").revision();
    let reserved = runtime.reserve(revision, "a").expect("reserve commits");
    let attempt = reserved.value.attempt.clone();
    let session = SessionId::for_attempt(&attempt);

    let mut host = FakeHost::default();
    host.create_session(&spec_for(&session, "a"))
        .expect("the host creates the session");
    host.prompt(&session, &Prompt::text("work"))
        .expect("the host admits the prompt");

    let mut runtime = reopen(&dir, runtime);
    host.view(&session, View::Terminal(ExecutionOutcome::Succeeded));

    let mut writer = TelemetryWriter::open(dir.path()).expect("open telemetry");
    let report = reconcile(&mut runtime, &host, Some(&mut writer)).expect("reconcile runs");
    assert_eq!(report.reconciled.len(), 1);

    let telemetry = TelemetryReader::read(writer.path()).expect("read telemetry");
    assert!(telemetry.is_clean(), "{:?}", telemetry.faults);
    let kinds: Vec<&str> = telemetry
        .observations
        .iter()
        .map(|observation| observation.event.kind())
        .collect();
    assert_eq!(
        kinds,
        [
            "session_observed",
            "worker_usage",
            "worker_exit",
            "reconcile_finished"
        ]
    );
    for record in &telemetry.observations[1..3] {
        assert_eq!(record.attempt_id.as_ref(), Some(&attempt));
        assert_eq!(record.role, metatron_host_opencode::telemetry::Role::Worker);
    }
    assert!(matches!(&telemetry.observations[1].event,
        TelemetryEvent::WorkerUsage { usage } if usage.tokens.is_none()));
    let TelemetryEvent::SessionObserved { state } = &telemetry.observations[0].event else {
        panic!("expected a session observation");
    };
    assert_eq!(
        state,
        &metatron_host_opencode::telemetry::ObservedState::Terminal
    );
    assert_eq!(
        telemetry.observations[0].attempt_id.as_ref(),
        Some(&attempt)
    );
}

// ---------------------------------------------------------------------------
// Routed waves
// ---------------------------------------------------------------------------

#[test]
fn a_routed_wave_reserves_the_frozen_route_and_records_resolved_evidence() {
    let source = plan_source(&[]);
    let (_dir, mut runtime, plan) = activated_run(&source);
    let profile = profile(&source, None);
    let host = FakeHost::default();
    let routes = RouteTable::new()
        .with("a", route("host-a"))
        .with("b", route("host-b"));

    let report = dispatch_routed_wave(&mut runtime, &plan, &profile, &host, 0, &routes, None)
        .expect("the routed wave dispatches");

    assert_eq!(report.reserved.len(), 2);
    let created = host.created();
    assert_eq!(created.len(), 2);
    assert!(
        host.models().is_empty(),
        "the route travels on the create, not on a model switch"
    );

    for (index, reserved) in report.reserved.iter().enumerate() {
        let task = reserved.task.as_str();
        let expected = route(if task == "a" { "host-a" } else { "host-b" });
        let dispatch = reserved
            .route
            .as_ref()
            .expect("a routed wave reports the route it used");
        assert_eq!(dispatch.binding, expected);
        assert_eq!(
            dispatch.evidence,
            RouteEvidence::Resolved(ModelRef::new(BACKEND, expected.model.as_str()))
        );
        assert_eq!(dispatch.evidence.as_str(), "resolved");
        assert_eq!(
            created[index].model,
            ModelRef::new(BACKEND, expected.model.as_str())
        );
    }

    let snapshot = runtime.snapshot().expect("snapshot");
    assert_eq!(snapshot.run().occupied_slots(), 2);
    assert_eq!(snapshot.run().dispatches(), 2);
    assert_eq!(
        snapshot.run().routing_policy_digest(),
        Some("a".repeat(64).as_str())
    );
    assert_eq!(snapshot.run().checkpoint().version(), 4);

    let routing = routing_events(snapshot.run());
    assert_eq!(routing.len(), 3, "one activation and one route per task");
    assert!(matches!(routing[0], RoutingEvent::Activated(_)));
    for event in &routing[1..] {
        let RoutingEvent::Reserved(routed) = event else {
            panic!("only reservations follow the activation");
        };
        assert_eq!(routed.intent, RouteIntent::Primary);
        assert_eq!(routed.chain_index, 0);
        assert_eq!(routed.policy_digest, "a".repeat(64));
        assert_eq!(routed.provider, BACKEND);
    }
}

#[test]
fn a_routed_wave_refuses_a_task_without_a_frozen_route() {
    let source = plan_source(&[]);
    let (_dir, mut runtime, plan) = activated_run(&source);
    let profile = profile(&source, None);
    let host = FakeHost::default();
    let before = summarize(&runtime);
    let routes = RouteTable::new().with("a", route("host-a"));

    let error = dispatch_routed_wave(&mut runtime, &plan, &profile, &host, 0, &routes, None)
        .expect_err("task b has no route");

    assert_eq!(error.code(), "routing.dispatch.route");
    assert_eq!(error.task(), Some("b"));
    assert!(error.reserved().is_empty());
    assert!(
        host.created().is_empty(),
        "the route table is checked before anything is written"
    );
    assert_eq!(
        summarize(&runtime),
        before,
        "a refused wave commits nothing"
    );
}

#[test]
fn a_mismatched_resolved_model_stops_before_the_prompt() {
    let source = plan_source(&[]);
    let (_dir, mut runtime, plan) = activated_run(&source);
    // A target of one admits only `a`, so the mismatch is the wave's first event.
    let profile = profile(&source, Some(1));
    let mut host = FakeHost::default();
    host.create_model(ModelRef::new(BACKEND, "some-other-model"));
    let routes = RouteTable::new().with("a", route("host-a"));

    let error = dispatch_routed_wave(&mut runtime, &plan, &profile, &host, 0, &routes, None)
        .expect_err("the host answered with another model");

    assert_eq!(error.code(), "routing.dispatch.host");
    assert!(error.reserved().is_empty());
    assert_eq!(error.task(), Some("a"));
    match error {
        DispatchError::Host { ambiguity, .. } => {
            assert!(
                matches!(ambiguity, SpawnRecord::Recorded),
                "the unsettled spawn must be journaled: {ambiguity:?}"
            );
        }
        other => panic!("expected a host error, got {other:?}"),
    }
    assert!(
        host.prompts().is_empty(),
        "a route the host did not honour is never prompted"
    );

    let snapshot = runtime.snapshot().expect("snapshot");
    assert!(
        snapshot.run().events().iter().any(|event| matches!(
            &event.kind,
            EventKind::Trusted(TrustedAction::SpawnAmbiguous(id)) if id == &attempt("a", 1)
        )),
        "the unsettled spawn is in the journal, not only in the report"
    );
    assert_eq!(snapshot.run().dispatches(), 1);
}

#[test]
fn an_unreported_model_dispatches_without_evidence() {
    let source = plan_source(&[]);
    let (_dir, mut runtime, plan) = activated_run(&source);
    let profile = profile(&source, None);
    let mut host = FakeHost::default();
    host.omit_model();
    let routes = RouteTable::new()
        .with("a", route("host-a"))
        .with("b", route("host-b"));

    let report = dispatch_routed_wave(&mut runtime, &plan, &profile, &host, 0, &routes, None)
        .expect("an absent model identity is not a refusal");

    assert_eq!(report.reserved.len(), 2);
    for reserved in &report.reserved {
        let dispatch = reserved
            .route
            .as_ref()
            .expect("the route is still recorded");
        assert_eq!(dispatch.evidence, RouteEvidence::Unreported);
        assert_eq!(dispatch.evidence.as_str(), "unreported");
    }
    let created = host.created();
    assert_eq!(created[0].model, ModelRef::new(BACKEND, "host-a"));
    assert_eq!(created[1].model, ModelRef::new(BACKEND, "host-b"));
    assert_eq!(host.prompts().len(), 2);
}

#[test]
fn a_plain_wave_fails_closed_once_routing_is_active() {
    let source = plan_source(&[]);
    let (_dir, mut runtime, plan) = activated_run(&source);
    let profile = profile(&source, None);
    let host = FakeHost::default();
    let before = summarize(&runtime);

    let error = dispatch_wave(&mut runtime, &plan, &profile, &host, 0, None)
        .expect_err("an active policy forbids a plain reservation");

    assert_eq!(error.code(), "routing.dispatch.reserve");
    assert_eq!(error.task(), Some("a"));
    assert!(error.reserved().is_empty());
    assert!(
        host.created().is_empty(),
        "nothing reaches the host without a route"
    );
    assert_eq!(summarize(&runtime), before);

    let replacement = metatron_host_opencode::dispatch_selected_wave(
        &mut runtime,
        &plan,
        &profile,
        &host,
        0,
        metatron_host_opencode::WaveSelection {
            routes: None,
            exclude_task: Some("a"),
        },
        None,
    )
    .expect_err("a replacement wave is still subject to the active policy");
    assert_eq!(replacement.code(), "routing.dispatch.reserve");
    assert_eq!(replacement.task(), Some("b"));
    assert!(host.created().is_empty());
    assert_eq!(summarize(&runtime), before);
}
