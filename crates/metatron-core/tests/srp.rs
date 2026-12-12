use metatron_core::lifecycle::{AttemptId, TaskState, WorkerIdentity};
use metatron_core::plan::{Mode, Role, ValidatedPlan};
use metatron_core::srp::{
    DecisionEffect, RequestOutcome, RequestState, SpecialistProfile, SpecialistRequest,
    SrpDecision, SrpEngine, SrpEnv, SrpError, SrpLimits, SrpOutcome, SrpRecord, SrpRelease,
    SrpRequestId, TaskSnapshot,
};
use serde_json::{Value, json};

fn plan() -> ValidatedPlan {
    let source = json!({
        "mode": "Standard",
        "max_parallel": 4,
        "max_dispatches": 12,
        "tasks": [
            {
                "id": "write",
                "role": "FORGE",
                "archangel": "MICHAEL",
                "goal": "Implement the parser",
                "depends_on": [],
                "reads": ["src/a.rs"],
                "writes": ["src/a.rs"],
                "checks": ["Test"],
                "skills": ["rust", "serde"]
            },
            {
                "id": "docs",
                "role": "ARCHITECT",
                "archangel": "RAZIEL",
                "goal": "Document the parser",
                "depends_on": [],
                "reads": ["README.md"],
                "writes": ["README.md"],
                "checks": ["Review"],
                "skills": ["docs"]
            },
            {
                "id": "read",
                "role": "SCOUT",
                "archangel": "URIEL",
                "goal": "Research the format",
                "depends_on": [],
                "reads": ["src"],
                "writes": [],
                "checks": ["Review"],
                "skills": ["search"]
            }
        ]
    })
    .to_string();
    ValidatedPlan::parse(&source).unwrap()
}

fn worker() -> WorkerIdentity {
    WorkerIdentity {
        handle: "h1".into(),
        actor: "actor1".into(),
    }
}

fn other_worker() -> WorkerIdentity {
    WorkerIdentity {
        handle: "h2".into(),
        actor: "actor2".into(),
    }
}

fn snapshot(task: &str) -> TaskSnapshot {
    TaskSnapshot::new(task, TaskState::Running, 1).with_worker(worker())
}

fn env(task: &str) -> SrpEnv {
    SrpEnv::new(snapshot(task)).with_dispatch_credits(3)
}

fn request(task: &str, number: u8, role: Role) -> SpecialistRequest {
    SpecialistRequest {
        requester: worker(),
        attempt: AttemptId {
            run_id: "run-1".into(),
            task: task.into(),
            number,
        },
        requested: SpecialistProfile {
            role,
            skills: vec!["rust".into()],
        },
        goal: "Unblock the implementation".into(),
        blocker: "Need a second opinion".into(),
        evidence: "The test fails intermittently".into(),
        attempts_made: number.saturating_sub(1),
        proposed_reads: Vec::new(),
        proposed_writes: Vec::new(),
        deliverable: "A focused patch".into(),
    }
}

fn approve(id: SrpRequestId, role: Role, skills: &[&str]) -> SrpDecision {
    SrpDecision {
        request: id,
        actor: "conductor".into(),
        outcome: SrpOutcome::Approve {
            specialist: SpecialistProfile {
                role,
                skills: skills.iter().map(|skill| (*skill).into()).collect(),
            },
            brief: "Take the next attempt".into(),
        },
    }
}

fn guide(id: SrpRequestId) -> SrpDecision {
    SrpDecision {
        request: id,
        actor: "conductor".into(),
        outcome: SrpOutcome::Guide {
            guidance: "Narrow the failing case first".into(),
        },
    }
}

fn redirect(id: SrpRequestId, task: &str) -> SrpDecision {
    SrpDecision {
        request: id,
        actor: "conductor".into(),
        outcome: SrpOutcome::Redirect {
            task: task.into(),
            guidance: "The documentation task owns this".into(),
        },
    }
}

fn defer(id: SrpRequestId) -> SrpDecision {
    SrpDecision {
        request: id,
        actor: "conductor".into(),
        outcome: SrpOutcome::Defer {
            reason: "Blocked until the upstream API lands".into(),
        },
    }
}

fn self_resolve(id: SrpRequestId) -> SrpDecision {
    SrpDecision {
        request: id,
        actor: "conductor".into(),
        outcome: SrpOutcome::SelfResolve {
            reason: "The worker has enough evidence to continue".into(),
        },
    }
}

