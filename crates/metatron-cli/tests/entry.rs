#![cfg(target_os = "linux")]

use std::{
    ffi::OsStr,
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use serde_json::{Value, json};
use tempfile::TempDir;

const PLAN: &str = r#"{
    "mode":"Lite", "max_parallel":1, "max_dispatches":1,
    "tasks":[{
        "id":"build", "role":"FORGE", "archangel":"MICHAEL", "goal":"Implement",
        "depends_on":[], "reads":[], "writes":[], "checks":["Test"], "skills":[]
    }]
}"#;

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_metatron"))
}

fn output(cmd: &mut Command) -> Output {
    cmd.output().unwrap()
}

fn success(result: Output) -> Value {
    assert_eq!(result.status.code(), Some(0), "{result:?}");
    assert!(result.stderr.is_empty(), "{result:?}");
    serde_json::from_slice(&result.stdout).unwrap()
}

fn refusal(result: Output, exit: i32, code: &str) {
    assert_eq!(result.status.code(), Some(exit), "{result:?}");
    assert!(result.stdout.is_empty(), "{result:?}");
    assert!(!String::from_utf8_lossy(&result.stderr).contains("secret-marker"));
    let error: Value = serde_json::from_slice(&result.stderr).unwrap();
    assert_eq!(error["error"]["code"], code);
}

