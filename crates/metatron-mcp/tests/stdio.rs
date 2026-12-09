use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

use metatron_core::{
    lifecycle::{FailedWorktree, ObjectFormat, RunContext, TerminalObservation, TrustedAction},
    plan::ValidatedPlan,
    runtime::{Attestation, Runtime},
    store::CheckpointStore,
};
use serde_json::{Value, json};

const LEGACY: &str = "2025-11-25";
const MODERN: &str = "2026-07-28";
const VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const CLIENT_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const CLIENT_INFO: &str = "io.modelcontextprotocol/clientInfo";
const SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let fixture = Self(private_dir());
        let plan = ValidatedPlan::parse(
            r#"{
              "mode":"Standard","max_parallel":2,"max_dispatches":3,
              "tasks":[
                {"id":"a","role":"FORGE","archangel":"MICHAEL","goal":"private goal",
                 "depends_on":[],"reads":[],"writes":["a"],"checks":["tests"],"skills":[]},
                {"id":"b","role":"FORGE","archangel":"MICHAEL","goal":"b",
                 "depends_on":[],"reads":[],"writes":["b"],"checks":["tests"],"skills":[]}
              ]
            }"#,
        )
        .unwrap();
        Runtime::create(fixture.store(), plan, context(), ObjectFormat::Sha1).unwrap();
        fixture
    }

    fn store(&self) -> CheckpointStore {
        CheckpointStore::new(&self.0).unwrap()
    }

    fn runtime(&self) -> Runtime {
        Runtime::open(self.store(), context(), ObjectFormat::Sha1)
    }

    fn checkpoint(&self) -> Vec<u8> {
        fs::read(self.0.join("checkpoint.json")).unwrap()
    }

    fn binary(&self, principal: &str, backend: &str) -> Command {
        launch(&self.0, principal, backend)
    }

    fn spawn(&self, principal: &str) -> Child {
        self.binary(principal, "private-backend").spawn().unwrap()
    }

    fn run(&self, principal: &str, messages: &[Value]) -> Vec<Value> {
        let mut input: Vec<u8> = Vec::new();
        for message in messages {
            writeln!(input, "{message}").unwrap();
        }
        self.exchange(principal, &input)
    }

    fn exchange(&self, principal: &str, input: &[u8]) -> Vec<Value> {
        let mut child = self.spawn(principal);
        child.stdin.take().unwrap().write_all(input).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        BufReader::new(&output.stdout[..])
            .lines()
            .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// An empty private directory for refusals that must leave no trace.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        Self(private_dir())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn private_dir() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    loop {
        let path = env::temp_dir().join(format!(
            "metatron-mcp-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        match builder.create(&path) {
            Ok(()) => return path,
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => panic!("test directory: {err}"),
        }
    }
}

fn launch(directory: &Path, principal: &str, backend: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_metatron-mcp"));
    cmd.arg(directory)
        .args([
            principal,
            "private-run",
            backend,
            "private-worktree",
            "sha1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn context() -> RunContext {
    RunContext {
        run_id: "private-run".into(),
        backend: "private-backend".into(),
        worktree: "private-worktree".into(),
    }
}

fn request(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params})
}

fn initialize(id: u64, version: &str) -> Value {
    request(
        id,
        "initialize",
        json!({
            "protocolVersion":version,
            "capabilities":{},
            "clientInfo":{"name":"test","version":"1"},
        }),
    )
}

fn initialized() -> Value {
    json!({"jsonrpc":"2.0","method":"notifications/initialized"})
}

fn modern(id: u64, method: &str, mut params: Value) -> Value {
    params["_meta"] = json!({
        (VERSION):MODERN,
        "io.modelcontextprotocol/clientCapabilities":{},
        "io.modelcontextprotocol/clientInfo":{"name":"test","version":"1"},
    });
    request(id, method, params)
}

fn call(id: u64, name: &str, arguments: Value) -> Value {
    modern(id, "tools/call", json!({"name":name,"arguments":arguments}))
}