fn submit(
    engine: &mut SrpEngine,
    plan: &ValidatedPlan,
    env: &SrpEnv,
    task: &str,
    request: SpecialistRequest,
) -> Result<RequestOutcome, SrpError> {
    debug_assert_eq!(request.attempt.task, task);
    engine.submit_request(plan, env, &worker(), request)
}

fn recorded(
    engine: &mut SrpEngine,
    plan: &ValidatedPlan,
    env: &SrpEnv,
    task: &str,
) -> SrpRequestId {
    let role = match task {
        "write" => Role::Forge,
        "docs" => Role::Architect,
        _ => Role::Scout,
    };
    match submit(engine, plan, env, task, request(task, 1, role)).unwrap() {
        RequestOutcome::Recorded(id) => id,
        RequestOutcome::Duplicate(id) => panic!("unexpected duplicate {id:?}"),
    }
}

#[test]
fn duplicate_collapse_precedes_the_open_cap_so_a_lost_ack_is_idempotent() {
    let plan = plan();
    let mut engine = SrpEngine::new("run-1", Mode::Lite);
    let id = recorded(&mut engine, &plan, &env("write"), "write");
    assert_eq!(engine.open_requests(), engine.limits().open_requests);

    // Re-submitting the acknowledged request must return the same id rather
    // than a cap error, or the adapter cannot recover from a lost ack.
    assert_eq!(
        submit(
            &mut engine,
            &plan,
            &env("write"),
            "write",
            request("write", 1, Role::Forge)
        ),
        Ok(RequestOutcome::Duplicate(id))
    );
    assert_eq!(engine.audit().len(), 1);
}

#[test]
fn decision_rejects_a_mismatched_task_snapshot() {
    let plan = plan();
    let mut engine = SrpEngine::for_plan("run-1", &plan);
    let id = recorded(&mut engine, &plan, &env("write"), "write");

    assert_eq!(
        engine.decide(&plan, &env("docs"), guide(id)),
        Err(SrpError::SnapshotMismatch)
    );
    assert_eq!(engine.request_state(id), Some(RequestState::Open));
}

#[test]
fn records_a_valid_request_and_grants_nothing() {
    let plan = plan();
    let mut engine = SrpEngine::for_plan("run-1", &plan);
    let id = recorded(&mut engine, &plan, &env("write"), "write");

    assert_eq!(id.0, 1);
    assert_eq!(engine.recorded(), 1);
    assert_eq!(engine.open_requests(), 1);
    assert_eq!(engine.request_state(id), Some(RequestState::Open));
    assert_eq!(engine.audit().len(), 1);
    assert!(engine.live_grant("write").is_none());
    assert_eq!(engine.reservation_ref("write"), None);
}

#[test]
fn forged_identity_or_closed_attempt_is_rejected_without_an_event() {
    let plan = plan();
    let mut engine = SrpEngine::for_plan("run-1", &plan);
    let base = request("write", 1, Role::Forge);

    assert_eq!(
        engine.submit_request(&plan, &env("write"), &other_worker(), base.clone()),
        Err(SrpError::SenderMismatch)
    );

    let mut wrong_run = base.clone();
    wrong_run.attempt.run_id = "run-2".into();
    assert_eq!(
        submit(&mut engine, &plan, &env("write"), "write", wrong_run),
        Err(SrpError::UnknownAttempt)
    );

    let mut wrong_number = base.clone();
    wrong_number.attempt.number = 2;
    assert_eq!(
        submit(&mut engine, &plan, &env("write"), "write", wrong_number),
        Err(SrpError::UnknownAttempt)
    );

    let mut closed = env("write");
    closed.task.attempt_open = false;
    assert_eq!(
        submit(&mut engine, &plan, &closed, "write", base.clone()),
        Err(SrpError::UnknownAttempt)
    );

    let mut ambiguous = env("write");
    ambiguous.task.ambiguous = true;
    assert_eq!(
        submit(&mut engine, &plan, &ambiguous, "write", base.clone()),
        Err(SrpError::UnboundWorker)
    );

    let mut reconciling = env("write");
    reconciling.task.in_reconcile = true;
    assert_eq!(
        submit(&mut engine, &plan, &reconciling, "write", base.clone()),
        Err(SrpError::UnboundWorker)
    );

    let mut unbound = env("write");
    unbound.task.bound_worker = None;
    assert_eq!(
        submit(&mut engine, &plan, &unbound, "write", base),
        Err(SrpError::UnboundWorker)
    );

    assert_eq!(engine.audit().len(), 0);
    assert_eq!(engine.recorded(), 0);
}

