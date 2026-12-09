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