fn git(root: &Path, args: &[&OsStr]) -> String {
    let result = Command::new("/usr/bin/git")
        .current_dir(root)
        .env_clear()
        .envs([
            ("LC_ALL", "C"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    String::from_utf8(result.stdout).unwrap().trim().to_owned()
}

fn strings(root: &Path, args: &[&str]) -> String {
    git(root, &args.iter().map(OsStr::new).collect::<Vec<_>>())
}

fn private(path: &Path) {
    fs::DirBuilder::new().mode(0o700).create(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

struct Repo {
    _scratch: TempDir,
    source: PathBuf,
    assigned: PathBuf,
    metadata: PathBuf,
    plan: PathBuf,
    state: PathBuf,
    baseline: String,
}

impl Repo {
    fn new(format: &str) -> Self {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let source = root.join("source");
        let assigned = root.join("assigned tree");
        let metadata = root.join("git-data");
        let plan = root.join("plan.json");
        let state = root.join("private state");
        fs::create_dir(&source).unwrap();
        git(
            &source,
            &[
                "init".as_ref(),
                "--object-format".as_ref(),
                format.as_ref(),
                "--separate-git-dir".as_ref(),
                metadata.as_os_str(),
            ],
        );
        fs::write(source.join("tracked.txt"), "baseline\n").unwrap();
        strings(&source, &["add", "tracked.txt"]);
        strings(
            &source,
            &[
                "-c",
                "user.name=Entry test",
                "-c",
                "user.email=entry@example.invalid",
                "commit",
                "-m",
                "baseline",
            ],
        );
        let baseline = strings(&source, &["rev-parse", "HEAD"]);
        Self::add_linked(&source, &assigned, &baseline);
        fs::write(&plan, PLAN).unwrap();
        private(&state);
        Self {
            _scratch: scratch,
            source,
            assigned,
            metadata,
            plan,
            state,
            baseline,
        }
    }

    fn add_linked(source: &Path, assigned: &Path, baseline: &str) {
        git(
            source,
            &[
                "worktree".as_ref(),
                "add".as_ref(),
                "--detach".as_ref(),
                assigned.as_os_str(),
                baseline.as_ref(),
            ],
        );
    }

    fn command(
        &self,
        subcommand: &str,
        source: &Path,
        assigned: &Path,
        baseline: &str,
        state: &Path,
        id: &str,
    ) -> Command {
        let mut cmd = cli();
        cmd.arg(subcommand);
        if subcommand == "init" {
            cmd.arg(&self.plan);
        }
        cmd.arg("--run-id")
            .arg(id)
            .arg("--state")
            .arg(state)
            .arg("--repo")
            .arg(assigned)
            .arg("--baseline")
            .arg(baseline)
            .arg("--source")
            .arg(source);
        cmd
    }

    fn run(&self, subcommand: &str) -> Command {
        self.command(
            subcommand,
            &self.source,
            &self.assigned,
            &self.baseline,
            &self.state,
            "entry-run",
        )
    }
}

#[test]
fn validate_imports_legacy_and_rejects_invalid_inputs_without_echoing_them() {
    let scratch = tempfile::tempdir().unwrap();
    let file = scratch.path().join("secret-marker.json");
    fs::write(&file, PLAN).unwrap();
    assert_eq!(
        success(output(cli().arg("validate").arg(&file))),
        json!({"valid": true})
    );
    let normalized = success(output(cli().arg("validate").arg(&file).arg("--emit-v2")));
    assert_eq!(normalized["plan_version"], 2);
    assert_eq!(normalized["tasks"][0]["id"], "build");

    refusal(
        output(
            cli()
                .arg("validate")
                .arg(&file)
                .args(["--emit-v2", "--emit-v2"]),
        ),
        2,
        "usage",
    );
    for data in [
        b"{\"secret-marker\":1}".to_vec(),
        vec![b' '; 256 * 1024 + 1],
    ] {
        fs::write(&file, data).unwrap();
        refusal(output(cli().arg("validate").arg(&file)), 1, "invalid_plan");
    }
    refusal(
        output(cli().arg("validate").arg(scratch.path())),
        1,
        "invalid_plan",
    );
    let fifo = scratch.path().join("fifo");
    rustix::fs::mknodat(
        rustix::fs::CWD,
        &fifo,
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::RUSR,
        0,
    )
    .unwrap();
    refusal(output(cli().arg("validate").arg(fifo)), 1, "invalid_plan");
}

#[test]
fn init_and_status_use_the_same_binding_across_processes_without_overwriting() {
    for format in ["sha1", "sha256"] {
        let repo = Repo::new(format);
        let init = success(output(&mut repo.run("init")));
        assert_eq!(init["revision"], 0);
        assert!(init.get("observerCommand").is_none());

        let checkpoint = repo.state.join("checkpoint.json");
        let original = fs::read(&checkpoint).unwrap();
        let status = success(output(&mut repo.run("status")));
        for field in [
            "revision",
            "dispatches",
            "occupiedSlots",
            "unreconciledAttempts",
        ] {
            assert_eq!(status[field], 0);
        }
        assert_eq!(status["state"], "running");
        assert_eq!(status["ready"], json!(["build"]));
        let args = status["observerCommand"].as_array().unwrap();
        assert_eq!(args.len(), 7);
        assert_eq!(
            args[..4],
            [
                json!("metatron-mcp"),
                json!(repo.state),
                json!("observer"),
                json!("entry-run")
            ]
        );
        assert!(args[4].as_str().unwrap().starts_with("git-observer-v1:"));
        assert_eq!(args[5..], [json!(repo.assigned), json!(format)]);
        refusal(
            output(repo.run("status").args(["--run-id", "secret-marker"])),
            2,
            "usage",
        );
        refusal(output(&mut repo.run("init")), 1, "state_not_empty");
        assert_eq!(fs::read(checkpoint).unwrap(), original);
    }
}

#[test]
fn status_refuses_independently_supplied_wrong_identity_and_dirty_checkout() {
    let repo = Repo::new("sha1");
    success(output(&mut repo.run("init")));
    let sibling = repo.state.with_file_name("sibling");
    Repo::add_linked(&repo.source, &sibling, &repo.baseline);
    for (source, assigned, baseline, id, error) in [
        (
            &repo.source,
            &repo.assigned,
            repo.baseline.as_str(),
            "secret-marker",
            "checkpoint_unavailable",
        ),
        (
            &repo.source,
            &sibling,
            repo.baseline.as_str(),
            "entry-run",
            "checkpoint_unavailable",
        ),
        (
            &sibling,
            &repo.assigned,
            repo.baseline.as_str(),
            "entry-run",
            "checkpoint_unavailable",
        ),
        (
            &repo.source,
            &repo.assigned,
            &repo.baseline[..7],
            "entry-run",
            "git_binding_rejected",
        ),
    ] {
        refusal(
            output(&mut repo.command("status", source, assigned, baseline, &repo.state, id)),
            1,
            error,
        );
    }
    fs::write(repo.assigned.join("secret-marker"), "dirty").unwrap();
    refusal(output(&mut repo.run("status")), 1, "worktree_dirty");
}

#[test]
fn init_refuses_dirty_unsupported_or_mismatched_inputs_before_publication() {
    let repo = Repo::new("sha1");
    fs::write(repo.assigned.join("secret-marker"), "dirty").unwrap();
    refusal(output(&mut repo.run("init")), 1, "worktree_dirty");
    fs::remove_file(repo.assigned.join("secret-marker")).unwrap();

    strings(
        &repo.source,
        &["config", "core.hooksPath", "/secret-marker"],
    );
    refusal(output(&mut repo.run("init")), 1, "git_binding_rejected");
    strings(&repo.source, &["config", "--unset", "core.hooksPath"]);

    let mut plan: Value = serde_json::from_str(PLAN).unwrap();
    plan["plan_version"] = json!(2);
    plan["run_id"] = json!("secret-marker");
    fs::write(&repo.plan, plan.to_string()).unwrap();
    refusal(output(&mut repo.run("init")), 1, "lifecycle_rejected");
    assert!(fs::read_dir(&repo.state).unwrap().next().is_none());
}

#[test]
fn init_requires_an_empty_private_directory_outside_checkouts_and_git_metadata() {
    let repo = Repo::new("sha1");
    let inside_source = repo.source.join("state");
    let inside_assigned = repo.assigned.join("state");
    let inside_metadata = repo.metadata.join("state");
    let world = repo.state.with_file_name("world");
    for dir in [&inside_source, &inside_assigned, &inside_metadata, &world] {
        private(dir);
    }
    fs::set_permissions(&world, fs::Permissions::from_mode(0o750)).unwrap();
    let alias = repo.state.with_file_name("alias");
    symlink(&repo.state, &alias).unwrap();
    for dir in [
        &inside_source,
        &inside_assigned,
        &inside_metadata,
        &world,
        &alias.join("."),
    ] {
        refusal(
            output(&mut repo.command(
                "init",
                &repo.source,
                &repo.assigned,
                &repo.baseline,
                dir,
                "entry-run",
            )),
            1,
            "invalid_state",
        );
    }
    fs::write(repo.state.join("legacy.json"), "{}").unwrap();
    refusal(output(&mut repo.run("init")), 1, "state_not_empty");
    assert_eq!(fs::read_dir(&repo.state).unwrap().count(), 1);
}

#[test]
fn status_does_not_make_an_unused_state_directory_ineligible_for_init() {
    let repo = Repo::new("sha1");
    refusal(output(&mut repo.run("status")), 1, "checkpoint_unavailable");
    assert!(fs::read_dir(&repo.state).unwrap().next().is_none());
    assert_eq!(success(output(&mut repo.run("init")))["revision"], 0);
}

#[test]
fn init_rejects_an_umask_that_would_publish_inaccessible_state() {
    let repo = Repo::new("sha1");
    let init_with_umask = |mask| {
        let cmd = repo.run("init");
        output(
            Command::new("/bin/sh")
                .args(["-c", "umask \"$1\"; shift; exec \"$@\"", "entry-test", mask])
                .arg(cmd.get_program())
                .args(cmd.get_args()),
        )
    };
    refusal(init_with_umask("0777"), 1, "invalid_umask");
    assert!(fs::read_dir(&repo.state).unwrap().next().is_none());
    assert_eq!(success(init_with_umask("0077"))["revision"], 0);
    for file in ["checkpoint.json", "checkpoint.lock"] {
        let mode = fs::metadata(repo.state.join(file))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "{file}");
    }
    assert_eq!(success(output(&mut repo.run("status")))["revision"], 0);
}

#[test]
fn status_refuses_legacy_checkpoint_without_creating_a_native_lock() {
    let repo = Repo::new("sha1");
    let checkpoint = repo.state.join("checkpoint.json");
    let lock = repo.state.join("checkpoint.lock");
    fs::write(&checkpoint, r#"{"version":3}"#).unwrap();
    fs::set_permissions(&checkpoint, fs::Permissions::from_mode(0o600)).unwrap();

    refusal(output(&mut repo.run("status")), 1, "checkpoint_unavailable");
    assert!(!lock.exists());
    assert_eq!(fs::read_to_string(checkpoint).unwrap(), r#"{"version":3}"#);
}

#[test]
fn competing_initializers_publish_only_one_run() {
    let repo = Repo::new("sha1");
    let start = || {
        repo.run("init")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let first = start();
    let second = start();
    let mut results = [
        first.wait_with_output().unwrap(),
        second.wait_with_output().unwrap(),
    ];
    results.sort_by_key(|result| result.status.code());
    let [winner, loser] = results;
    assert_eq!(success(winner)["revision"], 0);
    refusal(loser, 1, "state_not_empty");
    assert_eq!(success(output(&mut repo.run("status")))["revision"], 0);
}

// ---------------------------------------------------------------------------
// routing compile (§3.9)
// ---------------------------------------------------------------------------

const ROUTING_PLAN: &str = r#"{
    "mode":"Standard", "max_parallel":4, "max_dispatches":12,
    "tasks":[{
        "id":"build", "role":"FORGE", "archangel":"MICHAEL", "goal":"Implement",
        "depends_on":[], "reads":[], "writes":[], "checks":["Test"], "skills":[]
    }]
}"#;

const ROUTING_SNAPSHOT: &str = r#"{
    "snapshot_version":1, "observed_at_unix_s":1700000000,
    "host":{"features":{"catalog_complete":true}},
    "providers":[{"provider_id":"opencode","auth_status":"ready","models":[
        {"model_id":"host-m-a","availability":"available",
         "capabilities":{"tool_calling":false,"structured_output":true}},
        {"model_id":"host-m-b","availability":"available",
         "capabilities":{"tool_calling":false,"structured_output":true}}
    ]}]
}"#;

fn routing_preset() -> Value {
    json!({
        "preset_version": 1,
        "preset_id": "community-default",
        "selection_mode": "preferred",
        "unknown_capability_policy": "allow_unknown",
        "freshness": {"capability_ttl_s": 60, "availability_ttl_s": 300},
        "models": [
            {"id":"m-a","provider":"opencode","model":"host-m-a","cost_tier":"standard","family":null},
            {"id":"m-b","provider":"opencode","model":"host-m-b","cost_tier":"economy","family":null}
        ],
        "routes": [{
            "route_id":"forge-default","class":"implementation",
            "primary":"m-a","fallbacks":["m-b"]
        }],
        "fallback": {
            "on_route_failure":"next_fallback",
            "on_attempt_failure":"retry_same",
            "max_fallbacks":3,
            "max_escalations":0
        },
        "spend": {"max_dispatches":12,"max_cost_tier":"premium"}
    })
}

struct Routing {
    scratch: TempDir,
    preset: PathBuf,
    plan: PathBuf,
    snapshot: PathBuf,
}

impl Routing {
    fn new() -> Self {
        let scratch = tempfile::tempdir().unwrap();
        let preset = scratch.path().join("preset.json");
        let plan = scratch.path().join("plan.json");
        let snapshot = scratch.path().join("snapshot.json");
        fs::write(&preset, routing_preset().to_string()).unwrap();
        fs::write(&plan, ROUTING_PLAN).unwrap();
        fs::write(&snapshot, ROUTING_SNAPSHOT).unwrap();
        Self {
            scratch,
            preset,
            plan,
            snapshot,
        }
    }

    fn command(&self) -> Command {
        let mut cmd = cli();
        cmd.args(["routing", "compile"]);
        cmd
    }

    fn compile(&self) -> Command {
        let mut cmd = self.command();
        cmd.arg("--preset")
            .arg(&self.preset)
            .arg("--plan")
            .arg(&self.plan);
        cmd
    }
}

#[test]
fn routing_compile_prints_one_policy_and_check_writes_nothing() {
    let routing = Routing::new();
    let first = output(&mut routing.compile());
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    assert!(first.stderr.is_empty(), "{first:?}");
    let policy: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(policy["policy_version"], 1);
    assert_eq!(policy["preset_id"], "community-default");
    assert_eq!(policy["decisions"][0]["task"], "build");
    assert_eq!(policy["valid_until_unix_s"], Value::Null);
    assert_eq!(policy["policy_digest"].as_str().unwrap().len(), 64);
    // stdout is exactly one canonical object plus its newline.
    assert!(first.stdout.ends_with(b"\n"));
    assert_eq!(
        first.stdout[..first.stdout.len() - 1]
            .iter()
            .filter(|b| **b == b'\n')
            .count(),
        0
    );

    let again = output(&mut routing.compile());
    assert_eq!(first.stdout, again.stdout, "compile is not byte-identical");

    let out = routing.scratch.path().join("policy.json");
    let checked = output(routing.compile().arg("--check").arg("--out").arg(&out));
    assert_eq!(checked.status.code(), Some(0), "{checked:?}");
    assert!(!out.exists(), "--check wrote an artifact");
    let report: Value = serde_json::from_slice(&checked.stdout).unwrap();
    assert_eq!(report["valid"], true);
    assert_eq!(report["policy_digest"], policy["policy_digest"]);

    let written = output(routing.compile().arg("--out").arg(&out));
    assert_eq!(written.status.code(), Some(0), "{written:?}");
    let bytes = fs::read(&out).unwrap();
    assert_eq!(bytes, &first.stdout[..first.stdout.len() - 1]);
    let report: Value = serde_json::from_slice(&written.stdout).unwrap();
    assert_eq!(report["policy_digest"], policy["policy_digest"]);

    // A snapshot changes validity and is recorded by digest.
    let with_snapshot = output(routing.compile().arg("--snapshot").arg(&routing.snapshot));
    assert_eq!(with_snapshot.status.code(), Some(0), "{with_snapshot:?}");
    let policy: Value = serde_json::from_slice(&with_snapshot.stdout).unwrap();
    assert_eq!(policy["valid_until_unix_s"], json!(1_700_000_300u64));
    assert_eq!(
        policy["capability_snapshot_digest"].as_str().unwrap().len(),
        64
    );
}

#[test]
fn routing_compile_maps_refusals_to_the_documented_exit_codes() {
    let routing = Routing::new();

    let invalid = routing.scratch.path().join("invalid.json");
    fs::write(&invalid, "{\"preset_version\":1}").unwrap();
    refusal(
        output(
            routing
                .command()
                .arg("--preset")
                .arg(&invalid)
                .arg("--plan")
                .arg(&routing.plan),
        ),
        2,
        "routing.preset.invalid",
    );

    let mut versioned = routing_preset();
    versioned["preset_version"] = json!(2);
    fs::write(&invalid, versioned.to_string()).unwrap();
    refusal(
        output(
            routing
                .command()
                .arg("--preset")
                .arg(&invalid)
                .arg("--plan")
                .arg(&routing.plan),
        ),
        5,
        "routing.preset.unsupported_version",
    );

    let mut costly = routing_preset();
    costly["spend"]["max_cost_tier"] = json!("economy");
    fs::write(&invalid, costly.to_string()).unwrap();
    refusal(
        output(
            routing
                .command()
                .arg("--preset")
                .arg(&invalid)
                .arg("--plan")
                .arg(&routing.plan),
        ),
        3,
        "routing.spend.cost_tier",
    );

    let mut required = routing_preset();
    required["routes"][0]["requires"] = json!(["tool_calling"]);
    fs::write(&invalid, required.to_string()).unwrap();
    let result = output(
        routing
            .command()
            .arg("--preset")
            .arg(&invalid)
            .arg("--plan")
            .arg(&routing.plan)
            .arg("--snapshot")
            .arg(&routing.snapshot),
    );
    refusal(result, 3, "routing.capability.unsatisfied");

    let missing = routing.scratch.path().join("absent.json");
    refusal(
        output(routing.compile().arg("--snapshot").arg(&missing)),
        4,
        "routing.snapshot.io",
    );

    let bad_plan = routing.scratch.path().join("bad-plan.json");
    fs::write(&bad_plan, "{\"secret-marker\":1}").unwrap();
    refusal(
        output(
            routing
                .command()
                .arg("--preset")
                .arg(&routing.preset)
                .arg("--plan")
                .arg(&bad_plan),
        ),
        2,
        "invalid_plan",
    );

    refusal(
        output(cli().args(["routing", "compile", "--preset"])),
        2,
        "usage",
    );
}

#[test]
fn routing_compile_rejects_conflicting_usage_and_unknown_subcommands() {
    let routing = Routing::new();
    refusal(
        output(routing.compile().arg("--preset").arg(&routing.preset)),
        2,
        "usage",
    );
    refusal(output(routing.compile().arg("--unknown")), 2, "usage");
    refusal(output(cli().arg("routing")), 2, "usage");
    refusal(output(cli().args(["routing", "preview"])), 2, "usage");
}

// ---------------------------------------------------------------------------
// routing preview and routing status (§3.4, §3.5, §3.9)
// ---------------------------------------------------------------------------

const OTHER_ROUTING_PLAN: &str = r#"{
    "mode":"Standard", "max_parallel":4, "max_dispatches":12,
    "tasks":[{
        "id":"audit", "role":"FORGE", "archangel":"MICHAEL", "goal":"Audit",
        "depends_on":[], "reads":[], "writes":[], "checks":["Test"], "skills":[]
    }]
}"#;

/// Every path below `root` with its size, modification time and bytes, so a
/// command that creates, rewrites or touches anything is visible.
fn tree(root: &Path) -> Vec<(String, u64, std::time::SystemTime, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, u64, std::time::SystemTime, Vec<u8>)>) {
        let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap()).collect();
        entries.sort_by_key(|entry| entry.path());
        for entry in entries {
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).unwrap();
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if metadata.is_dir() {
                out.push((name, 0, metadata.modified().unwrap(), Vec::new()));
                walk(root, &path, out);
            } else {
                out.push((
                    name,
                    metadata.len(),
                    metadata.modified().unwrap(),
                    fs::read(&path).unwrap_or_default(),
                ));
            }
        }
    }

    let mut out = Vec::new();
    walk(root, root, &mut out);
    out
}