#[test]
fn request_scope_must_be_a_declared_task_scope() {
    let plan = plan();

    let cases: Vec<fn(&mut SpecialistRequest)> = vec![
        |request| request.proposed_reads = vec!["src/other.rs".into()],
        |request| request.proposed_writes = vec!["src/other.rs".into()],
        |request| request.proposed_reads = vec!["README.md".into()],
        |request| request.proposed_reads = vec![".".into()],
        |request| request.proposed_writes = vec![".".into()],
        |request| request.proposed_reads = vec![" ".into()],
        |request| {
            request.proposed_reads = vec!["src/a.rs".into()];
            request.proposed_writes = vec!["src/a.rs".into()];
        },
        |request| {
            request.proposed_reads = vec!["src/a.rs".into(); 9];
        },
    ];

    for mutate in cases {
        let mut engine = SrpEngine::for_plan("run-1", &plan);
        let mut request = request("write", 1, Role::Forge);
        mutate(&mut request);
        assert_eq!(
            submit(&mut engine, &plan, &env("write"), "write", request),
            Err(SrpError::ScopeExpansion)
        );
        assert_eq!(engine.audit().len(), 0);
    }

    let mut engine = SrpEngine::for_plan("run-1", &plan);
    let mut valid = request("write", 1, Role::Forge);
    valid.proposed_reads = vec!["src/a.rs".into()];
    valid.proposed_writes = vec!["src/a.rs".into()];
    // The same scope in both proposals is rejected as a duplicate above, so a
    // write proposal alone is the valid shape.
    valid.proposed_reads = Vec::new();
    assert!(matches!(
        submit(&mut engine, &plan, &env("write"), "write", valid),
        Ok(RequestOutcome::Recorded(_))
    ));
}

#[test]
fn open_and_run_caps_bound_request_amplification() {
    let plan = plan();
    let mut engine = SrpEngine::for_plan("run-1", &plan);

    let write_id = recorded(&mut engine, &plan, &env("write"), "write");
    let docs_id = recorded(&mut engine, &plan, &env("docs"), "docs");
    assert_eq!(engine.open_requests(), 2);

    let mut third = request("read", 1, Role::Scout);
    third.blocker = "Need a different opinion".into();
    assert_eq!(
        submit(&mut engine, &plan, &env("read"), "read", third),
        Err(SrpError::OpenRequestLimit)
    );

    engine.decide(&plan, &env("docs"), guide(docs_id)).unwrap();
    assert_eq!(engine.open_requests(), 1);

    let mut read_request = request("read", 1, Role::Scout);
    read_request.blocker = "Need a different opinion".into();
    let read_id = match submit(&mut engine, &plan, &env("read"), "read", read_request).unwrap() {
        RequestOutcome::Recorded(id) => id,
        other => panic!("{other:?}"),
    };
    engine.decide(&plan, &env("read"), guide(read_id)).unwrap();
    engine
        .decide(&plan, &env("write"), guide(write_id))
        .unwrap();
    assert_eq!(engine.open_requests(), 0);

    for index in 0..3 {
        let mut fresh = request("write", 1, Role::Forge);
        fresh.evidence = format!("fresh evidence {index}");
        let id = match submit(&mut engine, &plan, &env("write"), "write", fresh).unwrap() {
            RequestOutcome::Recorded(id) => id,
            other => panic!("{other:?}"),
        };
        engine.decide(&plan, &env("write"), guide(id)).unwrap();
    }
    assert_eq!(engine.recorded(), 6);

    let mut over_budget = request("write", 1, Role::Forge);
    over_budget.evidence = "one more observation".into();
    assert_eq!(
        submit(&mut engine, &plan, &env("write"), "write", over_budget),
        Err(SrpError::RequestBudgetExhausted)
    );
}

#[test]
fn one_open_request_per_attempt_is_enforced() {
    let plan = plan();
    let mut engine = SrpEngine::for_plan("run-1", &plan);
    recorded(&mut engine, &plan, &env("write"), "write");

    let mut second = request("write", 1, Role::Forge);
    second.blocker = "A different blocker".into();
    second.requested.role = Role::Architect;
    assert_eq!(
        submit(&mut engine, &plan, &env("write"), "write", second),
        Err(SrpError::OpenRequestLimit)
    );
    assert_eq!(engine.audit().len(), 1);
}

