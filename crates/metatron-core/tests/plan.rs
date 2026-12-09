use metatron_core::plan::{Plan, Task, ValidatedPlan};
use serde_json::{Value, json};

fn task(id: &str) -> Value {
    json!({
        "id": id, "role": "FORGE", "archangel": "MICHAEL", "goal": "Implement",
        "depends_on": [], "reads": [], "writes": [], "checks": ["Test"], "skills": []
    })
}

fn plan(tasks: Vec<Value>) -> Value {
    json!({"mode": "Standard", "max_parallel": 4, "max_dispatches": 12, "tasks": tasks})
}

#[test]
fn legacy_examples_round_trip_as_native_v2() {
    for source in [
        include_str!("../../../metatron/examples/debug.json"),
        include_str!("../../../metatron/examples/feature.json"),
        include_str!("../../../metatron/examples/ui-redesign.json"),
    ] {
        let validated = ValidatedPlan::parse(source).unwrap();
        let native = serde_json::to_value(validated.plan()).unwrap();
        assert_eq!(native["plan_version"], 2);
        let original: Value = serde_json::from_str(source).unwrap();
        for field in ["mode", "max_parallel", "max_dispatches"] {
            assert_eq!(native[field], original[field]);
        }
        let tasks = original["tasks"].as_array().unwrap();
        assert_eq!(native["tasks"].as_array().unwrap().len(), tasks.len());
        for (i, task) in tasks.iter().enumerate() {
            for (key, value) in task.as_object().unwrap() {
                assert_eq!(&native["tasks"][i][key], value);
            }
        }
        let reparsed = ValidatedPlan::parse(&native.to_string()).unwrap();
        assert_eq!(serde_json::to_value(reparsed.plan()).unwrap(), native);
    }
}

