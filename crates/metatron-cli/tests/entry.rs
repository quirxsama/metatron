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

#[path = "live/ledger.rs"]
mod live;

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
    run_id: &'static str,
    _scratch: TempDir,
    source: PathBuf,
    assigned: PathBuf,
    metadata: PathBuf,
    plan: PathBuf,
    state: PathBuf,
    baseline: String,
}

impl Repo {
    fn normal(&self, action: &str) -> Command {
        let mut cmd = cli();
        cmd.args(["normal", action])
            .args(self.run("status").get_args().skip(1));
        cmd
    }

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
            run_id: "entry-run",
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
            self.run_id,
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
fn tui_observes_a_dirty_checkout_without_writing_or_echoing_work() {
    let repo = Repo::new("sha256");
    success(output(&mut repo.run("init")));
    fs::write(repo.assigned.join("tracked.txt"), "secret-marker").unwrap();
    let original = tree(&repo.state);
    refusal(output(&mut repo.run("tui")), 1, "tui.terminal_required");
    let view = success(output(
        cli()
            .args(["tui", "--once"])
            .args(repo.run("status").get_args().skip(1)),
    ));
    assert_eq!(view["revision"], 0);
    assert_eq!(view["tasks"][0]["id"], "build");
    assert_eq!(view["tasks"][0]["state"], "ready");
    assert_eq!(view["occupied"], 0);
    assert!(!view.to_string().contains("Implement"));
    assert_eq!(original, tree(&repo.state));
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
            .arg(repo.run_id);
        cmd
    }
}

#[test]
fn normal_preview_uses_only_the_active_archive_and_step_needs_a_trusted_host() {
    let repo = Repo::new("sha1");
    fs::write(&repo.plan, ROUTING_PLAN).unwrap();
    let routing = Routing::new();
    let (policy, compiled) = routing.compiled("ready.json", None);
    success(output(&mut repo.run("init")));
    success(output(
        routing
            .run_command("activate", &repo)
            .arg("--policy")
            .arg(&policy),
    ));
    fs::remove_file(policy).unwrap();
    let before = tree(&repo.state);
    let preview = success(output(&mut repo.normal("preview")));
    assert_eq!(preview["next"], "dispatch");
    assert_eq!(preview["task"], "build");
    assert_eq!(preview["policy_digest"], compiled["policy_digest"]);
    assert_eq!(preview["provider"], "opencode");
    assert_eq!(preview["model"], "host-m-a");
    assert_eq!(preview["prompt"]["sha256"].as_str().unwrap().len(), 64);
    assert!(!preview.to_string().contains("Implement"));
    refusal(output(&mut repo.normal("step")), 1, "normal.host_required");
    assert_eq!(tree(&repo.state), before);
    fs::remove_dir_all(repo.state.join("routing")).unwrap();
    refusal(
        output(&mut repo.normal("preview")),
        3,
        "routing.policy.evidence_missing",
    );
}

#[test]
fn normal_step_blocks_rejected_plans_before_accessing_the_host() {
    let repo = Repo::new("sha1");
    let mut plan: Value = serde_json::from_str(ROUTING_PLAN).unwrap();
    let mut duplicate = plan["tasks"][0].clone();
    duplicate["id"] = json!("copy");
    plan["tasks"].as_array_mut().unwrap().push(duplicate);
    fs::write(&repo.plan, plan.to_string()).unwrap();
    success(output(&mut repo.run("init")));
    let before = tree(&repo.state);
    let preview = success(output(&mut repo.normal("preview")));
    assert_eq!(preview["next"], "blocked");
    assert_eq!(
        preview["governance"]["findings"][0]["code"],
        "duplicate_work"
    );
    refusal(
        output(&mut repo.normal("step")),
        1,
        "normal.governance_rejected",
    );
    assert_eq!(tree(&repo.state), before);
}

mod normal {
    use super::*;
    use metatron_cli::{
        BoundaryRefusal, Candidate, JoinCandidate, JoinEvidence, NormalHost, run_with_host,
    };
    use metatron_core::{
        lifecycle::{
            CheckObservation, CheckOutcome, Integration, ReviewObservation, ReviewOutcome,
            RunContext, Usage, Verification, WorkerIdentity, WorkerReport,
        },
        plan::{Role, Task},
        prompt::PromptMetadata,
    };
    use metatron_host_opencode::{
        Admission, ExecutionOutcome, Host, HostError, ModelRef, Prompt, ReportedCost, SessionClock,
        SessionId, SessionSpec, SessionState,
    };
    use std::{
        cell::{Cell, RefCell},
        process::ExitCode,
    };

    #[derive(Clone, Copy, PartialEq)]
    enum Evidence {
        Missing,
        CompetingReport,
        WrongSender,
        WrongCommit,
        DifferentIntegration,
        SelfReview,
        MissingCheck,
        WrongCheck,
        ChangeHead,
        FailedCheck,
        Good,
    }