#[test]
fn duplicate_open_requests_collapse_without_a_new_event() {
    let plan = plan();
    let mut engine = SrpEngine::for_plan("run-1", &plan);
    let first = recorded(&mut engine, &plan, &env("write"), "write");

    let duplicate = submit(
        &mut engine,
        &plan,
        &env("write"),
        "write",
        request("write", 1, Role::Forge),
    )
    .unwrap();
    assert_eq!(duplicate, RequestOutcome::Duplicate(first));
    assert_eq!(engine.audit().len(), 1);
    assert_eq!(engine.recorded(), 1);
}

#[test]
fn closed_request_requires_fresh_evidence() {
    let plan = plan();
    let mut engine = SrpEngine::for_plan("run-1", &plan);
    let first = recorded(&mut engine, &plan, &env("write"), "write");
    engine.decide(&plan, &env("write"), guide(first)).unwrap();

    let duplicate = submit(
        &mut engine,
        &plan,
        &env("write"),
        "write",
        request("write", 1, Role::Forge),
    )
    .unwrap();
    assert_eq!(duplicate, RequestOutcome::Duplicate(first));
    assert_eq!(engine.audit().len(), 2);

    let mut fresh = request("write", 1, Role::Forge);
    fresh.evidence = "A new negative observation".into();
    assert!(matches!(
        submit(&mut engine, &plan, &env("write"), "write", fresh),
        Ok(RequestOutcome::Recorded(_))
    ));
}

#[test]
fn requester_cannot_decide_and_only_one_decision_is_recorded() {
    let plan = plan();
    let mut engine = SrpEngine::for_plan("run-1", &plan);
    let id = recorded(&mut engine, &plan, &env("write"), "write");

    let mut by_actor = guide(id);
    by_actor.actor = worker().actor;
    assert_eq!(
        engine.decide(&plan, &env("write"), by_actor),
        Err(SrpError::RequesterCannotDecide)
    );

    let mut by_handle = guide(id);
    by_handle.actor = worker().handle;
    assert_eq!(
        engine.decide(&plan, &env("write"), by_handle),
        Err(SrpError::RequesterCannotDecide)
    );

    engine.decide(&plan, &env("write"), guide(id)).unwrap();
    assert_eq!(
        engine.decide(&plan, &env("write"), guide(id)),
        Err(SrpError::RequestAlreadyDecided)
    );
    assert_eq!(
        engine.decide(&plan, &env("write"), guide(SrpRequestId(999))),
        Err(SrpError::UnknownRequest)
    );
    assert_eq!(engine.request_state(id), Some(RequestState::Guided));
    assert_eq!(engine.decided_by(id), Some("conductor"));
}

#[test]
fn all_five_decisions_close_exactly_once() {
    let plan = plan();
    let mut engine = SrpEngine::for_plan("run-1", &plan);
    let redirect_env = env("write").with_redirect_target(snapshot("docs"));

    let approve_id = recorded(&mut engine, &plan, &env("write"), "write");
    let effect = engine
        .decide(
            &plan,
            &env("write"),
            approve(approve_id, Role::Forge, &["debug"]),
        )
        .unwrap();
    assert!(matches!(effect, DecisionEffect::Granted(_)));
    assert_eq!(
        engine.request_state(approve_id),
        Some(RequestState::Approved)
    );
    assert!(engine.live_grant("write").is_some());

    close_case(
        &mut engine,
        &plan,
        &redirect_env,
        1,
        guide,
        RequestState::Guided,
    );
    close_case(
        &mut engine,
        &plan,
        &redirect_env,
        2,
        |id| redirect(id, "docs"),
        RequestState::Redirected,
    );
    close_case(
        &mut engine,
        &plan,
        &redirect_env,
        3,
        defer,
        RequestState::Deferred,
    );
    close_case(
        &mut engine,
        &plan,
        &redirect_env,
        4,
        self_resolve,
        RequestState::SelfResolved,
    );
}