#[test]
fn rejects_inexact_wire_shapes_and_versions() {
    let good = plan(vec![task("T")]).to_string();
    for field in [
        r#""plan_version":1"#,
        r#""plan_version":3"#,
        r#""plan_version":null"#,
        r#""plan_version":"2""#,
        r#""plan_version":2.0"#,
        r#""plan_version":2,"plan_version":2"#,
        r#""objective":null"#,
        r#""approvals":["a","a"]"#,
        r#""risk":"unknown""#,
        r#""max_parallel":4"#,
        r#""lightning":true"#,
    ] {
        assert!(
            ValidatedPlan::parse(&format!("{{{field},{}", &good[1..])).is_err(),
            "{field}"
        );
    }
    for (key, value) in [
        ("checks", json!([])),
        ("skills", Value::Null),
        ("pro", json!(true)),
    ] {
        let mut invalid = task("T");
        invalid[key] = value;
        assert!(
            ValidatedPlan::parse(&plan(vec![invalid]).to_string()).is_err(),
            "{key}"
        );
    }
    let positional = json!([
        "T",
        "FORGE",
        "MICHAEL",
        "Implement",
        [],
        [],
        [],
        ["Test"],
        []
    ]);
    assert!(ValidatedPlan::parse(&plan(vec![positional]).to_string()).is_err());
    let duplicate_task_field = good.replace(r#""id":"T""#, r#""id":"T","id":"T""#);
    assert!(ValidatedPlan::parse(&duplicate_task_field).is_err());
}

#[test]
fn direct_and_nested_serde_decode_require_a_native_plan_object() {
    #[derive(serde::Deserialize)]
    struct Checkpoint {
        plan: Plan,
    }
    let legacy = plan(vec![task("T")]).to_string();
    let native = format!(r#"{{"plan_version":2,{}"#, &legacy[1..]);
    let direct = serde_json::from_str::<Plan>(&native).unwrap();
    let nested = serde_json::from_str::<Checkpoint>(&format!(r#"{{"plan":{native}}}"#)).unwrap();
    assert_eq!(nested.plan, direct);
    assert!(ValidatedPlan::parse(&legacy).is_ok());

    let positional = json!([
        2,
        "run",
        "objective",
        "low",
        [],
        [],
        "Lite",
        1,
        1,
        [task("T")]
    ]);
    let mut positional_task = plan(vec![json!([
        "T",
        "FORGE",
        "MICHAEL",
        "Implement",
        [],
        [],
        [],
        [],
        ["Test"],
        [],
        [],
        []
    ])]);
    positional_task["plan_version"] = json!(2);
    for invalid in [
        legacy,
        positional.to_string(),
        positional_task.to_string(),
        native.replace(r#""plan_version":2"#, r#""plan_version":null"#),
        native.replace(r#""plan_version":2"#, r#""plan_version":0"#),
        native.replace(r#""plan_version":2"#, r#""plan_version":3"#),
        native.replace(r#""plan_version":2"#, r#""plan_version":"2""#),
        native.replace(
            r#""plan_version":2"#,
            r#""plan_version":2,"plan_version":2"#,
        ),
        native.replace(r#""id":"T""#, r#""id":"T","id":"T""#),
        native.replace(r#""id":"T""#, r#""id":"T","unknown":true"#),
        native.replace(
            r#""mode":"Standard""#,
            r#""mode":"Standard","unknown":true"#,
        ),
    ] {
        assert!(
            serde_json::from_str::<Plan>(&invalid).is_err(),
            "direct: {invalid}"
        );
        assert!(
            serde_json::from_str::<Checkpoint>(&format!(r#"{{"plan":{invalid}}}"#)).is_err(),
            "nested: {invalid}"
        );
    }
}

#[test]
fn caps_raw_input_and_normalized_plan_bytes() {
    let legacy = plan(vec![task("T")]).to_string();
    let mut padded = format!("{legacy}{}", " ".repeat(262_144 - legacy.len()));
    assert!(ValidatedPlan::parse(&padded).is_ok());
    padded.push(' ');
    assert!(ValidatedPlan::parse(&padded).is_err());

    let mut typed = ValidatedPlan::parse(&legacy).unwrap().plan().clone();
    typed.notes = vec!["x".repeat(262_144)];
    let native = serde_json::to_string(&typed).unwrap();
    assert!(serde_json::from_str::<Plan>(&native).is_err());
    assert!(ValidatedPlan::new(typed).is_err());
}

#[test]
fn caps_scope_lengths_and_combined_counts() {
    let baseline = ValidatedPlan::parse(&plan(vec![task("T")]).to_string()).unwrap();
    let mut typed = baseline.plan().clone();
    typed.tasks[0].reads = vec!["x".repeat(1024)];
    assert!(ValidatedPlan::new(typed.clone()).is_ok());
    typed.tasks[0].reads[0].push('x');
    assert!(ValidatedPlan::new(typed).is_err());

    let task_with_scopes = |i: usize| {
        let mut candidate = task(&format!("T{i}"));
        candidate["reads"] = json!((0..32).map(|n| format!("read/{n}")).collect::<Vec<_>>());
        candidate["writes"] = json!((0..32).map(|n| format!("write/{n}")).collect::<Vec<_>>());
        candidate
    };
    let mut input = plan((0..8).map(task_with_scopes).collect());
    assert!(ValidatedPlan::parse(&input.to_string()).is_ok());
    input["tasks"]
        .as_array_mut()
        .unwrap()
        .push(scoped("T8", &["extra"], &[]));
    input["plan_version"] = json!(2);
    assert!(serde_json::from_value::<Plan>(input.clone()).is_err());
    assert!(ValidatedPlan::parse(&input.to_string()).is_err());

    let mut candidate = task_with_scopes(0);
    candidate["writes"]
        .as_array_mut()
        .unwrap()
        .push(json!("extra"));
    assert!(ValidatedPlan::parse(&plan(vec![candidate]).to_string()).is_err());
}

#[test]
fn enforces_mode_and_dispatch_ceilings() {
    for (mode, parallel, dispatches) in [("Lite", 1, 1), ("Standard", 4, 12), ("Orchestra", 10, 40)]
    {
        let mut input = json!({
            "mode": mode, "max_parallel": parallel, "max_dispatches": dispatches,
            "tasks": [task("T")]
        });
        assert!(ValidatedPlan::parse(&input.to_string()).is_ok(), "{mode}");
        for (field, limit) in [("max_parallel", parallel), ("max_dispatches", dispatches)] {
            for bad in [0, limit + 1] {
                input[field] = json!(bad);
                assert!(
                    ValidatedPlan::parse(&input.to_string()).is_err(),
                    "{mode}: {field}={bad}"
                );
            }
            input[field] = json!(limit);
        }
    }
    let mut input = plan(vec![task("A"), task("B")]);
    input["max_dispatches"] = json!(1);
    assert!(ValidatedPlan::parse(&input.to_string()).is_err());
    assert!(ValidatedPlan::parse(&plan(vec![]).to_string()).is_err());
}

#[test]
fn validates_every_role_identity_and_write_policy() {
    for (role, angel, writes_docs, writes_code) in [
        ("SCOUT", "URIEL", false, false),
        ("VISIONARY", "JOPHIEL", true, false),
        ("ARCHITECT", "RAZIEL", true, false),
        ("FORGE", "MICHAEL", true, true),
        ("ORACLE", "GABRIEL", false, false),
        ("SENTINEL", "RAPHAEL", false, false),
    ] {
        let mut candidate = task("T");
        candidate["role"] = json!(role);
        candidate["archangel"] = json!("MICHAEL");
        if role != "FORGE" {
            assert!(
                ValidatedPlan::parse(&plan(vec![candidate.clone()]).to_string()).is_err(),
                "{role}"
            );
        }
        candidate["archangel"] = json!(angel);
        for (writes, allowed) in [
            (json!([]), true),
            (json!(["docs/contract.md"]), writes_docs),
            (json!(["src/lib.rs"]), writes_code),
        ] {
            candidate["writes"] = writes;
            assert_eq!(
                ValidatedPlan::parse(&plan(vec![candidate.clone()]).to_string()).is_ok(),
                allowed,
                "{role}"
            );
        }
    }
}

#[test]
fn accepts_only_literal_portable_scopes() {
    let mut candidate = task("T");
    candidate["reads"] = json!([".", ".gitignore", "Project Notes/Plan.md"]);
    candidate["writes"] = json!(["src", "docs/contract.md"]);
    assert!(ValidatedPlan::parse(&plan(vec![candidate.clone()]).to_string()).is_ok());
    candidate["writes"] = json!(["."]);
    assert!(ValidatedPlan::parse(&plan(vec![candidate.clone()]).to_string()).is_err());
    candidate["writes"] = json!([]);
    for bad in [
        "",
        "/",
        "/src",
        "./src",
        "src/./file",
        "src/../file",
        "src//file",
        "src/",
        "src/*",
        "src/[a]",
        "src/?",
        "src\\file",
        "\\\\host\\share",
        "C:file",
        "file:stream",
        "file\u{0}",
        "file\n",
        "file\u{7f}",
        "src/file.",
        "src/file ",
        "src/ file",
        "NUL.txt",
        "src/com1",
        "src/AUX .txt",
        "file~1",
        "src/é",
        "src/.GIT/config",
    ] {
        candidate["reads"] = json!([bad]);
        assert!(
            ValidatedPlan::parse(&plan(vec![candidate.clone()]).to_string()).is_err(),
            "{bad:?}"
        );
    }
}

#[test]
fn revalidates_helper_semantics_and_preserves_metadata() {
    let mut input = plan(vec![task("T")]);
    input["run_id"] = json!("run-1");
    input["objective"] = json!("Deliver");
    input["risk"] = json!("high");
    input["approvals"] = json!(["top"]);
    input["notes"] = json!(["note"]);
    input["tasks"][0]["non_goals"] = json!(["no deployment"]);
    input["tasks"][0]["approvals"] = json!(["task"]);
    input["tasks"][0]["stop_conditions"] = json!(["out of scope"]);
    let validated = ValidatedPlan::parse(&input.to_string()).unwrap();
    input["plan_version"] = json!(2);
    assert_eq!(serde_json::to_value(validated.plan()).unwrap(), input);
    let mut edited = validated.plan().clone();
    edited.tasks[0].checks = vec!["Test".into(), "Test".into()];
    assert!(ValidatedPlan::new(edited).is_err());

    for (field, value) in [
        ("id", json!("-bad")),
        ("id", json!("a".repeat(65))),
        ("goal", json!(" ")),
        ("checks", json!(["\t"])),
        ("skills", json!(["one", "one"])),
        ("reads", json!(["x", "x"])),
    ] {
        let mut candidate = task("T");
        candidate[field] = value;
        assert!(
            ValidatedPlan::parse(&plan(vec![candidate]).to_string()).is_err(),
            "{field}"
        );
    }
}

#[test]
fn rejects_blank_and_duplicate_approvals_at_each_boundary() {
    let baseline = ValidatedPlan::parse(&plan(vec![task("A")]).to_string()).unwrap();
    for names in [vec![""], vec![" \t\n"], vec!["release", "release"]] {
        for task_level in [false, true] {
            let mut typed = baseline.plan().clone();
            let approvals = if task_level {
                &mut typed.tasks[0].approvals
            } else {
                &mut typed.approvals
            };
            *approvals = names.iter().map(|name| (*name).into()).collect();

            let mut wire = serde_json::to_value(&typed).unwrap();
            let source = wire.to_string();
            assert!(
                ValidatedPlan::parse(&source).is_err(),
                "native {task_level}: {names:?}"
            );
            assert!(
                serde_json::from_str::<Plan>(&source).is_err(),
                "serde {task_level}: {names:?}"
            );
            if task_level {
                assert!(serde_json::from_value::<Task>(wire["tasks"][0].clone()).is_err());
            }
            wire.as_object_mut().unwrap().remove("plan_version");
            assert!(
                ValidatedPlan::parse(&wire.to_string()).is_err(),
                "legacy {task_level}: {names:?}"
            );
            assert!(
                ValidatedPlan::new(typed).is_err(),
                "typed {task_level}: {names:?}"
            );
        }
    }
}

#[test]
fn allows_the_same_approval_name_in_distinct_bindings() {
    let mut input = plan(vec![task("A"), task("B")]);
    input["approvals"] = json!(["release"]);
    input["tasks"][0]["approvals"] = json!(["release"]);
    input["tasks"][1]["approvals"] = json!(["release"]);
    let validated = ValidatedPlan::parse(&input.to_string()).unwrap();
    let native = serde_json::to_string(validated.plan()).unwrap();
    let decoded: Plan = serde_json::from_str(&native).unwrap();
    assert_eq!(decoded.approvals, ["release"]);
    assert_eq!(decoded.tasks[0].id, "A");
    assert_eq!(decoded.tasks[0].approvals, ["release"]);
    assert_eq!(decoded.tasks[1].id, "B");
    assert_eq!(decoded.tasks[1].approvals, ["release"]);
    assert!(ValidatedPlan::new(decoded).is_ok());
}

fn dependent(id: &str, depends_on: &[&str]) -> Value {
    let mut result = task(id);
    result["depends_on"] = json!(depends_on);
    result
}

#[test]
fn rejects_invalid_graphs_even_with_an_independent_root() {
    for tasks in [
        vec![task("A"), task("A")],
        vec![task("A"), dependent("B", &["missing"])],
        vec![task("A"), dependent("B", &["B"])],
        vec![task("A"), dependent("B", &["C"]), dependent("C", &["B"])],
    ] {
        assert!(ValidatedPlan::parse(&plan(tasks).to_string()).is_err());
    }
}

#[test]
fn ranks_by_longest_successor_chain_then_original_order() {
    let input = plan(vec![
        task("z"),
        dependent("leaf", &["bridge"]),
        task("a"),
        dependent("bridge", &["critical"]),
        dependent("fan1", &["z"]),
        dependent("fan2", &["z"]),
        dependent("fan3", &["z"]),
        dependent("other", &["a"]),
        task("critical"),
    ]);
    let validated = ValidatedPlan::parse(&input.to_string()).unwrap();
    let eligible = ["a", "critical", "z", "bridge", "leaf"];
    assert_eq!(
        validated.ready(&[], &[], &eligible, 4, 4),
        ["critical", "z", "a"]
    );
    assert_eq!(
        validated.ready(&["critical"], &[], &eligible, 4, 4),
        ["z", "a", "bridge"]
    );
    assert_eq!(
        validated.ready(&["critical", "bridge"], &[], &["leaf"], 4, 4),
        ["leaf"]
    );
    assert_eq!(
        validated.ready(&[], &["critical"], &["bridge"], 4, 4),
        Vec::<&str>::new()
    );
}

#[test]
fn contradictory_active_and_verified_ids_block_the_whole_batch() {
    let input = plan(vec![task("A"), dependent("B", &["A"]), task("C")]);
    let validated = ValidatedPlan::parse(&input.to_string()).unwrap();
    assert!(
        validated
            .ready(&["A"], &["A"], &["B", "C"], 4, 4)
            .is_empty()
    );
    assert_eq!(validated.ready(&["A"], &[], &["B", "C"], 4, 4), ["B", "C"]);
}

fn scoped(id: &str, reads: &[&str], writes: &[&str]) -> Value {
    let mut result = task(id);
    result["reads"] = json!(reads);
    result["writes"] = json!(writes);
    result
}

#[test]
fn selects_only_a_disjoint_batch_and_obeys_both_bounds() {
    let mut input = plan(vec![
        scoped("held", &["vendor"], &["src/API"]),
        scoped("reads_held", &["src/api/one"], &[]),
        scoped("writes_held", &[], &["vendor/one"]),
        scoped("parent_writer", &[], &["SRC"]),
        scoped("root_reader", &["."], &[]),
        scoped("free", &["vendor"], &["src/apis"]),
        scoped("peer_conflict", &[], &["src/apis/child"]),
        scoped("peer_reader", &["vendor"], &[]),
    ]);
    input["max_parallel"] = json!(3);
    let validated = ValidatedPlan::parse(&input.to_string()).unwrap();
    let eligible = [
        "held",
        "reads_held",
        "writes_held",
        "parent_writer",
        "root_reader",
        "free",
        "peer_conflict",
        "peer_reader",
    ];
    assert_eq!(
        validated.ready(&[], &["held"], &eligible, 9, 9),
        ["free", "peer_reader"]
    );
    assert_eq!(validated.ready(&[], &["held"], &eligible, 9, 1), ["free"]);
    assert_eq!(validated.ready(&[], &["held"], &eligible, 1, 9), ["free"]);
    assert!(validated.ready(&[], &["held"], &eligible, 0, 9).is_empty());
    assert!(validated.ready(&[], &["held"], &eligible, 9, 0).is_empty());
    assert!(
        validated
            .ready(&[], &["unknown"], &eligible, 9, 9)
            .is_empty()
    );
    assert_eq!(
        validated.ready(
            &["held"],
            &[],
            &["held", "root_reader", "free", "peer_reader"],
            9,
            9
        ),
        ["root_reader", "peer_reader"]
    );
    assert_eq!(
        validated.ready(&["held"], &[], &["reads_held", "free", "peer_reader"], 9, 9),
        ["reads_held", "free", "peer_reader"]
    );
    assert_eq!(
        validated.ready(
            &["held"],
            &[],
            &["reads_held", "root_reader", "free", "peer_reader"],
            9,
            9
        ),
        ["reads_held", "root_reader", "peer_reader"]
    );
}
