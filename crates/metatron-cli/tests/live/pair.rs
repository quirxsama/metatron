//! Test-only embedding. The recording has exactly two fixed writes per turn.
use super::*;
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
use std::process::ExitCode;

struct Side<'a> {
    repo: &'a Repo,
    probe: Probe,
    own: &'static str,
    other: &'static str,
}

impl<'a> Side<'a> {
    fn new(repo: &'a Repo, side: &str, own: &'static str, other: &'static str) -> Self {
        let mut plan: Value = serde_json::from_str(PLAN).unwrap();
        plan["tasks"][0]["goal"] = json!(format!("fixture-{side}"));
        plan["tasks"][0]["writes"] = json!([own]);
        let (probe, _) = init_route(repo, repo.run_id, &plan.to_string(), "fixture", "recording");
        Self {
            repo,
            probe,
            own,
            other,
        }
    }
}

struct Recording<'a>([Side<'a>; 2]);

impl Recording<'_> {
    fn side(&self, id: &SessionId) -> &Side<'_> {
        self.0.iter().find(|s| s.probe.session == *id).unwrap()
    }
}

impl NormalHost for Recording<'_> {
    fn worker_report(
        &self,
        c: &Candidate<'_>,
    ) -> Result<(WorkerIdentity, WorkerReport), BoundaryRefusal> {
        let side = self.side(&SessionId::for_attempt(c.attempt));
        let worker = WorkerIdentity {
            handle: side.probe.session.to_string(),
            actor: c.context.backend.clone(),
        };
        assert_eq!(
            side.probe
                .state(&side.probe.session)
                .unwrap()
                .terminal_outcome(),
            Some(&ExecutionOutcome::Succeeded)
        );
        Ok((
            worker.clone(),
            WorkerReport {
                worker,
                attempt: c.attempt.clone(),
                artifact: strings(&side.repo.assigned, &["rev-parse", "HEAD"]),
                usage: Usage::Unknown,
            },
        ))
    }

    fn integration(&self, c: &Candidate<'_>) -> Result<Integration, BoundaryRefusal> {
        Ok(Integration {
            attempt: c.attempt.clone(),
            candidate: c.head.as_str().into(),
            artifact: c.head.clone(),
            integrator: "fixture-integrator".into(),
            evidence: format!("selected:{}", c.head.as_str()),
        })
    }

    fn verification(&self, c: &Candidate<'_>) -> Result<Verification, BoundaryRefusal> {
        let side = self.side(&SessionId::for_attempt(c.attempt));
        let path = side.own;
        let blob = format!("{}:{path}", c.head.as_str());
        assert_eq!(
            strings(&side.repo.assigned, &["show", &blob]),
            path.trim_end_matches(".txt")
        );
        assert_eq!(
            strings(
                &side.repo.assigned,
                &["diff", "--name-only", c.base.as_str(), c.head.as_str()]
            ),
            path
        );
        Ok(Verification {
            attempt: c.attempt.clone(),
            checks: vec![CheckObservation {
                attempt: c.attempt.clone(),
                artifact: c.head.clone(),
                name: "Test".into(),
                runner: "fixture-runner".into(),
                outcome: CheckOutcome::Passed,
                evidence: blob,
            }],
            review: ReviewObservation {
                attempt: c.attempt.clone(),
                artifact: c.head.clone(),
                reviewer: "fixture-reviewer".into(),
                role: Role::Sentinel,
                outcome: ReviewOutcome::Accepted,
                evidence: format!("scope:{path}"),
            },
        })
    }

    fn verify_join(&self, c: &JoinCandidate<'_>) -> Result<JoinEvidence, BoundaryRefusal> {
        for side in &self.0 {
            let blob = format!("{}:{}", c.head.as_str(), side.own);
            assert_eq!(
                strings(c.root, &["show", &blob]),
                side.own.trim_end_matches(".txt")
            );
        }
        assert_eq!(
            strings(c.root, &["ls-tree", "--name-only", c.head.as_str()]),
            "left.txt\nright.txt\ntracked.txt"
        );
        Ok(JoinEvidence {
            artifact: c.head.clone(),
            integrator: "fixture-integrator".into(),
            runner: "fixture-runner".into(),
            check: CheckOutcome::Passed,
            check_evidence: "both expected blobs".into(),
            reviewer: "fixture-reviewer".into(),
            role: Role::Sentinel,
            review: ReviewOutcome::Accepted,
            review_evidence: "exact joined paths".into(),
        })
    }

    fn check_boundary(
        &self,
        context: &RunContext,
        task: &Task,
        spec: &SessionSpec,
        _: &PromptMetadata,
    ) -> Result<PathBuf, BoundaryRefusal> {
        let side = self.side(&spec.id);
        assert_eq!(context.run_id, side.repo.run_id);
        assert_eq!(task.writes, [side.own]);
        assert_eq!(spec.model, ModelRef::new("fixture", "recording"));
        assert_eq!(Path::new(&spec.directory), side.repo.assigned);
        Ok(side.repo.assigned.clone())
    }
}