/// Just the paths below `root`, for "did this refusal create anything?".
fn names(root: &Path) -> Vec<String> {
    tree(root).into_iter().map(|entry| entry.0).collect()
}

impl Routing {
    fn preview(&self, policy: &Path, plan: &Path) -> Command {
        let mut cmd = cli();
        cmd.args(["routing", "preview"])
            .arg("--policy")
            .arg(policy)
            .arg("--plan")
            .arg(plan);
        cmd
    }

    /// Compiles one artifact and writes it to `name` under this scratch dir.
    fn compiled(&self, name: &str, snapshot: Option<&Path>) -> (PathBuf, Value) {
        let path = self.scratch.path().join(name);
        let mut cmd = self.compile();
        cmd.arg("--out").arg(&path);
        if let Some(snapshot) = snapshot {
            cmd.arg("--snapshot").arg(snapshot);
        }
        let report = success(output(&mut cmd));
        (path, report)
    }
}

#[test]
fn routing_preview_reports_the_frozen_decisions_of_a_compiled_policy() {
    let routing = Routing::new();
    let (policy, compiled) = routing.compiled("policy.json", None);
    let (dated, dated_report) = routing.compiled("dated.json", Some(&routing.snapshot));
    let before = tree(routing.scratch.path());

    let preview = output(&mut routing.preview(&policy, &routing.plan));
    assert_eq!(preview.status.code(), Some(0), "{preview:?}");
    assert!(preview.stderr.is_empty(), "{preview:?}");
    // Exactly one JSON object plus its newline.
    assert!(preview.stdout.ends_with(b"\n"));
    assert_eq!(
        preview.stdout[..preview.stdout.len() - 1]
            .iter()
            .filter(|byte| **byte == b'\n')
            .count(),
        0
    );

    let report: Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(report["policy_digest"], compiled["policy_digest"]);
    assert_eq!(report["plan_digest"].as_str().unwrap().len(), 64);
    assert_eq!(report["valid_until_unix_s"], Value::Null);
    assert_eq!(report["expired"], false);
    assert_eq!(
        report["decisions"],
        json!([
            {
                "task": "build",
                "intent": "primary",
                "chain_index": 0,
                "ref": {"provider": "opencode", "model": "host-m-a"},
                "reason": "route:forge-default",
            },
            {
                "task": "build",
                "intent": "fallback",
                "chain_index": 1,
                "ref": {"provider": "opencode", "model": "host-m-b"},
                "reason": "route:forge-default",
            },
        ])
    );

    // An expired deadline is reported, and the command still succeeds.
    let expired = success(output(&mut routing.preview(&dated, &routing.plan)));
    assert_eq!(expired["policy_digest"], dated_report["policy_digest"]);
    assert_eq!(expired["valid_until_unix_s"], json!(1_700_000_300u64));
    assert_eq!(expired["expired"], true);
    assert_eq!(expired["decisions"].as_array().unwrap().len(), 2);

    assert_eq!(tree(routing.scratch.path()), before, "preview wrote a file");
}