fn close_case(
    engine: &mut SrpEngine,
    plan: &ValidatedPlan,
    env: &SrpEnv,
    index: usize,
    decide: impl Fn(SrpRequestId) -> SrpDecision + Copy,
    expected: RequestState,
) {
    let mut fresh = request("write", 1, Role::Forge);
    fresh.evidence = format!("decision case {index}");
    let id = match submit(engine, plan, env, "write", fresh).unwrap() {
        RequestOutcome::Recorded(id) => id,
        other => panic!("{other:?}"),
    };
    let effect = engine.decide(plan, env, decide(id)).unwrap();
    assert_eq!(effect, DecisionEffect::Closed(expected));
    assert_eq!(engine.request_state(id), Some(expected));
    assert_eq!(
        engine.decide(plan, env, guide(id)),
        Err(SrpError::RequestAlreadyDecided)
    );
}

#[test]
fn approve_creates_a_grant_without_dispatching_or_charging() {
    let plan = plan();
    let mut engine = SrpEngine::for_plan("run-1", &plan);
    let id = recorded(&mut engine, &plan, &env("write"), "write");
    let audit_before = engine.audit().len();

    let env = env("write").with_dispatch_credits(1);
    let effect = engine
        .decide(&plan, &env, approve(id, Role::Forge, &["debug"]))
        .unwrap();

    assert_eq!(
        effect,
        DecisionEffect::Granted(metatron_core::srp::SpecialistGrantRef { request: id })
    );
    assert_eq!(engine.audit().len(), audit_before + 1);
    assert_eq!(engine.recorded(), 1);
    assert_eq!(engine.open_requests(), 0);
    assert_eq!(engine.open_grants(), 1);
    let grant = engine.live_grant("write").unwrap();
    assert_eq!(grant.request, id);
    assert_eq!(grant.consumed_by, None);
    assert!(!grant.released);
    assert_eq!(
        engine.reservation_ref("write"),
        Some(metatron_core::srp::SpecialistGrantRef { request: id })
    );
}

#[test]
fn approve_requires_a_dispatch_credit() {
    let plan = plan();
    let mut engine = SrpEngine::for_plan("run-1", &plan);
    let id = recorded(&mut engine, &plan, &env("write"), "write");

    let broke = env("write").with_dispatch_credits(0);
    assert_eq!(
        engine.decide(&plan, &broke, approve(id, Role::Forge, &["debug"])),
        Err(SrpError::DispatchBudgetEmpty)
    );
    assert_eq!(engine.request_state(id), Some(RequestState::Open));
    assert!(engine.live_grant("write").is_none());
    assert_eq!(engine.audit().len(), 1);
}

#[test]
fn read_only_specialist_cannot_take_a_write_task() {
    let plan = plan();
    let mut engine = SrpEngine::for_plan("run-1", &plan);
    let id = recorded(&mut engine, &plan, &env("write"), "write");

    for role in [Role::Scout, Role::Oracle, Role::Sentinel] {
        assert_eq!(
            engine.decide(&plan, &env("write"), approve(id, role, &["debug"])),
            Err(SrpError::IncompatibleRole)
        );
    }
    assert_eq!(engine.request_state(id), Some(RequestState::Open));
}

#[test]
fn identical_specialist_profile_is_rejected() {
    let plan = plan();
    let mut engine = SrpEngine::for_plan("run-1", &plan);
    let id = recorded(&mut engine, &plan, &env("write"), "write");

    // The plan task has role FORGE with ["rust", "serde"]; ordering is not a
    // different executor.
    assert_eq!(
        engine.decide(
            &plan,
            &env("write"),
            approve(id, Role::Forge, &["serde", "rust"])
        ),
        Err(SrpError::IdenticalProfile)
    );
    assert_eq!(engine.request_state(id), Some(RequestState::Open));

    assert!(matches!(
        engine.decide(
            &plan,
            &env("write"),
            approve(id, Role::Forge, &["rust", "serde", "debug"])
        ),
        Ok(DecisionEffect::Granted(_))
    ));
}