    struct Driver<'a> {
        repo: &'a Repo,
        root: Option<PathBuf>,
        checked: RefCell<Option<(SessionSpec, PromptMetadata)>>,
        creates: Cell<usize>,
        prompts: Cell<usize>,
        polls: Cell<usize>,
        finished: Cell<bool>,
        failed: bool,
        lose_ack: bool,
        remove_policy: bool,
        evidence: Cell<Evidence>,
        reports: Cell<usize>,
        reviews: Cell<usize>,
    }

    impl<'a> Driver<'a> {
        fn new(repo: &'a Repo) -> Self {
            Self {
                repo,
                root: Some(repo.assigned.clone()),
                checked: RefCell::default(),
                creates: Cell::default(),
                prompts: Cell::default(),
                polls: Cell::default(),
                finished: Cell::default(),
                failed: false,
                lose_ack: false,
                remove_policy: false,
                evidence: Cell::new(Evidence::Missing),
                reports: Cell::default(),
                reviews: Cell::default(),
            }
        }

        fn step(&self) -> ExitCode {
            run_with_host(
                self.repo.normal("step").get_args().map(OsStr::to_owned),
                self,
            )
        }

        fn recheck(&self, sequence: u64) -> ExitCode {
            let mut cmd = cli();
            cmd.args(["normal", "recheck", &sequence.to_string()])
                .args(self.repo.normal("step").get_args().skip(2));
            run_with_host(cmd.get_args().map(OsStr::to_owned), self)
        }

        fn view(&self, spec: &SessionSpec) -> SessionState {
            SessionState {
                id: spec.id.to_string(),
                directory: Some(spec.directory.clone()),
                model: Some(spec.model.clone()),
                cost: ReportedCost::Unavailable,
                tokens: None,
                project_id: None,
                outcome: self.finished.get().then_some(if self.failed {
                    ExecutionOutcome::Failed
                } else {
                    ExecutionOutcome::Succeeded
                }),
                time: SessionClock {
                    created: Some(1),
                    updated: Some(3),
                    busy: Some(2),
                    idle: self.finished.get().then_some(3),
                },
            }
        }
    }

    impl NormalHost for Driver<'_> {
        fn check_boundary(
            &self,
            _: &RunContext,
            _: &Task,
            spec: &SessionSpec,
            meta: &PromptMetadata,
        ) -> Result<PathBuf, BoundaryRefusal> {
            if self.remove_policy {
                fs::remove_dir_all(self.repo.state.join("routing")).unwrap();
            }
            self.checked.replace(Some((spec.clone(), meta.clone())));
            self.root.clone().ok_or(BoundaryRefusal)
        }

        fn worker_report(
            &self,
            candidate: &Candidate<'_>,
        ) -> Result<(WorkerIdentity, WorkerReport), BoundaryRefusal> {
            self.reports.set(self.reports.get() + 1);
            if self.evidence.get() == Evidence::Missing {
                return Err(BoundaryRefusal);
            }
            if self.evidence.get() == Evidence::CompetingReport {
                // Another controller commits after this one's snapshot.
                self.evidence.set(Evidence::Good);
                assert_eq!(self.step(), ExitCode::SUCCESS);
            }
            let mut observed = WorkerIdentity {
                handle: self.checked.borrow().as_ref().unwrap().0.id.to_string(),
                actor: candidate.context.backend.clone(),
            };
            let report = WorkerReport {
                worker: observed.clone(),
                attempt: candidate.attempt.clone(),
                artifact: if self.evidence.get() == Evidence::WrongCommit {
                    self.repo.baseline.clone()
                } else {
                    strings(&self.repo.assigned, &["rev-parse", "HEAD"])
                },
                usage: Usage::Unknown,
            };
            if self.evidence.get() == Evidence::WrongSender {
                observed.handle = "other-session".into();
            }
            Ok((observed, report))
        }

        fn integration(&self, candidate: &Candidate<'_>) -> Result<Integration, BoundaryRefusal> {
            Ok(Integration {
                attempt: candidate.attempt.clone(),
                candidate: candidate.head.as_str().into(),
                artifact: if self.evidence.get() == Evidence::DifferentIntegration {
                    metatron_core::lifecycle::ArtifactFingerprint::parse(&self.repo.baseline)
                        .unwrap()
                } else {
                    candidate.head.clone()
                },
                integrator: "fixture-integrator".into(),
                evidence: "detached-candidate".into(),
            })
        }

        fn verification(&self, candidate: &Candidate<'_>) -> Result<Verification, BoundaryRefusal> {
            self.reviews.set(self.reviews.get() + 1);
            let path = &candidate.task.writes[0];
            let blob = format!("{}:{path}", candidate.head.as_str());
            let contents = strings(&self.repo.assigned, &["show", &blob]);
            let mut checks = vec![CheckObservation {
                attempt: candidate.attempt.clone(),
                artifact: candidate.head.clone(),
                name: candidate.task.checks[0].clone(),
                runner: "fixture-runner".into(),
                outcome: if contents
                    == (if path == "docs.md" {
                        "documented"
                    } else {
                        "candidate"
                    })
                    && self.evidence.get() != Evidence::FailedCheck
                {
                    CheckOutcome::Passed
                } else {
                    CheckOutcome::Failed
                },
                evidence: format!("blob-check-{}", self.reviews.get()),
            }];
            match self.evidence.get() {
                Evidence::WrongCheck => {
                    checks[0].artifact =
                        metatron_core::lifecycle::ArtifactFingerprint::parse(&self.repo.baseline)
                            .unwrap()
                }
                Evidence::MissingCheck => checks.clear(),
                Evidence::ChangeHead => {
                    fs::write(self.repo.assigned.join("tracked.txt"), "swapped").unwrap();
                    commit(self.repo, "tracked.txt");
                }
                _ => {}
            }
            Ok(Verification {
                attempt: candidate.attempt.clone(),
                checks,
                review: ReviewObservation {
                    attempt: candidate.attempt.clone(),
                    artifact: candidate.head.clone(),
                    reviewer: if self.evidence.get() == Evidence::SelfReview {
                        candidate.context.backend.clone()
                    } else {
                        "fixture-reviewer".into()
                    },
                    role: Role::Sentinel,
                    outcome: ReviewOutcome::Accepted,
                    evidence: "review-ref".into(),
                },
            })
        }

        fn recheck(
            &self,
            candidate: &Candidate<'_>,
            _: u64,
        ) -> Result<(String, Verification), BoundaryRefusal> {
            Ok(("runner recovered".into(), self.verification(candidate)?))
        }

        fn verify_join(
            &self,
            candidate: &JoinCandidate<'_>,
        ) -> Result<JoinEvidence, BoundaryRefusal> {
            self.reviews.set(self.reviews.get() + 1);
            assert_eq!(candidate.parents.len(), 2);
            let observed = strings(candidate.root, &["rev-parse", "HEAD"]);
            assert_eq!(candidate.head.as_str(), observed);
            let combined = ["other.txt", "tracked.txt"].iter().all(|path| {
                strings(candidate.root, &["show", &format!("{observed}:{path}")]) == "candidate"
            });
            let mut result = JoinEvidence {
                artifact: candidate.head.clone(),
                integrator: "join-integrator".into(),
                runner: "join-runner".into(),
                check: if combined {
                    CheckOutcome::Passed
                } else {
                    CheckOutcome::Failed
                },
                check_evidence: "both blobs in merged tree".into(),
                reviewer: "join-reviewer".into(),
                role: Role::Sentinel,
                review: ReviewOutcome::Accepted,
                review_evidence: "joint review".into(),
            };
            match self.evidence.get() {
                Evidence::Missing => return Err(BoundaryRefusal),
                Evidence::FailedCheck => result.check = CheckOutcome::Failed,
                Evidence::SelfReview => {
                    result.reviewer = self.checked.borrow().as_ref().unwrap().0.id.to_string()
                }
                Evidence::WrongCommit => result.artifact = candidate.parents[0].clone(),
                Evidence::MissingCheck => result.check_evidence.clear(),
                Evidence::DifferentIntegration => result.reviewer = result.integrator.clone(),
                Evidence::ChangeHead => {
                    strings(
                        candidate.root,
                        &["checkout", "--detach", candidate.parents[0].as_str()],
                    );
                }
                Evidence::Good => (),
                _ => unreachable!(),
            }
            Ok(result)
        }
    }

    impl Host for Driver<'_> {
        fn create_session(&self, spec: &SessionSpec) -> Result<SessionState, HostError> {
            assert_eq!(spec, &self.checked.borrow().as_ref().unwrap().0);
            assert_eq!(
                success(output(&mut self.repo.normal("preview")))["next"],
                "reconcile"
            );
            self.creates.set(self.creates.get() + 1);
            Ok(self.view(spec))
        }
        fn set_model(&self, _: &SessionId, _: &ModelRef) -> Result<(), HostError> {
            panic!("model must travel on create")
        }
        fn prompt(&self, session: &SessionId, prompt: &Prompt) -> Result<Admission, HostError> {
            let checked = self.checked.borrow();
            let (spec, meta) = checked.as_ref().unwrap();
            assert_eq!(session, &spec.id);
            assert_eq!(prompt.text.len(), meta.bytes);
            self.prompts.set(self.prompts.get() + 1);
            if self.lose_ack {
                return Err(HostError::Timeout);
            }
            Ok(Admission {
                id: "input".into(),
                session_id: Some(session.to_string()),
                seq: None,
            })
        }
        fn state(&self, session: &SessionId) -> Result<SessionState, HostError> {
            let checked = self.checked.borrow();
            let spec = &checked.as_ref().unwrap().0;
            assert_eq!(session, &spec.id);
            self.polls.set(self.polls.get() + 1);
            Ok(self.view(spec))
        }
    }

    pub(super) fn commit(repo: &Repo, path: &str) {
        strings(&repo.assigned, &["add", path]);
        strings(
            &repo.assigned,
            &[
                "-c",
                "user.name=Worker",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-m",
                "candidate",
            ],
        );
    }

    fn completed(repo: &Repo) -> Driver<'_> {
        complete_first(repo, serde_json::from_str(PLAN).unwrap())
    }

    fn complete_first(repo: &Repo, mut plan: Value) -> Driver<'_> {
        plan["tasks"][0]["writes"] = json!(["tracked.txt"]);
        fs::write(&repo.plan, plan.to_string()).unwrap();
        success(output(&mut repo.run("init")));
        let driver = Driver::new(repo);
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        fs::write(repo.assigned.join("tracked.txt"), "candidate\n").unwrap();
        commit(repo, "tracked.txt");
        driver.finished.set(true);
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        driver.evidence.set(Evidence::Good);
        driver
    }

    fn chain_plan() -> Value {
        let mut plan: Value = serde_json::from_str(ROUTING_PLAN).unwrap();
        let mut dependent = plan["tasks"][0].clone();
        dependent["id"] = json!("docs");
        dependent["goal"] = json!("Document the change");
        dependent["depends_on"] = json!(["build"]);
        dependent["reads"] = json!(["tracked.txt"]);
        dependent["writes"] = json!(["docs.md"]);
        plan["tasks"].as_array_mut().unwrap().push(dependent);
        plan
    }

    #[test]
    fn a_verified_dependency_cannot_be_silently_lost_on_the_original_baseline() {
        let repo = Repo::new("sha1");
        let driver = complete_first(&repo, chain_plan());
        for _ in 0..3 {
            assert_eq!(driver.step(), ExitCode::SUCCESS);
        }
        let oid = strings(&repo.assigned, &["rev-parse", "HEAD"]);
        let before = tree(&repo.state);
        {
            let head = &repo.baseline;
            strings(&repo.assigned, &["checkout", "--detach", head]);
            let preview = success(output(&mut repo.normal("preview")));
            assert_eq!(preview["next"], "operator");
            assert_eq!(preview["reason"], "checkout_handoff");
            assert_eq!(preview["required_head"], oid);
            assert_eq!(preview["verified_tasks"]["build"], oid);
            assert_eq!(driver.step(), ExitCode::SUCCESS);
            assert_eq!(strings(&repo.assigned, &["rev-parse", "HEAD"]), *head);
        }
        assert_eq!(driver.prompts.get(), 1);
        assert_eq!(tree(&repo.state), before);
        strings(&repo.assigned, &["checkout", "--detach", &oid]);
        let preview = success(output(&mut repo.normal("preview")));
        assert_eq!(preview["next"], "dispatch");
        assert_eq!(preview["task"], "docs");
        assert_eq!(preview["base_commit"], oid);
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        fs::write(repo.assigned.join("docs.md"), "documented\n").unwrap();
        commit(&repo, "docs.md");
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        let review = success(output(&mut repo.normal("preview")));
        assert_eq!(review["changed_paths"], json!(["docs.md"]));
        assert_eq!(review["base_commit"], oid);
        for _ in 0..3 {
            assert_eq!(driver.step(), ExitCode::SUCCESS);
        }
        let done = success(output(&mut repo.normal("preview")));
        assert_eq!(done["next"], "idle");
        assert_eq!(done["verified_tasks"]["build"], oid);
        assert_eq!(
            done["verified_tasks"]["docs"],
            strings(&repo.assigned, &["rev-parse", "HEAD"])
        );
        assert_eq!(driver.prompts.get(), 2);
        assert_eq!(strings(&repo.source, &["rev-parse", "HEAD"]), repo.baseline);
    }

    pub(super) fn sibling(left: &Repo) -> Repo {
        let scratch = tempfile::tempdir().unwrap();
        let right = Repo {
            run_id: "second-run",
            source: left.source.clone(),
            baseline: left.baseline.clone(),
            metadata: left.metadata.clone(),
            assigned: scratch.path().join("second"),
            plan: scratch.path().join("right.json"),
            state: scratch.path().join("right-state"),
            _scratch: scratch,
        };
        Repo::add_linked(&right.source, &right.assigned, &right.baseline);
        private(&right.state);
        right
    }

    struct Pair<'a> {
        left: Driver<'a>,
        right: Driver<'a>,
        dirty_first: bool,
    }

    impl Pair<'_> {
        fn command(&self, action: &str) -> Command {
            let mut cmd = cli();
            cmd.args(["normal", action, "--source"])
                .arg(&self.left.repo.source)
                .arg("--baseline")
                .arg(&self.left.repo.baseline);
            for repo in [self.left.repo, self.right.repo] {
                cmd.args(["--input", repo.run_id])
                    .arg(&repo.assigned)
                    .arg(&repo.state);
            }
            cmd
        }

        fn submit(&self) -> ExitCode {
            run_with_host(
                self.command("dispatch-wave")
                    .get_args()
                    .map(OsStr::to_owned),
                self,
            )
        }
    }

    impl NormalHost for Pair<'_> {
        fn check_boundary(
            &self,
            context: &RunContext,
            task: &Task,
            spec: &SessionSpec,
            prompt: &PromptMetadata,
        ) -> Result<PathBuf, BoundaryRefusal> {
            if context.run_id == self.left.repo.run_id {
                self.left.check_boundary(context, task, spec, prompt)
            } else {
                assert_eq!(context.run_id, self.right.repo.run_id);
                if self.dirty_first {
                    fs::write(self.left.repo.assigned.join("unexpected"), "changed").unwrap();
                }
                self.right.check_boundary(context, task, spec, prompt)
            }
        }
    }

    impl Host for Pair<'_> {
        fn create_session(&self, spec: &SessionSpec) -> Result<SessionState, HostError> {
            assert!(
                self.right.checked.borrow().is_some(),
                "all boundaries before the first create"
            );
            if Path::new(&spec.directory) == self.left.repo.assigned {
                self.left.create_session(spec)
            } else {
                self.right.create_session(spec)
            }
        }
        fn set_model(&self, _: &SessionId, _: &ModelRef) -> Result<(), HostError> {
            panic!()
        }
        fn prompt(&self, session: &SessionId, prompt: &Prompt) -> Result<Admission, HostError> {
            if self.left.checked.borrow().as_ref().unwrap().0.id == *session {
                self.left.prompt(session, prompt)
            } else {
                self.right.prompt(session, prompt)
            }
        }
        fn state(&self, _: &SessionId) -> Result<SessionState, HostError> {
            panic!("a wave must not wait on the first worker or replay existing sessions")
        }
    }

    fn pair<'a>(left: &'a Repo, right: &'a Repo, conflict: bool) -> Pair<'a> {
        for (repo, path) in [(left, "tracked.txt"), (right, "other.txt")] {
            let mut plan: Value = serde_json::from_str(PLAN).unwrap();
            plan["tasks"][0]["writes"] = json!([path]);
            if conflict && repo.run_id == right.run_id {
                plan["tasks"][0]["reads"] = json!(["tracked.txt"]);
            }
            fs::write(&repo.plan, plan.to_string()).unwrap();
            success(output(&mut repo.run("init")));
        }
        Pair {
            left: Driver::new(left),
            right: Driver::new(right),
            dirty_first: false,
        }
    }

    #[test]
    fn wave_checks_all_roots_before_launch_and_never_resubmits_a_partially_started_pair() {
        let left = Repo::new("sha256");
        let right = sibling(&left);
        let mut drivers = pair(&left, &right, false);
        let before = (tree(&left.state), tree(&right.state));
        let preview = success(output(&mut drivers.command("wave")));
        assert_eq!(preview["workers"].as_array().unwrap().len(), 2);
        assert_ne!(
            preview["workers"][0]["session"],
            preview["workers"][1]["session"]
        );
        refusal(
            output(&mut drivers.command("dispatch-wave")),
            1,
            "normal.host_required",
        );
        drivers.right.root = None;
        assert_eq!(drivers.submit(), ExitCode::FAILURE);
        drivers.right.root = Some(right.assigned.clone());
        drivers.dirty_first = true;
        assert_eq!(drivers.submit(), ExitCode::FAILURE);
        fs::remove_file(left.assigned.join("unexpected")).unwrap();
        assert_eq!((tree(&left.state), tree(&right.state)), before);
        assert_eq!(drivers.left.creates.get(), 0);
        drivers.dirty_first = false;
        drivers.right.lose_ack = true;
        assert_eq!(drivers.submit(), ExitCode::FAILURE);
        assert_eq!(drivers.submit(), ExitCode::FAILURE);
        for driver in [&drivers.left, &drivers.right] {
            assert_eq!((driver.creates.get(), driver.prompts.get()), (1, 1));
            assert_eq!(
                success(output(&mut driver.repo.normal("preview")))["next"],
                "reconcile"
            );
        }
    }

    #[test]
    fn losing_the_second_archive_during_preflight_leaves_both_workers_unreserved() {
        let left = Repo::new("sha1");
        let right = sibling(&left);
        let mut drivers = pair(&left, &right, false);
        let routing = Routing::new();
        fs::copy(&right.plan, &routing.plan).unwrap();
        let mut preset = routing_preset();
        preset["spend"]["max_dispatches"] = json!(1);
        fs::write(&routing.preset, preset.to_string()).unwrap();
        let (policy, _) = routing.compiled("second.json", None);
        success(output(
            routing
                .run_command("activate", &right)
                .arg("--policy")
                .arg(policy),
        ));
        let preview = success(output(&mut drivers.command("wave")));
        assert_eq!(preview["workers"][1]["model"], "host-m-a");
        let checkpoints =
            || [&left, &right].map(|repo| fs::read(repo.state.join("checkpoint.json")).unwrap());
        let before = checkpoints();
        drivers.right.remove_policy = true;
        assert_eq!(drivers.submit(), ExitCode::from(3));
        assert_eq!(checkpoints(), before);
        assert_eq!(
            (drivers.left.creates.get(), drivers.right.creates.get()),
            (0, 0)
        );
    }

    #[test]
    fn wave_requires_disjoint_access_and_submits_without_waiting_for_completion() {
        for conflict in [true, false] {
            let left = Repo::new("sha1");
            let right = sibling(&left);
            let drivers = pair(&left, &right, conflict);
            if conflict {
                refusal(
                    output(&mut drivers.command("wave")),
                    1,
                    "normal.wave_conflict",
                );
                assert_eq!(drivers.submit(), ExitCode::FAILURE);
                assert!(drivers.left.checked.borrow().is_none());
                assert!(drivers.right.checked.borrow().is_none());
            } else {
                assert_eq!(drivers.submit(), ExitCode::SUCCESS);
                assert_eq!(
                    (drivers.left.prompts.get(), drivers.right.prompts.get()),
                    (1, 1)
                );
            }
        }
    }

    #[test]
    fn joined_checkout_must_exactly_combine_both_independently_verified_tips() {
        for format in ["sha1", "sha256"] {
            let left = Repo::new(format);
            let right = sibling(&left);
            let joined = right._scratch.path().join("joined");
            Repo::add_linked(&left.source, &joined, &left.baseline);
            let command = |action: &str| {
                let mut cmd = cli();
                cmd.args(["normal", action, "--source"])
                    .arg(&left.source)
                    .arg("--baseline")
                    .arg(&left.baseline)
                    .arg("--repo")
                    .arg(&joined)
                    .args(["--input", "entry-run"])
                    .arg(&left.assigned)
                    .arg(&left.state)
                    .args(["--input", "second-run"])
                    .arg(&right.assigned)
                    .arg(&right.state);
                cmd
            };
            let inspect = || output(&mut command("join"));
            let first = completed(&left);
            let mut plan: Value = serde_json::from_str(PLAN).unwrap();
            plan["tasks"][0]["writes"] = json!(["other.txt"]);
            fs::write(&right.plan, plan.to_string()).unwrap();
            success(output(&mut right.run("init")));
            let second = Driver::new(&right);
            assert_eq!(second.step(), ExitCode::SUCCESS);
            fs::write(right.assigned.join("other.txt"), "candidate\n").unwrap();
            commit(&right, "other.txt");
            second.finished.set(true);
            assert_eq!(second.step(), ExitCode::SUCCESS);
            second.evidence.set(Evidence::Good);
            let a = strings(&left.assigned, &["rev-parse", "HEAD"]);
            let b = strings(&right.assigned, &["rev-parse", "HEAD"]);
            strings(&joined, &["checkout", "--detach", &a]);
            strings(
                &joined,
                &[
                    "-c",
                    "user.name=Join",
                    "-c",
                    "user.email=j@example.invalid",
                    "merge",
                    "--no-edit",
                    &b,
                ],
            );
            refusal(inspect(), 1, "normal.join_not_ready");
            for driver in [&first, &second] {
                for _ in 0..3 {
                    assert_eq!(driver.step(), ExitCode::SUCCESS);
                }
            }
            let before = (tree(&left.state), tree(&right.state));
            let result = success(inspect());
            assert_eq!(
                result["candidate"],
                strings(&joined, &["rev-parse", "HEAD"])
            );
            assert_eq!(result["changed_paths"], json!(["other.txt", "tracked.txt"]));
            assert_eq!(result["verified"], false);
            assert_eq!(result["next"], "verify_join");
            refusal(
                output(&mut command("verify-join")),
                1,
                "normal.host_required",
            );
            let verify = |evidence| {
                first.evidence.set(evidence);
                run_with_host(
                    command("verify-join").get_args().map(OsStr::to_owned),
                    &first,
                )
            };
            assert_eq!(verify(Evidence::Good), ExitCode::SUCCESS);
            for invalid in [
                Evidence::Missing,
                Evidence::FailedCheck,
                Evidence::SelfReview,
                Evidence::WrongCommit,
                Evidence::MissingCheck,
                Evidence::DifferentIntegration,
                Evidence::ChangeHead,
            ] {
                assert_eq!(verify(invalid), ExitCode::FAILURE);
            }
            let calls = first.reviews.get();
            assert_eq!(verify(Evidence::Good), ExitCode::FAILURE);
            assert_eq!(first.reviews.get(), calls);
            strings(
                &joined,
                &[
                    "checkout",
                    "--detach",
                    result["candidate"].as_str().unwrap(),
                ],
            );
            fs::write(right.assigned.join("unexpected"), "dirty").unwrap();
            refusal(inspect(), 1, "normal.join_not_ready");
            fs::remove_file(right.assigned.join("unexpected")).unwrap();
            let good = result["candidate"].as_str().unwrap();
            for (path, contents) in [
                ("other.txt", Some("replacement")),
                ("unreviewed.txt", Some("extra")),
                ("other.txt", None),
            ] {
                strings(&joined, &["checkout", "--detach", good]);
                if let Some(contents) = contents {
                    fs::write(joined.join(path), contents).unwrap();
                    strings(&joined, &["add", path]);
                } else {
                    strings(&joined, &["rm", path]);
                }
                strings(
                    &joined,
                    &[
                        "-c",
                        "user.name=Join",
                        "-c",
                        "user.email=j@example.invalid",
                        "commit",
                        "--amend",
                        "--no-edit",
                    ],
                );
                refusal(inspect(), 1, "normal.join_mismatch");
            }
            // Same tree, but the second tip is not a direct parent.
            let tree_id = strings(&joined, &["rev-parse", &format!("{good}^{{tree}}")]);
            let wrong = strings(
                &joined,
                &[
                    "-c",
                    "user.name=Join",
                    "-c",
                    "user.email=j@example.invalid",
                    "commit-tree",
                    &tree_id,
                    "-p",
                    &a,
                    "-p",
                    &left.baseline,
                    "-m",
                    "wrong history",
                ],
            );
            strings(&joined, &["checkout", "--detach", &wrong]);
            refusal(inspect(), 1, "normal.join_mismatch");
            assert_eq!(before, (tree(&left.state), tree(&right.state)));
            assert_eq!(strings(&left.source, &["rev-parse", "HEAD"]), left.baseline);
        }
    }

    #[test]
    fn missing_verified_history_requires_operator_instead_of_redispatch() {
        let repo = Repo::new("sha1");
        let driver = complete_first(&repo, chain_plan());
        for _ in 0..3 {
            assert_eq!(driver.step(), ExitCode::SUCCESS);
        }
        let tip = strings(&repo.assigned, &["rev-parse", "HEAD"]);
        let before = tree(&repo.state);
        strings(&repo.assigned, &["checkout", "--detach", &repo.baseline]);
        // Simulate an unavailable, previously verified object in the fixture.
        let loose = repo
            .metadata
            .join("objects")
            .join(&tip[..2])
            .join(&tip[2..]);
        fs::rename(loose, repo._scratch.path().join("missing-tip")).unwrap();
        let preview = success(output(&mut repo.normal("preview")));
        assert_eq!(preview["next"], "operator");
        assert_eq!(preview["reason"], "history_unproven");
        assert_eq!(preview["verified_history"], json!([tip]));
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        assert_eq!(driver.prompts.get(), 1);
        assert_eq!(tree(&repo.state), before);
    }

    #[test]
    fn final_handoff_distinguishes_verified_history_from_checkout_contents() {
        let repo = Repo::new("sha256");
        let driver = completed(&repo);
        for _ in 0..3 {
            assert_eq!(driver.step(), ExitCode::SUCCESS);
        }
        let verified = strings(&repo.assigned, &["rev-parse", "HEAD"]);
        let before = tree(&repo.state);
        let done = success(output(&mut repo.normal("preview")));
        assert_eq!(done["delivery_commit"], verified);
        fs::write(repo.assigned.join("unreviewed"), "extra").unwrap();
        let dirty = success(output(&mut repo.normal("preview")));
        assert_eq!(dirty["next"], "operator");
        assert_eq!(dirty["reason"], "checkout_dirty");
        assert_eq!(dirty["dirty_paths"], json!(["unreviewed"]));
        assert!(dirty.get("delivery_commit").is_none());
        assert_eq!(dirty["required_head"], verified);
        fs::remove_file(repo.assigned.join("unreviewed")).unwrap();
        strings(&repo.assigned, &["checkout", "--detach", &repo.baseline]);
        let moved = success(output(&mut repo.normal("preview")));
        assert_eq!(moved["next"], "operator");
        assert_eq!(moved["required_head"], verified);
        assert_eq!(moved["verified_tasks"]["build"], verified);
        assert_eq!(tree(&repo.state), before);
    }

    #[test]
    fn a_sibling_with_identical_tree_cannot_replace_the_verified_parent() {
        let repo = Repo::new("sha256");
        let driver = complete_first(&repo, chain_plan());
        for _ in 0..4 {
            assert_eq!(driver.step(), ExitCode::SUCCESS);
        }
        assert_eq!(driver.prompts.get(), 2);
        strings(&repo.assigned, &["checkout", "--detach", &repo.baseline]);
        fs::write(repo.assigned.join("tracked.txt"), "candidate\n").unwrap();
        fs::write(repo.assigned.join("docs.md"), "documented\n").unwrap();
        strings(&repo.assigned, &["add", "tracked.txt"]);
        commit(&repo, "docs.md");
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        let before = tree(&repo.state);
        refusal(
            output(&mut repo.normal("preview")),
            1,
            "normal.ancestry_unproven",
        );
        assert_eq!(driver.step(), ExitCode::FAILURE);
        assert_eq!(tree(&repo.state), before);
    }

    #[test]
    fn review_resumes_at_each_committed_gate_and_rejects_unmatched_evidence() {
        let repo = Repo::new("sha256");
        let driver = completed(&repo);
        for (stage, refusals) in [
            (
                "report",
                &[Evidence::WrongSender, Evidence::WrongCommit][..],
            ),
            ("integrate", &[Evidence::DifferentIntegration][..]),
            (
                "verify",
                &[
                    Evidence::SelfReview,
                    Evidence::MissingCheck,
                    Evidence::WrongCheck,
                ][..],
            ),
        ] {
            let before = tree(&repo.state);
            let preview = success(output(&mut repo.normal("preview")));
            assert_eq!(preview["stage"], stage);
            assert_eq!(preview["verified"], false);
            for refusal in refusals {
                driver.evidence.set(*refusal);
                assert_eq!(driver.step(), ExitCode::FAILURE);
                assert_eq!(tree(&repo.state), before);
            }
            driver.evidence.set(Evidence::Good);
            assert_eq!(driver.step(), ExitCode::SUCCESS);
        }
        let done = success(output(&mut repo.normal("preview")));
        assert_eq!(done["next"], "idle");
        assert_eq!(
            done["verified_tasks"]["build"],
            strings(&repo.assigned, &["rev-parse", "HEAD"])
        );
        assert_eq!(driver.reports.get(), 3);
        assert_eq!(driver.prompts.get(), 1);
        assert_eq!(strings(&repo.source, &["rev-parse", "HEAD"]), repo.baseline);
    }

    #[test]
    fn competing_report_commits_once_and_resume_does_not_request_it_again() {
        let repo = Repo::new("sha1");
        let driver = completed(&repo);
        let before = success(output(&mut repo.normal("preview")));
        driver.evidence.set(Evidence::CompetingReport);
        assert_eq!(driver.step(), ExitCode::FAILURE);
        let after = success(output(&mut repo.normal("preview")));
        assert_eq!(after["revision"], before["revision"].as_u64().unwrap() + 1);
        assert_eq!(after["stage"], "integrate");
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        assert_eq!(driver.reports.get(), 2);
        assert_eq!(driver.prompts.get(), 1);
    }

    #[test]
    fn changing_an_in_scope_commit_during_verification_cannot_certify_either_head() {
        let repo = Repo::new("sha1");
        let driver = completed(&repo);
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        let before = tree(&repo.state);
        driver.evidence.set(Evidence::ChangeHead);
        assert_eq!(driver.step(), ExitCode::FAILURE);
        refusal(
            output(&mut repo.normal("preview")),
            1,
            "normal.candidate_mismatch",
        );
        assert_eq!(tree(&repo.state), before);
        assert_eq!(driver.reports.get(), 1);
    }

    #[test]
    fn exhausted_checks_wait_for_the_operator_without_calling_the_driver() {
        let repo = Repo::new("sha256");
        let driver = completed(&repo);
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        driver.evidence.set(Evidence::FailedCheck);
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        let first = success(output(&mut repo.normal("preview")));
        assert_eq!(
            driver.recheck(first["negative_sequence"].as_u64().unwrap()),
            ExitCode::SUCCESS
        );
        let before = tree(&repo.state);
        let blocked = success(output(&mut repo.normal("step")));
        assert_eq!(blocked["next"], "operator");
        assert_eq!(blocked["rechecks_remaining"], 0);
        assert_ne!(blocked["negative_sequence"], first["negative_sequence"]);
        assert_eq!(
            driver.recheck(blocked["negative_sequence"].as_u64().unwrap()),
            ExitCode::FAILURE
        );
        assert_eq!(driver.reviews.get(), 2);
        assert_eq!(tree(&repo.state), before);
    }

    #[test]
    fn failed_check_is_durable_and_only_an_explicit_matching_recheck_can_pass() {
        let repo = Repo::new("sha1");
        let driver = completed(&repo);
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        driver.evidence.set(Evidence::FailedCheck);
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        let before = tree(&repo.state);
        let blocked = success(output(&mut repo.normal("preview")));
        assert_eq!(blocked["next"], "operator");
        assert_eq!(blocked["verified"], false);
        let negative = blocked["negative_sequence"].as_u64().unwrap();
        driver.evidence.set(Evidence::Good);
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        assert_eq!(driver.recheck(negative + 1), ExitCode::FAILURE);
        assert_eq!(driver.reviews.get(), 1);
        assert_eq!(tree(&repo.state), before);
        assert_eq!(driver.recheck(negative), ExitCode::SUCCESS);
        assert_eq!(driver.recheck(negative), ExitCode::FAILURE);
        let done = success(output(&mut repo.normal("preview")));
        assert!(done["verified_tasks"]["build"].is_string());
        assert_eq!(driver.reviews.get(), 2);
        assert_eq!(driver.reports.get(), 1);
    }

    #[test]
    fn lost_admission_then_live_then_terminal_yields_one_scoped_candidate() {
        let repo = Repo::new("sha256");
        let mut plan: Value = serde_json::from_str(ROUTING_PLAN).unwrap();
        plan["tasks"][0]["writes"] = json!(["tracked.txt"]);
        let mut other = plan["tasks"][0].clone();
        other["id"] = json!("other");
        other["goal"] = json!("Document");
        other["writes"] = json!(["other.md"]);
        plan["tasks"].as_array_mut().unwrap().push(other);
        fs::write(&repo.plan, plan.to_string()).unwrap();
        success(output(&mut repo.run("init")));
        let mut driver = Driver::new(&repo);
        driver.lose_ack = true;
        assert_eq!(driver.step(), ExitCode::FAILURE);
        assert_eq!(
            driver
                .checked
                .borrow()
                .as_ref()
                .unwrap()
                .0
                .model
                .provider_id,
            "opencode"
        );
        assert_eq!(success(output(&mut repo.run("status")))["dispatches"], 1);
        fs::write(repo.assigned.join("tracked.txt"), "candidate\n").unwrap();
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        commit(&repo, "tracked.txt");
        driver.finished.set(true);
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        let before = tree(&repo.state);
        let review = success(output(&mut repo.normal("preview")));
        assert_eq!(review["next"], "review");
        assert_eq!(review["stage"], "report");
        refusal(output(&mut repo.normal("step")), 1, "normal.host_required");
        assert_eq!(review["exit"], "completed");
        assert_eq!(review["verified"], false);
        assert_eq!(review["changed_paths"], json!(["tracked.txt"]));
        assert_eq!(review["attempt"]["number"], 1);
        assert_eq!(
            review["candidate"],
            strings(&repo.assigned, &["rev-parse", "HEAD"])
        );
        assert_eq!(
            strings(&repo.assigned, &["show", "HEAD:tracked.txt"]),
            "candidate"
        );
        assert_eq!(
            strings(&repo.source, &["show", "HEAD:tracked.txt"]),
            "baseline"
        );
        // A terminal session and a scoped diff do not authenticate a report.
        assert_eq!(driver.step(), ExitCode::FAILURE);
        fs::write(repo.assigned.join("extra.txt"), "outside").unwrap();
        commit(&repo, "extra.txt");
        refusal(
            output(&mut repo.normal("preview")),
            1,
            "normal.candidate_rejected",
        );
        assert_eq!(tree(&repo.state), before);
        assert_eq!(
            (
                driver.creates.get(),
                driver.prompts.get(),
                driver.polls.get()
            ),
            (1, 1, 2)
        );
    }

    fn routed() -> Repo {
        let repo = Repo::new("sha1");
        fs::write(&repo.plan, ROUTING_PLAN).unwrap();
        let routing = Routing::new();
        let (policy, _) = routing.compiled("active.json", None);
        success(output(&mut repo.run("init")));
        success(output(
            routing
                .run_command("activate", &repo)
                .arg("--policy")
                .arg(policy),
        ));
        repo
    }

    #[test]
    fn driver_must_prove_boundary_and_policy_must_survive_the_check() {
        let repo = routed();
        let before = tree(&repo.state);
        let mut driver = Driver::new(&repo);
        driver.root = None;
        assert_eq!(driver.step(), ExitCode::FAILURE);
        driver.root = Some(repo.source.clone());
        assert_eq!(driver.step(), ExitCode::FAILURE);
        assert_eq!(tree(&repo.state), before);
        let journal = fs::read(repo.state.join("checkpoint.json")).unwrap();
        driver.root = Some(repo.assigned.clone());
        driver.remove_policy = true;
        assert_eq!(driver.step(), ExitCode::from(3));
        assert_eq!(
            fs::read(repo.state.join("checkpoint.json")).unwrap(),
            journal
        );
        assert_eq!(driver.creates.get(), 0);
    }

    #[test]
    fn worker_failure_leaves_dirty_files_and_the_decision_with_the_operator() {
        let repo = routed();
        let mut driver = Driver::new(&repo);
        driver.failed = true;
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        let path = repo.assigned.join("tracked.txt");
        fs::write(&path, "partial").unwrap();
        driver.finished.set(true);
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        let before = tree(&repo.state);
        let result = success(output(&mut repo.normal("preview")));
        assert_eq!(result["next"], "operator");
        assert_eq!(result["exit"], "failed");
        assert_eq!(result["verified"], false);
        assert!(result.get("candidate").is_none());
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        assert_eq!(tree(&repo.state), before);
        assert_eq!(fs::read_to_string(path).unwrap(), "partial");
        assert_eq!(driver.prompts.get(), 1);
    }

    #[test]
    fn polling_a_bound_busy_session_does_not_consume_more_ledger_space() {
        let repo = routed();
        let driver = Driver::new(&repo);
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        let checkpoint = repo.state.join("checkpoint.json");
        let bound = fs::read(&checkpoint).unwrap();
        for _ in 0..3 {
            assert_eq!(driver.step(), ExitCode::SUCCESS);
            assert!(
                fs::read(&checkpoint).unwrap() == bound,
                "poll rewrote the checkpoint"
            );
            assert_eq!(
                success(output(&mut repo.normal("preview")))["next"],
                "reconcile"
            );
        }
        driver.finished.set(true);
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        assert_ne!(fs::read(checkpoint).unwrap().len(), bound.len());
        assert_eq!(driver.polls.get(), 5);
        assert_eq!(driver.prompts.get(), 1);
    }

    #[test]
    fn measure_counts_a_reopened_normal_worker_once_and_refuses_a_torn_trace() {
        use metatron_host_opencode::telemetry::TelemetryWriter;
        let repo = routed();
        let driver = Driver::new(&repo);
        let path = repo.state.join("telemetry.jsonl");
        for finished in [false, false, true] {
            driver.finished.set(finished);
            let mut writer = TelemetryWriter::open(&repo.state).unwrap();
            assert_eq!(
                metatron_cli::run_observed(
                    repo.normal("step").get_args().map(OsStr::to_owned),
                    &driver,
                    &mut writer,
                ),
                ExitCode::SUCCESS
            );
            assert_eq!(writer.health().failed_writes, 0);
        }
        let checkpoint = fs::read(repo.state.join("checkpoint.json")).unwrap();
        let read = || success(output(cli().arg("measure").arg(&path)));
        let report = read();
        assert_eq!(report["schema"], "metatron.measure/1");
        assert_eq!(report["status"], "clean");
        let numbers = &report["measurements"];
        assert_eq!(numbers["attempts"], 1);
        assert_eq!(numbers["counts"]["events"]["prompt_accepted"], 1);
        assert_eq!(numbers["counts"]["events"]["worker_usage"], 1);
        assert_eq!(numbers["counts"]["worker_exits"]["completed"], 1);
        assert_eq!(numbers["flags"]["resumed"], true);
        let mut bytes = fs::read(&path).unwrap();
        bytes.extend_from_slice(b"{\"partial\":");
        fs::write(&path, bytes).unwrap();
        let torn = read();
        assert_eq!(torn["status"], "refused");
        assert!(torn["measurements"].is_null());
        assert_eq!(
            fs::read(repo.state.join("checkpoint.json")).unwrap(),
            checkpoint
        );
    }

    #[test]
    fn archived_primary_is_dispatched_but_archive_loss_does_not_block_recovery() {
        let repo = routed();
        let driver = Driver::new(&repo);
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        assert_eq!(
            driver.checked.borrow().as_ref().unwrap().0.model,
            ModelRef::new("opencode", "host-m-a")
        );
        fs::remove_dir_all(repo.state.join("routing")).unwrap();
        driver.finished.set(true);
        assert_eq!(driver.step(), ExitCode::SUCCESS);
        assert_eq!(
            success(output(&mut repo.normal("preview")))["next"],
            "review"
        );
        assert_eq!(
            (
                driver.creates.get(),
                driver.prompts.get(),
                driver.polls.get()
            ),
            (1, 1, 1)
        );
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