#[test]
fn routing_preview_refuses_foreign_plans_and_malformed_artifacts() {
    let routing = Routing::new();
    let other = routing.scratch.path().join("other-plan.json");
    fs::write(&other, OTHER_ROUTING_PLAN).unwrap();
    let (policy, _compiled) = routing.compiled("policy.json", None);
    let broken = routing.scratch.path().join("broken.json");
    fs::write(&broken, "").unwrap();
    let files = names(routing.scratch.path());
    let unchanged = |files: &Vec<String>, what: &str| {
        assert_eq!(&names(routing.scratch.path()), files, "{what}");
    };

    refusal(
        output(&mut routing.preview(&policy, &other)),
        5,
        "routing.preview.plan_mismatch",
    );
    unchanged(&files, "a foreign-plan refusal wrote a file");

    // A file that is not a policy at all, and a directory in the policy slot.
    for data in ["{}", "{\"policy_version\":1}", ""] {
        fs::write(&broken, data).unwrap();
        refusal(
            output(&mut routing.preview(&broken, &routing.plan)),
            2,
            "routing.policy.invalid",
        );
    }
    refusal(
        output(&mut routing.preview(routing.scratch.path(), &routing.plan)),
        2,
        "routing.policy.invalid",
    );
    unchanged(&files, "a malformed-artifact refusal wrote a file");

    let artifact: Value = serde_json::from_slice(&fs::read(&policy).unwrap()).unwrap();

    let mut versioned = artifact.clone();
    versioned["policy_version"] = json!(2);
    fs::write(&broken, versioned.to_string()).unwrap();
    refusal(
        output(&mut routing.preview(&broken, &routing.plan)),
        5,
        "routing.policy.unsupported_version",
    );

    let mut tampered = artifact;
    tampered["decisions"][0]["primary"]["ref"]["model"] = json!("host-substituted");
    fs::write(&broken, tampered.to_string()).unwrap();
    refusal(
        output(&mut routing.preview(&broken, &routing.plan)),
        2,
        "routing.policy.digest_mismatch",
    );
    unchanged(&files, "a digest-mismatch refusal wrote a file");

    refusal(
        output(cli().args(["routing", "preview", "--policy"]).arg(&policy)),
        2,
        "usage",
    );
    refusal(
        output(cli().args(["routing", "preview", "--unknown"])),
        2,
        "usage",
    );
    unchanged(&files, "a usage refusal wrote a file");
}