#[test]
fn live_grant_must_be_used_before_another_can_replace_it() {
    let plan = plan();
    let mut engine = SrpEngine::for_plan("run-1", &plan);
    let first = recorded(&mut engine, &plan, &env("write"), "write");
    engine
        .decide(
            &plan,
            &env("write"),
            approve(first, Role::Forge, &["debug"]),
        )
        .unwrap();
    let reference = engine.reservation_ref("write").unwrap();

    let mut second = request("write", 1, Role::Forge);
    second.evidence = "A second blocker observation".into();
    let second = match submit(&mut engine, &plan, &env("write"), "write", second).unwrap() {
        RequestOutcome::Recorded(id) => id,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        engine.decide(
            &plan,
            &env("write"),
            approve(second, Role::Forge, &["debug"])
        ),
        Err(SrpError::LiveGrantExists)
    );

    let wrong_task = AttemptId {
        run_id: "run-1".into(),
        task: "docs".into(),
        number: 2,
    };
    assert_eq!(
        engine.consume_grant(&reference, &wrong_task),
        Err(SrpError::GrantTaskMismatch)
    );

    let next = AttemptId {
        run_id: "run-1".into(),
        task: "write".into(),
        number: 2,
    };
    for (run_id, number) in [("run-2", 2), ("run-1", 1), ("run-1", 3)] {
        let other = AttemptId {
            run_id: run_id.into(),
            number,
            ..next.clone()
        };
        let count = engine.audit().len();
        assert!(engine.consume_grant(&reference, &other).is_err());
        assert_eq!(engine.audit().len(), count);
        assert_eq!(engine.reservation_ref("write"), Some(reference));
    }
    engine.consume_grant(&reference, &next).unwrap();
    assert_eq!(
        engine.consume_grant(&reference, &next),
        Err(SrpError::GrantConsumed)
    );
    assert_eq!(engine.reservation_ref("write"), None);
    assert_eq!(engine.open_grants(), 0);
}

#[test]
fn grant_release_is_audited_and_terminal() {
    let plan = plan();
    let mut engine = SrpEngine::for_plan("run-1", &plan);
    let id = recorded(&mut engine, &plan, &env("write"), "write");
    engine
        .decide(&plan, &env("write"), approve(id, Role::Forge, &["debug"]))
        .unwrap();
    let reference = engine.reservation_ref("write").unwrap();

    engine
        .release_grant(SrpRelease {
            request: id,
            actor: "conductor".into(),
            reason: "The task reached a terminal state".into(),
        })
        .unwrap();
    assert!(engine.live_grant("write").is_none());
    assert!(matches!(
        engine.audit().last(),
        Some(SrpRecord::Released { .. })
    ));

    assert_eq!(
        engine.release_grant(SrpRelease {
            request: id,
            actor: "conductor".into(),
            reason: "Again".into(),
        }),
        Err(SrpError::GrantReleased)
    );

    let next = AttemptId {
        run_id: "run-1".into(),
        task: "write".into(),
        number: 2,
    };
    assert_eq!(
        engine.consume_grant(&reference, &next),
        Err(SrpError::GrantReleased)
    );
    // The historical decision is unaffected by release.
    assert_eq!(engine.request_state(id), Some(RequestState::Approved));
}

#[test]
fn redirect_requires_a_known_non_terminal_other_task() {
    let plan = plan();
    let mut engine = SrpEngine::for_plan("run-1", &plan);
    let id = recorded(&mut engine, &plan, &env("write"), "write");

    assert_eq!(
        engine.decide(&plan, &env("write"), redirect(id, "write")),
        Err(SrpError::InvalidRedirect)
    );
    assert_eq!(
        engine.decide(&plan, &env("write"), redirect(id, "docs")),
        Err(SrpError::InvalidRedirect)
    );

    let mut terminal = snapshot("docs");
    terminal.state = TaskState::Verified;
    let terminal_env = env("write").with_redirect_target(terminal);
    assert_eq!(
        engine.decide(&plan, &terminal_env, redirect(id, "docs")),
        Err(SrpError::InvalidRedirect)
    );

    let missing_env =
        env("write").with_redirect_target(TaskSnapshot::new("missing", TaskState::Running, 1));
    assert_eq!(
        engine.decide(&plan, &missing_env, redirect(id, "missing")),
        Err(SrpError::InvalidRedirect)
    );

    let valid_env = env("write").with_redirect_target(snapshot("docs"));
    assert_eq!(
        engine.decide(&plan, &valid_env, redirect(id, "docs")),
        Ok(DecisionEffect::Closed(RequestState::Redirected))
    );
}