fn code(reply: &Value, expected: i32) {
    assert_eq!(reply["error"]["code"], expected, "{reply}");
    assert!(reply.get("result").is_none());
}

fn result(reply: &Value) -> &Value {
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    &reply["result"]["structuredContent"]
}

fn tool_error(reply: &Value, expected: &str) {
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    assert_eq!(reply["result"]["structuredContent"]["code"], expected);
}

#[test]
fn legacy_gates_tools_and_accepts_ping_during_setup() {
    let f = Fixture::new();
    let starting = f.checkpoint();
    let replies = f.run("conductor", &[
        initialized(),
        request(1, "ping", json!({})),
        request(2, "tools/list", json!({})),
        initialize(3, "2025-03-26"),
        request(4, "ping", json!({})),
        request(5, "tools/list", json!({})),
        request(6, "notifications/initialized", json!({})),
        request(7, "tools/list", json!({})),
        json!({"jsonrpc":"2.0","method":"notifications/initialized","params":{"principal":"other"}}),
        request(8, "tools/list", json!({})),
        initialized(),
        request(9, "tools/list", json!({})),
        request(10, "tools/call", json!({"name":"status"})),
        request(11, "server/discover", json!({})),
        modern(12, "tools/list", json!({})),
        initialize(13, LEGACY),
    ]);
    assert_eq!(replies.len(), 13);
    assert_eq!(replies[0]["result"], json!({}));
    code(&replies[1], -32000);
    assert_eq!(replies[2]["result"]["protocolVersion"], LEGACY);
    assert_eq!(
        replies[2]["result"]["capabilities"]["tools"]["listChanged"],
        false
    );
    assert_eq!(replies[2]["result"]["serverInfo"]["name"], "metatron-mcp");
    assert_eq!(replies[3]["result"], json!({}));
    code(&replies[4], -32000);
    code(&replies[5], -32601);
    code(&replies[6], -32000);
    code(&replies[7], -32000);
    assert_eq!(replies[8]["result"]["tools"].as_array().unwrap().len(), 6);
    assert!(replies[8]["result"].get("resultType").is_none());
    assert_eq!(result(&replies[9])["revision"], 0);
    code(&replies[10], -32000);
    code(&replies[11], -32022);
    code(&replies[12], -32000);
    assert_eq!(starting, f.checkpoint());
}

#[test]
fn modern_discovery_is_independent_and_tools_require_per_request_version() {
    let f = Fixture::new();
    let starting = f.checkpoint();
    let replies = f.run(
        "observer",
        &[
            request(
                1,
                "server/discover",
                json!({"_meta":{(VERSION):"2099-01-01"}}),
            ),
            request(2, "server/discover", json!({})),
            request(3, "tools/list", json!({})),
            modern(4, "tools/list", json!({})),
            initialized(),
            modern(5, "server/discover", json!({})),
            request(6, "tools/list", json!({"_meta":{(VERSION):LEGACY}})),
            initialize(7, LEGACY),
            call(8, "status", json!({"task":"a"})),
        ],
    );
    assert_eq!(replies.len(), 8);
    code(&replies[0], -32022);
    assert_eq!(replies[0]["error"]["data"]["requested"], "2099-01-01");
    let discovery = &replies[1]["result"];
    assert_eq!(discovery, &replies[4]["result"]);
    assert_eq!(discovery["resultType"], "complete");
    assert_eq!(discovery["supportedVersions"], json!([MODERN, LEGACY]));
    assert_eq!(
        discovery["capabilities"],
        json!({"tools":{"listChanged":false}})
    );
    assert_eq!(discovery["_meta"][SERVER_INFO]["name"], "metatron-mcp");
    assert!(discovery.get("serverInfo").is_none());
    code(&replies[2], -32000);
    assert_eq!(replies[3]["result"]["resultType"], "complete");
    let catalog = replies[3]["result"]["tools"].as_array().unwrap();
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0]["name"], "status");
    code(&replies[5], -32022);
    code(&replies[6], -32000);
    assert_eq!(replies[7]["result"]["resultType"], "complete");
    assert_eq!(
        result(&replies[7])["task"],
        json!({"id":"a","state":"ready","worktreeHeld":false})
    );
    assert!(!replies[7].to_string().contains("private"));
    assert_eq!(starting, f.checkpoint());
}