#[test]
fn routing_status_reports_the_run_and_any_archived_policy_without_writing() {
    let repo = Repo::new("sha1");
    let routing = Routing::new();
    let status = || {
        let mut cmd = cli();
        cmd.args(["routing", "status"])
            .arg("--run-dir")
            .arg(&repo.state)
            .arg("--repo")
            .arg(&repo.assigned)
            .arg("--baseline")
            .arg(&repo.baseline)
            .arg("--source")
            .arg(&repo.source)
            .arg("--run-id")
            .arg("entry-run");
        cmd
    };

    // Before init there is no checkpoint to read, and the read-only command
    // must not create the native lock in an unused directory.
    refusal(output(&mut status()), 1, "checkpoint_unavailable");
    assert!(fs::read_dir(&repo.state).unwrap().next().is_none());
    success(output(&mut repo.run("init")));
    let before = tree(&repo.state);

    let plain = success(output(&mut status()));
    assert_eq!(plain["run_id"], "entry-run");
    assert_eq!(plain["state"], "running");
    assert_eq!(plain["revision"], 0);
    assert_eq!(plain["ready"], json!(["build"]));
    assert_eq!(plain["policy"], Value::Null);
    assert_eq!(tree(&repo.state), before, "status wrote a file");

    // An archived policy under <run-dir>/routing/ (§6.4) is reported as read.
    let (policy, compiled) = routing.compiled("policy.json", Some(&routing.snapshot));
    let routing_dir = repo.state.join("routing");
    fs::create_dir(&routing_dir).unwrap();
    fs::write(
        routing_dir.join(format!(
            "policy-{}.json",
            compiled["policy_digest"].as_str().unwrap()
        )),
        fs::read(&policy).unwrap(),
    )
    .unwrap();
    let before_archive = tree(&repo.state);

    let archived = success(output(&mut status()));
    assert_eq!(
        archived["policy"]["policy_digest"],
        compiled["policy_digest"]
    );
    assert_eq!(
        archived["policy"]["valid_until_unix_s"],
        json!(1_700_000_300u64)
    );
    assert_eq!(archived["policy"]["expired"], true);
    assert_eq!(archived["ready"], json!(["build"]));
    assert_eq!(archived["revision"], 0);
    assert_eq!(tree(&repo.state), before_archive, "status wrote a file");

    // Two archived policies are not resolved by guessing.
    let second = routing.scratch.path().join("second-snapshot.json");
    let mut snapshot: Value = serde_json::from_str(ROUTING_SNAPSHOT).unwrap();
    snapshot["observed_at_unix_s"] = json!(1_700_000_500u64);
    fs::write(&second, snapshot.to_string()).unwrap();
    let (other, other_report) = routing.compiled("other-policy.json", Some(&second));
    assert_ne!(other_report["policy_digest"], compiled["policy_digest"]);
    fs::write(
        routing_dir.join(format!(
            "policy-{}.json",
            other_report["policy_digest"].as_str().unwrap()
        )),
        fs::read(&other).unwrap(),
    )
    .unwrap();
    refusal(output(&mut status()), 2, "routing.status.policy_ambiguous");

    assert_eq!(fs::read_dir(&repo.state).unwrap().count(), 3);
    assert_eq!(
        fs::read_dir(&routing_dir).unwrap().count(),
        2,
        "status changed the archive"
    );
}