#[test]
fn decision_fields_are_bounded() {
    let plan = plan();
    let mut engine = SrpEngine::for_plan("run-1", &plan);
    let id = recorded(&mut engine, &plan, &env("write"), "write");
    let long = "x".repeat(513);

    let mut blank_actor = guide(id);
    blank_actor.actor = " ".into();
    assert_eq!(
        engine.decide(&plan, &env("write"), blank_actor),
        Err(SrpError::InvalidDecisionField)
    );

    let mut long_brief = approve(id, Role::Forge, &["debug"]);
    if let SrpOutcome::Approve { brief, .. } = &mut long_brief.outcome {
        *brief = long.clone();
    }
    assert_eq!(
        engine.decide(&plan, &env("write"), long_brief),
        Err(SrpError::InvalidDecisionField)
    );

    let mut long_guidance = guide(id);
    if let SrpOutcome::Guide { guidance } = &mut long_guidance.outcome {
        *guidance = long.clone();
    }
    assert_eq!(
        engine.decide(&plan, &env("write"), long_guidance),
        Err(SrpError::InvalidDecisionField)
    );

    let mut blank_reason = defer(id);
    if let SrpOutcome::Defer { reason } = &mut blank_reason.outcome {
        *reason = " ".into();
    }
    assert_eq!(
        engine.decide(&plan, &env("write"), blank_reason),
        Err(SrpError::InvalidDecisionField)
    );

    assert_eq!(engine.request_state(id), Some(RequestState::Open));
    assert_eq!(engine.audit().len(), 1);
}

#[test]
fn request_fields_are_bounded() {
    let plan = plan();

    let cases: Vec<fn(&mut SpecialistRequest)> = vec![
        |request| request.goal.clear(),
        |request| request.goal = "x".repeat(513),
        |request| request.evidence = "x".repeat(513),
        |request| request.deliverable = "x".repeat(513),
        |request| request.blocker = "x".repeat(513),
        |request| request.blocker = "x".repeat(257),
        |request| request.attempts_made = 1,
        |request| request.attempts_made = 4,
        |request| request.requested.skills = (0..9).map(|index| format!("s{index}")).collect(),
        |request| request.requested.skills = vec!["x".repeat(65)],
        |request| request.requested.skills = vec!["rust".into(), "rust".into()],
        |request| request.requested.skills = vec![" ".into()],
    ];

    for mutate in cases {
        let mut engine = SrpEngine::for_plan("run-1", &plan);
        let mut request = request("write", 1, Role::Forge);
        mutate(&mut request);
        let error = submit(&mut engine, &plan, &env("write"), "write", request).unwrap_err();
        assert!(
            matches!(
                error,
                SrpError::InvalidField | SrpError::InvalidAttemptsMade | SrpError::InvalidProfile
            ),
            "unexpected error {error:?}"
        );
        assert_eq!(engine.audit().len(), 0);
    }
}

#[test]
fn request_after_final_attempt_is_rejected() {
    let plan = plan();
    let mut engine = SrpEngine::for_plan("run-1", &plan);

    let mut exhausted = TaskSnapshot::new("write", TaskState::Failed, 3).with_worker(worker());
    exhausted.attempt_open = true;
    let env = SrpEnv::new(exhausted).with_dispatch_credits(2);

    assert_eq!(
        submit(
            &mut engine,
            &plan,
            &env,
            "write",
            request("write", 3, Role::Forge)
        ),
        Err(SrpError::TaskCannotAttempt)
    );
    assert_eq!(engine.audit().len(), 0);
}

#[test]
fn cancel_clears_open_requests_and_releases_grants() {
    let plan = plan();
    let mut engine = SrpEngine::for_plan("run-1", &plan);
    let approved = recorded(&mut engine, &plan, &env("write"), "write");
    engine
        .decide(
            &plan,
            &env("write"),
            approve(approved, Role::Forge, &["debug"]),
        )
        .unwrap();

    let mut open = request("docs", 1, Role::Architect);
    open.requested.skills = vec!["docs".into()];
    let open_id = match submit(&mut engine, &plan, &env("docs"), "docs", open).unwrap() {
        RequestOutcome::Recorded(id) => id,
        other => panic!("{other:?}"),
    };

    engine.cancel().unwrap();
    assert_eq!(engine.open_requests(), 0);
    assert!(engine.live_grant("write").is_none());
    assert_eq!(engine.request_state(approved), Some(RequestState::Approved));
    assert!(matches!(engine.audit().last(), Some(SrpRecord::Cancelled)));

    assert_eq!(
        engine.decide(&plan, &env("docs"), guide(open_id)),
        Err(SrpError::RunCancelled)
    );
    engine.cancel().unwrap();
    assert_eq!(engine.audit().last(), Some(&SrpRecord::Cancelled));
}