#[test]
fn invalid_legacy_client_shapes_do_not_prevent_modern_discovery() {
    let f = Fixture::new();
    let starting = f.checkpoint();
    let cases = [
        ("capabilities", json!({"roots":true})),
        ("capabilities", json!({"roots":{"listChanged":"true"}})),
        (
            "capabilities",
            json!({"tasks":{"requests":{"sampling":{"createMessage":true}}}}),
        ),
        (
            "capabilities",
            json!({"elicitation":{"form":{"applyDefaults":17}}}),
        ),
        (
            "clientInfo",
            json!({"name":"test","version":"1","title":17}),
        ),
        (
            "clientInfo",
            json!({"name":"test","version":"1","icons":[{"src":"icon","sizes":[17]}]}),
        ),
    ];
    let mut messages = Vec::new();
    for (index, (field, value)) in cases.into_iter().enumerate() {
        let mut request = initialize(index as u64 + 1, LEGACY);
        request["params"][field] = value;
        messages.push(request);
    }
    messages.push(modern(20, "server/discover", json!({})));
    let replies = f.run("observer", &messages);
    for reply in &replies[..replies.len() - 1] {
        code(reply, -32602);
    }
    assert_eq!(replies.last().unwrap()["result"]["resultType"], "complete");
    assert_eq!(starting, f.checkpoint());
}