impl Routing {
    /// One `routing activate|reserve` command bound to `repo`'s run directory.
    fn run_command(&self, subcommand: &str, repo: &Repo) -> Command {
        let mut cmd = cli();
        cmd.args(["routing", subcommand])
            .arg("--run-dir")
            .arg(&repo.state)
            .arg("--repo")
            .arg(&repo.assigned)
            .arg("--baseline")
            .arg(&repo.baseline)
            .arg("--source")
            .arg(&repo.source)
            .arg("--run-id")
            .arg("entry-run");
        cmd
    }
}

#[test]
fn expired_policy_cannot_opt_a_run_into_routing() {
    let repo = Repo::new("sha1");
    fs::write(&repo.plan, ROUTING_PLAN).unwrap();
    let routing = Routing::new();
    let (policy, _) = routing.compiled("expired.json", Some(&routing.snapshot));
    success(output(&mut repo.run("init")));
    let before = tree(&repo.state);
    let mut cmd = routing.run_command("activate", &repo);
    cmd.arg("--policy").arg(policy);
    refusal(output(&mut cmd), 3, "routing.policy.expired");
    assert_eq!(tree(&repo.state), before);
}

#[test]
fn expired_policy_on_an_existing_run_cannot_reserve() {
    use metatron_core::{
        lifecycle::{Checkpoint, ObjectFormat, RoutingActivation},
        runtime::Runtime,
        store::CheckpointStore,
    };

    let repo = Repo::new("sha1");
    fs::write(&repo.plan, ROUTING_PLAN).unwrap();
    let routing = Routing::new();
    let (policy, compiled) = routing.compiled("expired.json", Some(&routing.snapshot));
    success(output(&mut repo.run("init")));

    // Reproduce a run activated before expiry without sleeping or changing the clock.
    let digest = compiled["policy_digest"].as_str().unwrap();
    let archive = repo.state.join("routing");
    fs::create_dir(&archive).unwrap();
    fs::set_permissions(&archive, fs::Permissions::from_mode(0o700)).unwrap();
    fs::copy(&policy, archive.join(format!("policy-{digest}.json"))).unwrap();
    let store = CheckpointStore::new(&repo.state).unwrap();
    let checkpoint: Checkpoint = store.read().unwrap();
    let mut runtime = Runtime::open(store, checkpoint.context().clone(), ObjectFormat::Sha1);
    let snapshot = runtime.snapshot().unwrap();
    let plan_digest =
        metatron_core::routing::compile::plan_digest(snapshot.run().validated_plan()).unwrap();
    runtime
        .activate_routing(
            snapshot.revision(),
            RoutingActivation {
                policy_digest: digest.into(),
                plan_digest,
                actor: "operator".into(),
                evidence: "previously active".into(),
            },
        )
        .unwrap();
    let before = tree(&repo.state);
    let status = success(output(&mut routing.run_command("status", &repo)));
    assert_eq!(status["policy"]["expired"], true);
    let mut cmd = routing.run_command("reserve", &repo);
    cmd.arg("--policy").arg(policy).args(["--task", "build"]);
    refusal(output(&mut cmd), 3, "routing.policy.expired");
    assert_eq!(tree(&repo.state), before);
}