#[test]
fn replay_reconstructs_state_and_rejects_tampering() {
    let plan = plan();
    let mut engine = SrpEngine::for_plan("run-1", &plan);
    let write = recorded(&mut engine, &plan, &env("write"), "write");

    let mut docs = request("docs", 1, Role::Architect);
    docs.requested.skills = vec!["docs".into()];
    let docs = match submit(&mut engine, &plan, &env("docs"), "docs", docs).unwrap() {
        RequestOutcome::Recorded(id) => id,
        other => panic!("{other:?}"),
    };

    engine
        .decide(
            &plan,
            &env("write"),
            approve(write, Role::Forge, &["debug"]),
        )
        .unwrap();
    engine
        .release_grant(SrpRelease {
            request: write,
            actor: "conductor".into(),
            reason: "Task verified".into(),
        })
        .unwrap();
    engine.decide(&plan, &env("docs"), guide(docs)).unwrap();

    let records = engine.audit().to_vec();
    let replayed = SrpEngine::replay(&plan, "run-1", &records).unwrap();
    assert_eq!(replayed.audit(), engine.audit());
    assert_eq!(replayed.recorded(), engine.recorded());
    assert_eq!(replayed.open_requests(), engine.open_requests());
    assert_eq!(replayed.request_state(write), engine.request_state(write));
    assert_eq!(replayed.request_state(docs), engine.request_state(docs));
    assert_eq!(replayed.live_grant("write"), engine.live_grant("write"));

    let decision_before_request = &records[2..];
    assert_eq!(
        SrpEngine::replay(&plan, "run-1", decision_before_request).unwrap_err(),
        SrpError::UnknownRequest
    );

    let duplicate_request = vec![records[0].clone(), records[0].clone()];
    assert_eq!(
        SrpEngine::replay(&plan, "run-1", &duplicate_request).unwrap_err(),
        SrpError::ReplayMismatch
    );

    let duplicate_decision = [records[0].clone(), records[2].clone(), records[2].clone()];
    assert_eq!(
        SrpEngine::replay(&plan, "run-1", &duplicate_decision).unwrap_err(),
        SrpError::RequestAlreadyDecided
    );

    assert_eq!(
        SrpEngine::replay(&plan, "run-2", &records).unwrap_err(),
        SrpError::UnknownAttempt
    );
}

#[test]
fn decisions_serialize_with_external_tags() {
    let decision = approve(SrpRequestId(7), Role::Forge, &["debug"]);
    let value = serde_json::to_value(&decision).unwrap();
    assert_eq!(value["request"], 7);
    assert_eq!(
        value["outcome"]["approve"]["brief"],
        "Take the next attempt"
    );
    assert_eq!(value["outcome"]["approve"]["specialist"]["role"], "FORGE");
    let round: SrpDecision = serde_json::from_value(value).unwrap();
    assert_eq!(round, decision);

    let request = request("write", 1, Role::Forge);
    let value: Value = serde_json::to_value(&request).unwrap();
    assert_eq!(value["attempt"]["run_id"], "run-1");
    let mut with_unknown = value;
    with_unknown["unexpected"] = json!(true);
    assert!(serde_json::from_value::<SpecialistRequest>(with_unknown).is_err());
}

#[test]
fn limits_follow_the_mode() {
    assert_eq!(
        SrpLimits::for_mode(Mode::Lite),
        SrpLimits {
            open_requests: 1,
            open_grants: 1,
            requests_per_run: 2,
        }
    );
    assert_eq!(
        SrpLimits::for_mode(Mode::Standard),
        SrpLimits {
            open_requests: 2,
            open_grants: 2,
            requests_per_run: 6,
        }
    );
    assert_eq!(
        SrpLimits::for_mode(Mode::Orchestra),
        SrpLimits {
            open_requests: 4,
            open_grants: 4,
            requests_per_run: 12,
        }
    );
}

#[test]
fn lite_mode_allows_only_one_open_request() {
    let plan = plan();
    let mut engine = SrpEngine::new("run-1", Mode::Lite);
    recorded(&mut engine, &plan, &env("write"), "write");

    let mut docs = request("docs", 1, Role::Architect);
    docs.requested.skills = vec!["docs".into()];
    assert_eq!(
        submit(&mut engine, &plan, &env("docs"), "docs", docs),
        Err(SrpError::OpenRequestLimit)
    );
}