impl Host for Recording<'_> {
    fn create_session(&self, spec: &SessionSpec) -> Result<SessionState, HostError> {
        let side = self.side(&spec.id);
        let mut spec = spec.clone();
        spec.agent = Some("build".into());
        spec.permissions = vec![
            PermissionRule::new("*", "*", PermissionEffect::Deny),
            PermissionRule::new("edit", side.own, PermissionEffect::Allow),
        ];
        let client = &side.probe.client;
        let state = client.create_session(&spec)?;
        side.probe.created.set(true);
        for (resource, expected) in [
            (side.own, PermissionEffect::Allow),
            (side.other, PermissionEffect::Deny),
        ] {
            assert_eq!(
                client.evaluate_permission(&spec.id, "build", "edit", &[resource])?,
                expected
            );
        }
        Ok(state)
    }
    fn prompt(&self, id: &SessionId, prompt: &Prompt) -> Result<Admission, HostError> {
        self.side(id).probe.prompt(id, prompt)
    }
    fn set_model(&self, _: &SessionId, _: &ModelRef) -> Result<(), HostError> {
        panic!("no model switch")
    }
    fn state(&self, id: &SessionId) -> Result<SessionState, HostError> {
        self.side(id).probe.state(id)
    }
}

pub(super) fn scoped_pair_fixture() {
    let left = Repo::new("sha1");
    let right = normal::sibling(&left);
    let host = Recording([
        Side::new(&left, "left", "left.txt", "right.txt"),
        Side::new(&right, "right", "right.txt", "left.txt"),
    ]);
    let command = |action: &str| {
        let mut cmd = cli();
        cmd.args(["normal", action, "--source"])
            .arg(&left.source)
            .arg("--baseline")
            .arg(&left.baseline);
        for repo in [&left, &right] {
            cmd.args(["--input", repo.run_id])
                .arg(&repo.assigned)
                .arg(&repo.state);
        }
        cmd
    };
    let execute = |cmd: Command| {
        assert_eq!(
            run_with_host(cmd.get_args().map(OsStr::to_owned), &host),
            ExitCode::SUCCESS
        );
    };
    execute(command("dispatch-wave"));
    for side in &host.0 {
        let messages = wait_for_tools(&side.probe);
        assert_eq!(
            tool_results(&messages),
            [
                ("write", Some(side.own), "completed"),
                ("write", Some(side.other), "edit"),
            ]
        );
        assert_eq!(
            strings(&side.repo.assigned, &["status", "--porcelain", "--ignored"]),
            format!("?? {}", side.own)
        );
        assert_eq!(
            fs::read_to_string(side.repo.assigned.join(side.own)).unwrap(),
            format!("{}\n", side.own.trim_end_matches(".txt"))
        );
        let mut runtime = reopen_repo(side.repo, 4);
        let report = poll_checkout(&mut runtime, &host, None).unwrap();
        assert_eq!(report.reconciled[0].outcome, ReconcileOutcome::Stopped);
        let snapshot = runtime.snapshot().unwrap();
        assert_eq!(snapshot.run().dispatches(), 1);
        assert_eq!(
            snapshot.run().pending_exit("build").unwrap().1,
            WorkerExit::Completed
        );
    }
    // The controller captures exactly the two observed writes. No session
    // gets Git access, and the synthetic review identities exist only here.
    let mut tips = Vec::new();
    for side in &host.0 {
        normal::commit(side.repo, side.own);
        let tip = strings(&side.repo.assigned, &["rev-parse", "HEAD"]);
        for stage in ["report", "integrate", "verify"] {
            let preview = success(output(&mut side.repo.normal("preview")));
            assert_eq!(preview["stage"], stage);
            assert_eq!(preview["candidate"], tip);
            execute(side.repo.normal("step"));
        }
        assert_eq!(
            success(output(&mut side.repo.normal("preview")))["delivery_commit"],
            tip
        );
        tips.push(tip);
    }
    let joined = left._scratch.path().join("joined");
    Repo::add_linked(&left.source, &joined, &tips[0]);
    strings(
        &joined,
        &[
            "-c",
            "user.name=Join",
            "-c",
            "user.email=join@example.invalid",
            "merge",
            "--no-edit",
            &tips[1],
        ],
    );
    let mut inspect = command("join");
    let result = success(output(inspect.arg("--repo").arg(&joined)));
    assert_eq!(result["verified"], false);
    assert_eq!(result["changed_paths"], json!(["left.txt", "right.txt"]));
    let mut verify = command("verify-join");
    verify.arg("--repo").arg(&joined);
    execute(verify);
    assert_eq!(strings(&left.source, &["rev-parse", "HEAD"]), left.baseline);
    assert_eq!(
        strings(&left.source, &["status", "--porcelain", "--ignored"]),
        ""
    );
    for side in &host.0 {
        side.probe
            .client
            .delete_session(&side.probe.session)
            .unwrap();
        side.probe.created.set(false);
    }
}