#[test]
fn invalid_modern_client_shapes_and_opaque_data_do_not_prevent_legacy_initialize() {
    let f = Fixture::new();
    let starting = f.checkpoint();
    let mut input = Vec::new();
    for (index, (field, value)) in [
        (CLIENT_CAPABILITIES, json!({"roots":true})),
        (CLIENT_CAPABILITIES, json!({"sampling":{"tools":[]}})),
        (
            CLIENT_CAPABILITIES,
            json!({"extensions":{"vendor/example":false}}),
        ),
        (
            CLIENT_INFO,
            json!({"name":"test","version":"1","icons":null}),
        ),
        (
            CLIENT_INFO,
            json!({"name":"test","version":"1","icons":[{"src":"icon","theme":"other"}]}),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let mut request = modern(index as u64 + 1, "server/discover", json!({}));
        request["params"]["_meta"][field] = value;
        writeln!(input, "{request}").unwrap();
    }
    let deep = format!("{}0{}", "[".repeat(512), "]".repeat(512));
    for (index, opaque) in [
        r#"{"x":1,"\u0078":2}"#,
        r#""\uD800""#,
        r#"{"\uDC00":0}"#,
        &deep,
    ]
    .into_iter()
    .enumerate()
    {
        let mut request = modern(index as u64 + 10, "server/discover", json!({}));
        request["params"]["_meta"][CLIENT_CAPABILITIES] =
            json!({"extensions":{"vendor/example":{"opaque":"replace-me"}}});
        writeln!(
            input,
            "{}",
            request.to_string().replace("\"replace-me\"", opaque)
        )
        .unwrap();
    }
    writeln!(input, "{}", initialize(20, LEGACY)).unwrap();
    writeln!(input, "{}", initialized()).unwrap();
    writeln!(input, "{}", request(21, "tools/list", json!({}))).unwrap();
    let replies = f.exchange("observer", &input);
    assert_eq!(replies.len(), 11);
    for reply in &replies[..5] {
        code(reply, -32602);
    }
    for reply in &replies[5..9] {
        code(reply, -32700);
        assert!(reply["id"].is_null());
    }
    assert_eq!(replies[9]["result"]["protocolVersion"], LEGACY);
    assert_eq!(replies[10]["result"]["tools"][0]["name"], "status");
    assert_eq!(starting, f.checkpoint());
}

#[test]
fn valid_client_metadata_and_opaque_extensions_work_on_both_families() {
    let f = Fixture::new();
    let caps = json!({
        "roots":{"listChanged":true},
        "sampling":{"context":{},"tools":{}},
        "elicitation":{"form":{"applyDefaults":true},"url":{}},
        "extensions":{"vendor/example":{"future":[null, true, {"content":"𐐀"}]}},
        "experimental":{"opaque":{"deep":[{"key":3}]}},
        "unknownCapability":{"future":false},
    });
    let info = json!({
        "name":"opencode","version":"test","title":"OpenCode","description":"test",
        "websiteUrl":"https://example.invalid","icons":[{"src":"icon","mimeType":"image/png","sizes":["48x48"],"theme":"dark"}],
        "unknown":{"future":true},
    });
    let mut legacy = initialize(1, LEGACY);
    legacy["params"]["clientInfo"] = info.clone();
    legacy["params"]["capabilities"] = caps.clone();
    let mut modern = modern(1, "tools/list", json!({}));
    modern["params"]["_meta"][CLIENT_CAPABILITIES] = caps;
    modern["params"]["_meta"][CLIENT_INFO] = info;
    let replies = f.run(
        "observer",
        &[legacy, initialized(), request(2, "tools/list", json!({}))],
    );
    assert_eq!(replies[0]["result"]["protocolVersion"], LEGACY);
    assert_eq!(replies[1]["result"]["tools"][0]["name"], "status");
    let modern = modern.to_string().replace('𐐀', r#"\uD801\uDC00"#);
    assert_eq!(
        f.exchange("observer", format!("{modern}\n").as_bytes())[0]["result"]["tools"][0]["name"],
        "status"
    );
}

#[test]
fn launch_refuses_checkpoint_without_native_lock_and_creates_none() {
    let f = Fixture::new();
    let checkpoint = f.checkpoint();
    let dir = Scratch::new();
    let path = dir.0.join("checkpoint.json");
    fs::write(&path, &checkpoint).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let output = launch(&dir.0, "observer", "private-backend")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(!dir.0.join("checkpoint.lock").exists());
    assert_eq!(fs::read(&path).unwrap(), checkpoint);
}

#[test]
fn launch_rejects_unknown_principal_and_mismatching_bound_context() {
    let f = Fixture::new();
    let starting = f.checkpoint();
    for (principal, backend) in [
        ("worker", "private-backend"),
        ("unknown", "private-backend"),
        ("conductor", "mismatch-secret"),
    ] {
        let output = f.binary(principal, backend).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(
            !String::from_utf8(output.stderr)
                .unwrap()
                .contains("mismatch-secret")
        );
    }
    assert_eq!(starting, f.checkpoint());
}

#[test]
fn role_arguments_and_tool_allowlist_prevent_all_unauthorized_writes() {
    let f = Fixture::new();
    let starting = f.checkpoint();
    let denied = f.run(
        "observer",
        &[
            call(1, "reserve", json!({"expectedRevision":0,"task":"a"})),
            call(2, "pause", json!({"expectedRevision":0})),
            call(3, "resume", json!({"expectedRevision":0})),
            call(4, "cancel", json!({"expectedRevision":0})),
            call(5, "retry", json!({"expectedRevision":0,"task":"a"})),
        ],
    );
    assert_eq!(denied.len(), 5);
    for reply in denied {
        tool_error(&reply, "forbidden");
    }
    let mut attempts: Vec<_> = [
        "approve",
        "dispatch",
        "bind",
        "report",
        "host/cancel",
        "attest",
        "verify",
        "release_worktree_hold",
    ]
    .into_iter()
    .map(|name| call(1, name, json!({})))
    .collect();
    for field in [
        "principal",
        "runId",
        "objectFormat",
        "worktree",
        "trustedAction",
        "worker",
        "observed",
    ] {
        attempts.push(call(
            2,
            "reserve",
            json!({"expectedRevision":0,"task":"a",(field):"private-injection"}),
        ));
    }
    attempts.extend([
        call(3, "pause", json!({"expectedRevision":null})),
        call(4, "pause", json!({"expectedRevision":-1})),
        call(5, "pause", json!({"expectedRevision":0.0})),
        call(6, "pause", json!({"expectedRevision":"0"})),
        call(7, "reserve", json!({"expectedRevision":0,"task":"a/b"})),
        call(
            8,
            "reserve",
            json!({"expectedRevision":0,"task":"a".repeat(65)}),
        ),
        call(9, "status", json!({"events":true})),
        call(10, "status", json!(null)),
        modern(
            11,
            "tools/call",
            json!({"name":"pause","arguments":{"expectedRevision":0},"principal":"conductor"}),
        ),
        request(
            12,
            "tools/call",
            json!({"name":"pause","arguments":{"expectedRevision":0},"_meta":{
                (VERSION): MODERN, "principal":"conductor"
            }}),
        ),
    ]);
    let replies = f.run("conductor", &attempts);
    assert_eq!(replies.len(), attempts.len());
    for reply in replies {
        code(&reply, -32602);
        assert!(!reply.to_string().contains("private-injection"));
    }
    let mut notification = call(1, "cancel", json!({"expectedRevision":0}));
    notification.as_object_mut().unwrap().remove("id");
    assert!(f.run("conductor", &[notification]).is_empty());
    assert_eq!(starting, f.checkpoint());
}

#[test]
fn framing_recovers_after_bad_input_without_executing_a_partial_request() {
    let f = Fixture::new();
    let starting = f.checkpoint();
    let pause = call(1, "pause", json!({"expectedRevision":0})).to_string();
    let mut input = pause.as_bytes().to_vec();
    input.extend(vec![b' '; 64 * 1024]);
    input.extend_from_slice(b"\n\xff\n{\"broken\":\n[]\n");
    for id in ["null", "true", "[]", "{}", "1.5", "9007199254740992"] {
        writeln!(
            input,
            "{}",
            pause.replace("\"id\":1", &format!("\"id\":{id}"))
        )
        .unwrap();
    }
    writeln!(input, "{}", pause.replace("\"id\":1", "\"id\":1,\"id\":2")).unwrap();
    writeln!(
        input,
        "{}",
        pause.replace(
            "\"expectedRevision\":0",
            "\"expectedRevision\":1,\"expectedRevision\":0"
        )
    )
    .unwrap();
    writeln!(
        input,
        "{}",
        call(2, "status", json!({}))
            .to_string()
            .replace("\"id\":2", "\"id\":\"sync\"")
            .replace("status", "st\\u0061tus")
    )
    .unwrap();
    input.extend_from_slice(pause.as_bytes()); // No newline, so this is not a frame.
    let replies = f.exchange("conductor", &input);
    assert_eq!(replies.len(), 14);
    for reply in &replies[..3] {
        code(reply, -32700);
        assert!(reply["id"].is_null());
    }
    for reply in &replies[3..10] {
        code(reply, -32600);
        assert!(reply["id"].is_null());
    }
    for reply in &replies[10..12] {
        code(reply, -32700);
        assert!(reply["id"].is_null());
    }
    assert_eq!(replies[12]["id"], "sync");
    assert_eq!(result(&replies[12])["revision"], 0);
    code(&replies[13], -32700);
    assert_eq!(starting, f.checkpoint());
}

#[test]
fn live_reservation_pause_resume_and_cancel_publish_without_releasing_attempt() {
    let f = Fixture::new();
    let replies = f.run(
        "conductor",
        &[
            call(1, "reserve", json!({"expectedRevision":0,"task":"a"})),
            call(2, "pause", json!({"expectedRevision":0})),
            call(3, "pause", json!({"expectedRevision":2})),
            call(4, "reserve", json!({"expectedRevision":3,"task":"b"})),
            call(5, "status", json!({})),
            call(6, "resume", json!({"expectedRevision":3})),
            call(7, "cancel", json!({"expectedRevision":4})),
            call(8, "status", json!({"task":"a"})),
            call(9, "status", json!({"task":"b"})),
            call(10, "resume", json!({"expectedRevision":5})),
        ],
    );
    assert_eq!(
        result(&replies[0]),
        &json!({"revision":2,"task":"a","attempt":1})
    );
    tool_error(&replies[1], "stale_revision");
    assert_eq!(result(&replies[2])["revision"], 3);
    tool_error(&replies[3], "lifecycle_rejected");
    let paused = result(&replies[4]);
    assert_eq!(paused["state"], "paused");
    assert_eq!(paused["occupiedSlots"], 1);
    assert_eq!(paused["ready"], json!([]));
    assert_eq!(result(&replies[5])["revision"], 4);
    assert_eq!(result(&replies[6])["revision"], 5);
    let status = result(&replies[7]);
    assert_eq!(status["state"], "cancelled");
    assert_eq!(status["occupiedSlots"], 1);
    assert_eq!(status["dispatches"], 1);
    assert_eq!(status["task"]["state"], "ready"); // Reserved, not bound to a worker.
    assert_eq!(status["ready"], json!([]));
    assert_eq!(result(&replies[8])["task"]["state"], "cancelled");
    tool_error(&replies[9], "lifecycle_rejected");
    assert_eq!(f.runtime().snapshot().unwrap().revision(), 5);
}

#[test]
fn reservation_is_published_before_reply_and_reopen_fences_unreconciled_work() {
    let f = Fixture::new();
    let mut child = f.spawn("conductor");
    writeln!(
        child.stdin.as_mut().unwrap(),
        "{}",
        call(1, "reserve", json!({"expectedRevision":0,"task":"a"}))
    )
    .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(result(&reply)["revision"], 2);
    let snapshot = f.runtime().snapshot().unwrap();
    assert_eq!(snapshot.revision(), 2);
    assert_eq!(snapshot.run().unreconciled().len(), 1);
    drop(child.stdin.take());
    assert!(child.wait_with_output().unwrap().status.success());
    let checkpoint = f.checkpoint();
    let replies = f.run(
        "conductor",
        &[
            call(1, "reserve", json!({"expectedRevision":0,"task":"a"})),
            call(2, "status", json!({})),
            call(3, "reserve", json!({"expectedRevision":2,"task":"b"})),
        ],
    );
    assert_eq!(replies[0]["id"], reply["id"]);
    tool_error(&replies[0], "stale_revision");
    let status = result(&replies[1]);
    assert_eq!(status["revision"], 2);
    assert_eq!(status["unreconciledAttempts"], 1);
    assert_eq!(status["ready"], json!([]));
    tool_error(&replies[2], "lifecycle_rejected");
    assert_eq!(checkpoint, f.checkpoint());
}

#[test]
fn settled_task_retry_updates_the_ledger_without_reserving_again() {
    let f = Fixture::new();
    let mut driver = f.runtime();
    let reserved = driver.reserve(0, "a").unwrap();
    let attempt = reserved.value.attempt;
    let terminal = driver
        .attest(
            reserved.revision,
            Attestation::from_trusted_driver(TrustedAction::Terminal {
                attempt: attempt.clone(),
                observation: TerminalObservation::NoWorker,
            }),
        )
        .unwrap();
    let settled = driver
        .attest(
            terminal.revision,
            Attestation::from_trusted_driver(TrustedAction::SettleFailure {
                attempt,
                worktree: FailedWorktree::Unchanged,
                evidence: "private evidence".into(),
            }),
        )
        .unwrap();
    let replies = f.run(
        "conductor",
        &[
            call(
                1,
                "retry",
                json!({"expectedRevision":settled.revision,"task":"a"}),
            ),
            call(2, "status", json!({"task":"a"})),
        ],
    );
    assert_eq!(result(&replies[0])["revision"], settled.revision + 1);
    let status = result(&replies[1]);
    assert_eq!(status["task"]["state"], "retrying");
    assert_eq!(status["occupiedSlots"], 0);
    assert_eq!(status["dispatches"], 1);
    assert!(!replies[1].to_string().contains("private evidence"));
    assert_eq!(
        f.runtime().snapshot().unwrap().revision(),
        settled.revision + 1
    );
}