#[test]
fn a_staging_copy_cannot_replace_missing_or_swapped_active_evidence() {
    let repo = Repo::new("sha1");
    fs::write(&repo.plan, ROUTING_PLAN).unwrap();
    let routing = Routing::new();
    let (policy, compiled) = routing.compiled("policy.json", None);
    let (other, _) = routing.compiled("other.json", Some(&routing.snapshot));
    success(output(&mut repo.run("init")));
    let mut activate = routing.run_command("activate", &repo);
    success(output(activate.arg("--policy").arg(&policy)));

    let digest = compiled["policy_digest"].as_str().unwrap();
    let archived = repo.state.join(format!("routing/policy-{digest}.json"));
    fs::remove_file(&archived).unwrap();
    let mut reserve = routing.run_command("reserve", &repo);
    reserve
        .arg("--policy")
        .arg(&policy)
        .args(["--task", "build"]);
    let before = tree(&repo.state);
    refusal(output(&mut reserve), 3, "routing.policy.evidence_missing");
    assert_eq!(tree(&repo.state), before);

    fs::copy(other, archived).unwrap();
    let before = tree(&repo.state);
    refusal(output(&mut reserve), 3, "routing.policy.evidence_missing");
    assert_eq!(tree(&repo.state), before);
}

#[test]
fn routing_activation_archives_the_policy_then_opts_the_run_into_version_four() {
    let repo = Repo::new("sha1");
    fs::write(&repo.plan, ROUTING_PLAN).unwrap();
    let routing = Routing::new();
    let (policy, compiled) = routing.compiled("policy.json", None);
    success(output(&mut repo.run("init")));

    let mut activate = routing.run_command("activate", &repo);
    activate.arg("--policy").arg(&policy);
    let report = success(output(&mut activate));
    assert_eq!(report["activated"], true);
    assert_eq!(report["policy_digest"], compiled["policy_digest"]);
    assert_eq!(report["plan_digest"].as_str().unwrap().len(), 64);
    assert_eq!(report["revision"], 1);

    let digest = compiled["policy_digest"].as_str().unwrap();
    let artifact = repo.state.join(format!("routing/policy-{digest}.json"));
    assert_eq!(fs::read(&artifact).unwrap(), fs::read(&policy).unwrap());
    assert_eq!(
        fs::symlink_metadata(&artifact)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );

    // Status names the journal's active digest and verifies that one artifact.
    let status = success(output(&mut routing.run_command("status", &repo)));
    assert_eq!(status["active_policy_digest"], digest);
    assert_eq!(status["policy"]["policy_digest"], digest);
    assert_eq!(status["revision"], 1);

    // Only the activation opted this run into version 4.
    let checkpoint: Value =
        serde_json::from_slice(&fs::read(repo.state.join("checkpoint.json")).unwrap()).unwrap();
    assert_eq!(checkpoint["version"], 4);

    // A second activation is refused and changes nothing on disk.
    let before = tree(&repo.state);
    refusal(output(&mut activate), 2, "routing_activation_repeated");
    assert_eq!(tree(&repo.state), before);

    // A missing artifact is reported as missing, never substituted.
    fs::remove_file(&artifact).unwrap();
    let missing = success(output(&mut routing.run_command("status", &repo)));
    assert_eq!(missing["active_policy_digest"], digest);
    assert_eq!(missing["policy"]["artifact_missing"], true);
}

