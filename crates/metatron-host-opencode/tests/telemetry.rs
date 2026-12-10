//! The telemetry sidecar's guarantees: versioning, append-only writes, explicit
//! faults and failure isolation.
//!
//! Every test builds a private `0700` directory under `TMPDIR` (the `tempfile`
//! crate is not a dependency) and writes real files; the reader is the same one
//! the analysis layer uses.

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

use metatron_core::lifecycle::AttemptId;
use metatron_host_opencode::telemetry::{
    ClockError, CostObservation, CostSource, Event, Fault, MAX_OBSERVATIONS, ObservationDraft,
    ObservedState, ProcessRef, Role, SCHEMA_VERSION, TelemetryReader, TelemetryWriter, TokenCounts,
    TokenSource, UnknownReason, UsageObservation, elapsed_ns,
};

struct Dir {
    path: PathBuf,
}

impl Dir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        for _ in 0..8 {
            let attempt = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "metatron-telemetry-{}-{label}-{attempt}",
                std::process::id()
            ));
            if let Err(error) = fs::DirBuilder::new().create(&path) {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    continue;
                }
                panic!("could not create {}: {error}", path.display());
            }
            return Self { path };
        }
        panic!("could not create a private telemetry directory under TMPDIR");
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn attempt(task: &str, number: u8) -> AttemptId {
    AttemptId {
        run_id: "run".to_owned(),
        task: task.to_owned(),
        number,
    }
}

fn usage_unknown() -> UsageObservation {
    UsageObservation::unknown(UnknownReason::ConductorNotHosted)
}

fn draft(event: Event) -> ObservationDraft {
    ObservationDraft::new("run", Role::Conductor, event)
}

fn session_event(session: &str) -> Event {
    Event::SpawnRequested {
        session: session.to_owned(),
    }
}

#[test]
fn a_written_observation_is_stamped_and_round_trips() {
    let dir = Dir::new("round-trip");
    let mut writer = TelemetryWriter::open(dir.path()).expect("open");
    writer.record(
        draft(Event::ConductorUsage {
            usage: usage_unknown(),
        })
        .with_attempt(attempt("build", 1)),
    );
    writer.record(draft(Event::DispatchWaveStarted { admitted: 2 }));
    assert_eq!(writer.health().observations_written, 2);
    assert!(writer.health().degraded.is_none());

    let report = TelemetryReader::read(writer.path()).expect("read");
    assert!(report.is_clean(), "{:?}", report.faults);
    assert_eq!(report.observations.len(), 2);

    let first = &report.observations[0];
    assert_eq!(first.schema_version, SCHEMA_VERSION);
    assert_eq!(first.sequence, 1);
    assert_eq!(
        first.observation_id,
        format!("{}:0000000000000001", first.process.instance)
    );
    assert!(first.observed_at_utc.ends_with('Z'));
    assert_eq!(first.run_id, "run");
    assert_eq!(first.attempt_id.as_ref(), Some(&attempt("build", 1)));
    assert_eq!(first.role, Role::Conductor);
    assert_eq!(
        first.model, None,
        "an unresolved model is unknown, not a default"
    );
    assert_eq!(first.provider, None);

    let second = &report.observations[1];
    assert_eq!(second.sequence, 2);
    assert!(second.monotonic_ns >= first.monotonic_ns);
    assert_eq!(
        elapsed_ns(first, second).expect("same instance"),
        second.monotonic_ns - first.monotonic_ns
    );
}