#[test]
fn routing_activation_refuses_a_foreign_plan_before_writing_anything() {
    // The repo plan is Lite while the compiled policy belongs to ROUTING_PLAN.
    let repo = Repo::new("sha1");
    let routing = Routing::new();
    let (policy, _compiled) = routing.compiled("policy.json", None);
    success(output(&mut repo.run("init")));
    let before = tree(&repo.state);

    let mut activate = routing.run_command("activate", &repo);
    activate.arg("--policy").arg(&policy);
    refusal(output(&mut activate), 5, "routing.activate.plan_mismatch");
    assert_eq!(tree(&repo.state), before, "a refusal wrote a file");

    let checkpoint: Value =
        serde_json::from_slice(&fs::read(repo.state.join("checkpoint.json")).unwrap()).unwrap();
    assert_eq!(checkpoint["version"], 3);
}

#[test]
fn routing_reserve_binds_the_frozen_route_and_refuses_other_slots() {
    let repo = Repo::new("sha1");
    fs::write(&repo.plan, ROUTING_PLAN).unwrap();
    let routing = Routing::new();
    let (policy, compiled) = routing.compiled("policy.json", None);
    success(output(&mut repo.run("init")));

    let mut before = routing.run_command("reserve", &repo);
    before
        .arg("--policy")
        .arg(&policy)
        .arg("--task")
        .arg("build");
    refusal(
        output(&mut before),
        2,
        "routing.reserve.activation_required",
    );

    let mut activate = routing.run_command("activate", &repo);
    activate.arg("--policy").arg(&policy);
    success(output(&mut activate));

    let mut reserve = routing.run_command("reserve", &repo);
    reserve
        .arg("--policy")
        .arg(&policy)
        .arg("--task")
        .arg("build");
    let reserved = success(output(&mut reserve));
    assert_eq!(reserved["policy_digest"], compiled["policy_digest"]);
    assert_eq!(reserved["intent"], "primary");
    assert_eq!(reserved["chain_index"], 0);
    assert_eq!(
        reserved["ref"],
        json!({"provider": "opencode", "model": "host-m-a"})
    );
    assert_eq!(reserved["attempt"], json!({"task": "build", "number": 1}));
    // Activation plus Reserved, route marker and acknowledgement.
    assert_eq!(reserved["revision"], 4);

    // The policy freezes one fallback; a deeper index is refused, not guessed.
    let mut missing = routing.run_command("reserve", &repo);
    missing
        .arg("--policy")
        .arg(&policy)
        .arg("--task")
        .arg("build")
        .args(["--intent", "fallback", "--index", "2"]);
    refusal(output(&mut missing), 2, "routing.reserve.route_unavailable");

    // A different policy over the same plan is not the active one.
    let second = routing.scratch.path().join("second-snapshot.json");
    let mut snapshot: Value = serde_json::from_str(ROUTING_SNAPSHOT).unwrap();
    snapshot["observed_at_unix_s"] = json!(1_700_000_500u64);
    fs::write(&second, snapshot.to_string()).unwrap();
    let (other, other_report) = routing.compiled("other-policy.json", Some(&second));
    assert_ne!(other_report["policy_digest"], compiled["policy_digest"]);
    let mut foreign = routing.run_command("reserve", &repo);
    foreign
        .arg("--policy")
        .arg(&other)
        .arg("--task")
        .arg("build");
    refusal(output(&mut foreign), 2, "routing.reserve.policy_mismatch");

    // The routed run no longer accepts a plain reservation.
    let checkpoint: Value =
        serde_json::from_slice(&fs::read(repo.state.join("checkpoint.json")).unwrap()).unwrap();
    let events = checkpoint["events"].as_array().unwrap();
    assert_eq!(events.len(), 4);
    assert_eq!(
        events[0]["kind"]["routing"]["activated"]["policy_digest"],
        compiled["policy_digest"]
    );
    assert_eq!(
        events[2]["kind"]["routing"]["reserved"]["intent"],
        "primary"
    );
    assert_eq!(
        events[2]["kind"]["routing"]["reserved"]["provider"],
        "opencode"
    );
    assert_eq!(
        events[2]["kind"]["routing"]["reserved"]["model"],
        "host-m-a"
    );
}