#[test]
fn a_torn_tail_is_reported_and_never_deleted() {
    let dir = Dir::new("torn");
    let path = dir.path().join("telemetry.jsonl");
    let mut writer = TelemetryWriter::open_file(&path).expect("open");
    writer.record(draft(session_event("ses_one")));
    drop(writer);

    let before = fs::read(&path).expect("read bytes");
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .expect("append");
    file.write_all(br#"{"schema_version":"metatron.telemetry/1""#)
        .expect("write a half line");
    drop(file);
    let broken = fs::read(&path).expect("read bytes");
    assert!(broken.len() > before.len());

    let report = TelemetryReader::read(&path).expect("read");
    assert_eq!(report.observations.len(), 1, "the complete line survives");
    assert_eq!(report.faults, vec![Fault::TornTail { line: 2 }]);

    // Reopening does not delete the half line; it only adds the missing
    // boundary so the next observation is not glued to it.
    let mut writer = TelemetryWriter::open_file(&path).expect("reopen");
    assert!(writer.health().degraded.is_some());
    writer.record(draft(session_event("ses_two")));
    drop(writer);
    let report = TelemetryReader::read(&path).expect("read");
    assert_eq!(report.observations.len(), 2);
    assert!(matches!(
        report.faults[0],
        Fault::MalformedLine { line: 2, .. }
    ));
}

#[test]
fn a_duplicate_observation_is_reported_not_merged() {
    let dir = Dir::new("duplicate");
    let path = dir.path().join("telemetry.jsonl");
    let mut writer = TelemetryWriter::open_file(&path).expect("open");
    writer.record(draft(session_event("ses_one")));
    drop(writer);
    let line = fs::read(&path).expect("read");
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .expect("append");
    file.write_all(&line).expect("duplicate line");
    drop(file);

    let report = TelemetryReader::read(&path).expect("read");
    assert_eq!(report.observations.len(), 1);
    assert!(
        report
            .faults
            .iter()
            .any(|fault| matches!(fault, Fault::DuplicateObservation { line: 2, .. })),
        "{:?}",
        report.faults
    );
}

#[test]
fn a_missing_line_is_a_sequence_gap() {
    let dir = Dir::new("gap");
    let path = dir.path().join("telemetry.jsonl");
    let mut writer = TelemetryWriter::open_file(&path).expect("open");
    writer.record(draft(session_event("ses_one")));
    writer.record(draft(session_event("ses_two")));
    drop(writer);

    let content = fs::read_to_string(&path).expect("read");
    let mut lines: Vec<&str> = content.lines().collect();
    assert_eq!(lines.len(), 2);
    lines.remove(0);
    fs::write(&path, format!("{}\n", lines[0])).expect("rewrite");

    let report = TelemetryReader::read(&path).expect("read");
    assert_eq!(report.observations.len(), 1);
    assert!(
        report.faults.iter().any(|fault| matches!(
            fault,
            Fault::SequenceGap {
                expected: 1,
                found: 2,
                ..
            }
        )),
        "{:?}",
        report.faults
    );
}

#[test]
fn a_malformed_line_is_reported() {
    let dir = Dir::new("malformed");
    let path = dir.path().join("telemetry.jsonl");
    fs::write(&path, "not json\n").expect("write");

    let report = TelemetryReader::read(&path).expect("read");
    assert!(report.observations.is_empty());
    assert!(matches!(
        report.faults[0],
        Fault::MalformedLine { line: 1, .. }
    ));
}

#[test]
fn an_unsupported_schema_version_is_refused() {
    let dir = Dir::new("version");
    let path = dir.path().join("telemetry.jsonl");
    let mut writer = TelemetryWriter::open_file(&path).expect("open");
    writer.record(draft(session_event("ses_one")));
    drop(writer);
    let line = fs::read_to_string(&path).expect("read");
    let altered = line.replace(SCHEMA_VERSION, "metatron.telemetry/2");
    fs::write(&path, altered).expect("rewrite");

    let report = TelemetryReader::read(&path).expect("read");
    assert!(
        report.observations.is_empty(),
        "a future schema is never guessed at"
    );
    assert!(matches!(
        report.faults[0],
        Fault::UnsupportedSchemaVersion { line: 1, .. }
    ));
}

#[test]
fn an_attempt_from_another_run_is_refused() {
    let dir = Dir::new("cross-run");
    let path = dir.path().join("telemetry.jsonl");
    let mut writer = TelemetryWriter::open_file(&path).expect("open");
    writer.record(draft(session_event("ses_one")).with_attempt(attempt("build", 1)));
    drop(writer);

    let line = fs::read_to_string(&path).expect("read");
    let altered = line.replacen(
        "\"run_id\":\"run\",\"task\"",
        "\"run_id\":\"other\",\"task\"",
        1,
    );
    fs::write(&path, altered).expect("rewrite");
    let report = TelemetryReader::read(&path).expect("read");
    assert!(
        report.faults.iter().any(|fault| matches!(
            fault,
            Fault::InconsistentObservation {
                detail: "the attempt belongs to a different run",
                ..
            }
        )),
        "{:?}",
        report.faults
    );
}

#[test]
fn an_inconsistent_usage_block_is_refused() {
    let dir = Dir::new("usage");
    let path = dir.path().join("telemetry.jsonl");
    let mut writer = TelemetryWriter::open_file(&path).expect("open");
    writer.record(draft(Event::ConductorUsage {
        usage: usage_unknown(),
    }));
    drop(writer);

    let line = fs::read_to_string(&path).expect("read");
    let altered = line.replace(
        "\"token_source\":\"unknown\"",
        "\"token_source\":\"host_reported\"",
    );
    fs::write(&path, altered).expect("rewrite");
    let report = TelemetryReader::read(&path).expect("read");
    assert!(matches!(
        report.faults[0],
        Fault::InconsistentObservation { line: 1, .. }
    ));
}

#[test]
fn monotonic_readings_from_different_instances_are_never_subtracted() {
    let first_dir = Dir::new("clock-a");
    let second_dir = Dir::new("clock-b");
    let mut first = TelemetryWriter::open(first_dir.path()).expect("open a");
    let mut second = TelemetryWriter::open(second_dir.path()).expect("open b");
    first.record(draft(session_event("ses_one")));
    second.record(draft(session_event("ses_one")));
    let a = TelemetryReader::read(first.path()).expect("read a");
    let b = TelemetryReader::read(second.path()).expect("read b");

    assert_ne!(
        a.observations[0].process.instance,
        b.observations[0].process.instance
    );
    assert_eq!(
        elapsed_ns(&a.observations[0], &b.observations[0]),
        Err(ClockError::CrossProcess)
    );
}

#[test]
fn a_control_character_is_refused_before_anything_is_written() {
    let dir = Dir::new("identifier");
    let mut writer = TelemetryWriter::open(dir.path()).expect("open");
    writer.record(draft(Event::SpawnRequested {
        session: "ses_one\nses_two".to_owned(),
    }));
    let health = writer.health();
    assert_eq!(health.observations_written, 0);
    assert_eq!(health.failed_writes, 1);
    assert!(health.degraded.is_some());

    let report = TelemetryReader::read(writer.path()).expect("read");
    assert!(report.observations.is_empty());
    assert!(report.faults.is_empty());
}

#[test]
fn a_full_run_stops_at_the_observation_limit() {
    let dir = Dir::new("limit");
    let mut writer = TelemetryWriter::open(dir.path()).expect("open");
    let small = Event::ConductorUsage {
        usage: usage_unknown(),
    };
    for _ in 0..MAX_OBSERVATIONS {
        writer.record(draft(small.clone()));
    }
    assert!(writer.health().stopped);
    let lines = fs::read_to_string(writer.path())
        .expect("read")
        .lines()
        .count() as u64;
    assert_eq!(lines, MAX_OBSERVATIONS + 1, "the cap is announced once");

    writer.record(draft(small));
    let after = fs::read_to_string(writer.path())
        .expect("read")
        .lines()
        .count() as u64;
    assert_eq!(after, lines, "a stopped writer writes nothing more");

    let report = TelemetryReader::read(writer.path()).expect("read");
    assert!(report.is_clean());
    assert_eq!(
        report
            .observations
            .last()
            .map(|observation| observation.event.kind()),
        Some("telemetry_limit_reached")
    );
}

#[test]
fn a_file_over_the_read_limit_is_refused_instead_of_loaded() {
    let dir = Dir::new("huge");
    let path = dir.path().join("telemetry.jsonl");
    let file = fs::File::create(&path).expect("create");
    file.set_len(64 * 1024 * 1024 + 1).expect("sparse file");
    drop(file);

    let report = TelemetryReader::read(&path).expect("read");
    assert!(report.observations.is_empty());
    assert!(matches!(report.faults[0], Fault::FileTooLarge { .. }));
}

#[test]
fn the_schema_cannot_carry_prompts_source_code_or_secrets() {
    let dir = Dir::new("schema");
    let mut writer = TelemetryWriter::open(dir.path()).expect("open");
    writer.record(
        draft(Event::WorkerUsage {
            usage: UsageObservation::host_reported(
                TokenCounts {
                    input: 10,
                    output: 4,
                    ..TokenCounts::default()
                },
                CostObservation {
                    source: CostSource::OperatorReported,
                    currency: Some("USD".to_owned()),
                    micros: Some(120),
                },
            ),
        })
        .with_model("opencode-go", "deepseek-v4.1-flash"),
    );
    let line = fs::read_to_string(writer.path()).expect("read");
    let value: serde_json::Value = serde_json::from_str(line.trim()).expect("json");

    let mut keys = Vec::new();
    collect_keys(&value, &mut keys);
    for forbidden in [
        "prompt",
        "content",
        "code",
        "api_key",
        "apikey",
        "password",
        "secret",
        "headers",
        "authorization",
        "diff",
        "output_text",
    ] {
        assert!(
            !keys.iter().any(|key| key == forbidden),
            "{forbidden:?} has no place in the schema: {keys:?}"
        );
    }
    assert_eq!(value["role"], "conductor");
    assert_eq!(value["model"], "deepseek-v4.1-flash");
    assert_eq!(value["provider"], "opencode-go");

    let usage = &value["event"]["usage"];
    assert_eq!(usage["token_source"], "host_reported");
    assert_eq!(usage["tokens"]["input"], 10);
    assert_eq!(usage["cost"]["source"], "operator_reported");
    assert_eq!(usage["cost"]["micros"], 120);
    assert_eq!(usage["unknown"], serde_json::Value::Null);
}

#[test]
fn an_unknown_usage_is_never_a_zero() {
    let dir = Dir::new("unknown");
    let mut writer = TelemetryWriter::open(dir.path()).expect("open");
    writer.record(draft(Event::ConductorUsage {
        usage: usage_unknown(),
    }));
    writer.record(draft(Event::WorkerUsage {
        usage: UsageObservation::host_reported(TokenCounts::default(), CostObservation::unknown()),
    }));
    let report = TelemetryReader::read(writer.path()).expect("read");
    assert!(report.is_clean());

    let Event::ConductorUsage { usage } = &report.observations[0].event else {
        panic!("expected conductor usage");
    };
    assert_eq!(usage.tokens, None, "no number is invented");
    assert_eq!(usage.token_source, TokenSource::Unknown);
    assert_eq!(usage.unknown, Some(UnknownReason::ConductorNotHosted));

    let Event::WorkerUsage { usage } = &report.observations[1].event else {
        panic!("expected worker usage");
    };
    assert_eq!(
        usage.tokens,
        Some(TokenCounts::default()),
        "a real zero stays a zero"
    );
    assert_eq!(usage.token_source, TokenSource::HostReported);
    assert_eq!(usage.cost.source, CostSource::Unknown);
}

#[test]
fn observations_keep_the_shape_the_reader_expects() {
    let process = ProcessRef {
        instance: "p-00000000000000000000000000000000".to_owned(),
        started_at_utc: "2026-01-01T00:00:00.000000Z".to_owned(),
    };
    let observation = metatron_host_opencode::telemetry::Observation {
        schema_version: SCHEMA_VERSION.to_owned(),
        observation_id: format!("{}:{:016}", process.instance, 1),
        sequence: 1,
        process,
        observed_at_utc: "2026-01-01T00:00:00.000000Z".to_owned(),
        monotonic_ns: 0,
        run_id: "run".to_owned(),
        attempt_id: None,
        role: Role::Conductor,
        model: None,
        provider: None,
        event: Event::SessionObserved {
            state: ObservedState::Live,
        },
    };
    let value = serde_json::to_value(&observation).expect("serialize");
    assert_eq!(value["event"]["kind"], "session_observed");
    assert_eq!(value["event"]["state"], "live");
}

fn collect_keys(value: &serde_json::Value, keys: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, inner) in map {
                keys.push(key.clone());
                collect_keys(inner, keys);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_keys(item, keys);
            }
        }
        _ => {}
    }
}
