//! Measurement reports over real sidecar files.
//!
//! Each test writes a private `0700` directory under `TMPDIR` (the `tempfile`
//! crate is not a dependency) and measures the file the writer produced. No
//! test estimates a value the sidecar does not record.

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

use metatron_core::lifecycle::AttemptId;
use metatron_host_opencode::{
    measure::{MEASURE_VERSION, Measurement, Status, measure_file},
    telemetry::{
        CostObservation, CostSource, Event, ExitState, ObservationDraft, ObservedState,
        PassOutcome, Role, TelemetryWriter, TokenCounts, UnknownReason, UsageObservation,
    },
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
                "metatron-measure-{}-{label}-{attempt}",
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
        panic!("could not create a private measurement directory under TMPDIR");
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

fn draft(event: Event) -> ObservationDraft {
    ObservationDraft::new("run", Role::Conductor, event)
}

fn with_attempt(event: Event, task: &str) -> ObservationDraft {
    draft(event).with_attempt(attempt(task, 1))
}

fn measure(path: &Path) -> Measurement {
    measure_file(path).expect("measure")
}

fn session(name: &str) -> Event {
    Event::SpawnRequested {
        session: name.to_owned(),
    }
}

#[test]
fn reported_conductor_tokens_count_even_without_price_or_workers() {
    let dir = Dir::new("conductor");
    let mut writer = TelemetryWriter::open(dir.path()).unwrap();
    writer.record(draft(Event::ConductorUsage {
        usage: UsageObservation::host_reported(
            TokenCounts {
                input: 9,
                output: 3,
                reasoning: 0,
                cache_read: 0,
                cache_write: 0,
            },
            CostObservation::unknown(),
        ),
    }));
    let usage = measure(writer.path()).measurements.unwrap().usage;
    let tokens = usage.tokens.expect("standalone conductor report");
    assert_eq!((tokens.input, tokens.output), (9, 3));
    assert_eq!(tokens.contributing_conductor_waves, 1);
    assert_eq!(tokens.contributing_worker_attempts, 0);
}

#[test]
fn a_clean_trace_reports_measured_counts_durations_costs_and_coverage() {
    let dir = Dir::new("clean");
    let mut writer = TelemetryWriter::open(dir.path()).expect("open");
    writer.record(draft(Event::DispatchWaveStarted { admitted: 1 }));
    writer.record(with_attempt(
        Event::SpawnRequested {
            session: "ses_a".to_owned(),
        },
        "build",
    ));
    writer.record(with_attempt(
        Event::SpawnConfirmed {
            session: "ses_a".to_owned(),
            elapsed_ns: 1_500,
        },
        "build",
    ));
    writer.record(with_attempt(
        Event::PromptRequested {
            session: "ses_a".to_owned(),
        },
        "build",
    ));
    writer.record(with_attempt(
        Event::PromptAccepted {
            session: "ses_a".to_owned(),
            elapsed_ns: 2_500,
        },
        "build",
    ));
    writer.record(with_attempt(
        Event::WorkerUsage {
            usage: UsageObservation::host_reported(
                TokenCounts {
                    input: 10,
                    output: 4,
                    reasoning: 2,
                    cache_read: 1,
                    cache_write: 3,
                },
                CostObservation {
                    source: CostSource::Actual,
                    currency: Some("USD".to_owned()),
                    micros: Some(120),
                },
            ),
        },
        "build",
    ));
    writer.record(with_attempt(
        Event::WorkerExit {
            exit: ExitState::Completed,
        },
        "build",
    ));
    writer.record(with_attempt(
        Event::SessionObserved {
            state: ObservedState::Terminal,
        },
        "build",
    ));
    writer.record(draft(Event::ConductorUsage {
        usage: UsageObservation::unknown(UnknownReason::ConductorNotHosted),
    }));
    writer.record(draft(Event::DispatchWaveFinished {
        outcome: PassOutcome::Ok,
        reserved: Some(1),
        held: Some(0),
    }));
    let path = writer.path().to_path_buf();
    drop(writer);

    let measured = measure(&path);
    assert_eq!(measured.schema, MEASURE_VERSION);
    assert_eq!(measured.status, Status::Clean);
    assert_eq!(measured.input.observations, 10);
    assert_eq!(measured.input.fault_count, 0);
    assert!(measured.faults.is_empty());

    let report = measured.measurements.as_ref().expect("clean measurements");
    assert_eq!(report.scope, "recorded_observations");
    assert_eq!(report.runs, 1);
    assert_eq!(report.process_instances, 1);
    assert_eq!(report.attempts, 1);
    assert_eq!(report.counts.roles["conductor"], 10);
    assert_eq!(report.counts.roles["worker"], 0);
    assert_eq!(report.counts.attempt_scoped, 7);
    assert_eq!(report.counts.run_scoped, 3);
    assert_eq!(report.counts.events["spawn_confirmed"], 1);
    assert_eq!(report.counts.events["dispatch_wave_started"], 1);
    assert_eq!(report.counts.events["prompt_ambiguous"], 0);
    assert_eq!(report.counts.worker_exits["completed"], 1);
    assert_eq!(report.counts.session_observed["terminal"], 1);

    let spawn = report.durations_ns.spawn_confirmed;
    assert_eq!(spawn.observations, 1);
    assert_eq!(spawn.total_ns, Some(1_500));
    assert_eq!(spawn.min_ns, Some(1_500));
    assert_eq!(spawn.max_ns, Some(1_500));
    assert_eq!(report.durations_ns.prompt_accepted.total_ns, Some(2_500));
    assert_eq!(report.durations_ns.spawn_ambiguous.observations, 0);
    assert_eq!(report.durations_ns.spawn_ambiguous.total_ns, None);

    let tokens = report.usage.tokens.as_ref().expect("host-reported tokens");
    assert_eq!(tokens.contributing_worker_attempts, 1);
    assert_eq!(tokens.contributing_conductor_waves, 0);
    assert_eq!(
        (
            tokens.input,
            tokens.output,
            tokens.reasoning,
            tokens.cache_read,
            tokens.cache_write
        ),
        (10, 4, 2, 1, 3)
    );
    assert!(!report.usage.tokens_overflowed);
    assert_eq!(report.usage.cost.len(), 1);
    let cost = &report.usage.cost[0];
    assert_eq!(cost.source, "actual");
    assert_eq!(cost.currency, "USD");
    assert_eq!(cost.micros, Some(120));
    assert_eq!(cost.observations, 1);
    assert_eq!(report.usage.unknown_cost_observations, 1);
    assert_eq!(report.usage.unknown_reasons["conductor_not_hosted"], 1);
    assert_eq!(report.usage.conductor.unknown, 1);
    assert_eq!(report.usage.excluded_attempts_multiple_usage, 0);

    assert_eq!(report.coverage.attempts_with_worker_usage, 1);
    assert_eq!(report.coverage.attempts_without_worker_usage, 0);
    assert_eq!(report.coverage.attempts_with_worker_exit, 1);
    assert_eq!(report.coverage.attempts_without_worker_exit, 0);
    assert_eq!(report.processes.len(), 1);
    assert_eq!(report.processes[0].observations, 10);
    assert!(
        report.processes[0]
            .observed_span_ns
            .is_some_and(|span| span > 0),
        "one process's own span is measurable"
    );
    assert!(!report.flags.truncated);
    assert!(!report.flags.resumed);

    // The report never echoes a session, task or run identifier.
    let serialized = serde_json::to_string(&measured).expect("serialize");
    assert!(!serialized.contains("ses_a"));
    assert!(!serialized.contains("build"));
    assert!(!serialized.contains("\"run\""));
}

#[test]
fn a_duplicate_observation_refuses_every_metric() {
    let dir = Dir::new("duplicate");
    let path = dir.path().join("telemetry.jsonl");
    let mut writer = TelemetryWriter::open_file(&path).expect("open");
    writer.record(draft(session("ses_a")));
    drop(writer);
    let line = fs::read(&path).expect("read");
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .expect("append");
    file.write_all(&line).expect("duplicate line");
    drop(file);

    let measured = measure(&path);
    assert_eq!(measured.status, Status::Refused);
    assert!(
        measured.measurements.is_none(),
        "a fault must leave every total absent, not approximated"
    );
    assert_eq!(measured.input.observations, 1);
    assert_eq!(measured.input.fault_count, 1);
    assert_eq!(measured.faults.len(), 1);
    assert_eq!(measured.faults[0].kind, "duplicate_observation");
    assert_eq!(measured.faults[0].line, Some(2));
}

#[test]
fn a_sequence_gap_refuses_the_measurement() {
    let dir = Dir::new("gap");
    let path = dir.path().join("telemetry.jsonl");
    let mut writer = TelemetryWriter::open_file(&path).expect("open");
    writer.record(draft(session("ses_one")));
    writer.record(draft(session("ses_two")));
    drop(writer);

    let content = fs::read_to_string(&path).expect("read");
    let kept = content.lines().nth(1).expect("second line");
    fs::write(&path, format!("{kept}\n")).expect("rewrite");

    let measured = measure(&path);
    assert_eq!(measured.status, Status::Refused);
    assert!(measured.measurements.is_none());
    let fault = &measured.faults[0];
    assert_eq!(fault.kind, "sequence_gap");
    assert_eq!(fault.expected, Some(1));
    assert_eq!(fault.found, Some(2));
    assert!(
        fault
            .instance
            .as_deref()
            .is_some_and(|id| id.starts_with("p-"))
    );
}

#[test]
fn a_torn_tail_refuses_the_measurement() {
    let dir = Dir::new("torn");
    let path = dir.path().join("telemetry.jsonl");
    let mut writer = TelemetryWriter::open_file(&path).expect("open");
    writer.record(draft(session("ses_one")));
    drop(writer);
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .expect("append");
    file.write_all(br#"{"schema_version":"metatron.telemetry/1""#)
        .expect("half line");
    drop(file);

    let measured = measure(&path);
    assert_eq!(measured.status, Status::Refused);
    assert!(measured.measurements.is_none());
    assert_eq!(measured.faults[0].kind, "torn_tail");
}

#[test]
fn multiple_processes_keep_their_durations_separate() {
    let dir = Dir::new("instances");
    let path = dir.path().join("telemetry.jsonl");
    let mut first = TelemetryWriter::open_file(&path).expect("open first");
    first.record(with_attempt(
        Event::SpawnConfirmed {
            session: "ses_a".to_owned(),
            elapsed_ns: 1_000,
        },
        "build",
    ));
    first.record(with_attempt(
        Event::PromptAccepted {
            session: "ses_a".to_owned(),
            elapsed_ns: 2_000,
        },
        "build",
    ));
    drop(first);
    let mut second = TelemetryWriter::open_file(&path).expect("open second");
    second.record(with_attempt(
        Event::SpawnConfirmed {
            session: "ses_a".to_owned(),
            elapsed_ns: 3_000,
        },
        "build",
    ));
    drop(second);

    let measured = measure(&path);
    let report = measured.measurements.expect("clean measurements");
    assert_eq!(report.process_instances, 2);
    assert_eq!(report.processes.len(), 2);
    assert_eq!(
        report.durations_ns.spawn_confirmed.observations, 2,
        "two recorded calls stay two observations"
    );
    assert_eq!(
        report.durations_ns.spawn_confirmed.total_ns,
        Some(4_000),
        "summing the recorded call durations is valid"
    );
    assert_eq!(report.durations_ns.spawn_confirmed.min_ns, Some(1_000));
    assert_eq!(report.durations_ns.spawn_confirmed.max_ns, Some(3_000));
    // Each instance's span comes from its own monotonic readings only; the
    // single-observation instance proves no cross-instance subtraction.
    let multi = report
        .processes
        .iter()
        .find(|process| process.observations == 2)
        .expect("the first instance");
    assert!(multi.observed_span_ns.is_some());
    let single = report
        .processes
        .iter()
        .find(|process| process.observations == 1)
        .expect("the second instance");
    assert_eq!(single.observed_span_ns, None);
    assert!(report.flags.resumed);
    assert_eq!(report.coverage.runs_with_multiple_instances, 1);
}

#[test]
fn several_usage_reports_for_one_attempt_are_excluded_not_summed() {
    let dir = Dir::new("multi-usage");
    let mut writer = TelemetryWriter::open(dir.path()).expect("open");
    for input in [10u64, 20] {
        writer.record(with_attempt(
            Event::WorkerUsage {
                usage: UsageObservation::host_reported(
                    TokenCounts {
                        input,
                        ..TokenCounts::default()
                    },
                    CostObservation::unknown(),
                ),
            },
            "repeated",
        ));
    }
    writer.record(with_attempt(
        Event::WorkerUsage {
            usage: UsageObservation::host_reported(
                TokenCounts {
                    input: 5,
                    ..TokenCounts::default()
                },
                CostObservation::unknown(),
            ),
        },
        "single",
    ));
    let path = writer.path().to_path_buf();
    drop(writer);

    let report = measure(&path).measurements.expect("clean");
    let tokens = report.usage.tokens.expect("one attempt contributed");
    assert_eq!(
        tokens.input, 5,
        "the repeated attempt is excluded, never added twice"
    );
    assert_eq!(tokens.contributing_worker_attempts, 1);
    assert_eq!(report.usage.excluded_attempts_multiple_usage, 1);
    assert_eq!(report.usage.worker.host_reported, 3);
    assert_eq!(report.usage.unknown_cost_observations, 3);
    assert!(report.usage.cost.is_empty());
    assert!(!report.usage.tokens_overflowed);
}

#[test]
fn unknown_usage_is_reported_as_unknown_not_as_zero() {
    let dir = Dir::new("unknown");
    let mut writer = TelemetryWriter::open(dir.path()).expect("open");
    writer.record(draft(Event::ConductorUsage {
        usage: UsageObservation::unknown(UnknownReason::ConductorNotHosted),
    }));
    let path = writer.path().to_path_buf();
    drop(writer);

    let report = measure(&path).measurements.expect("clean");
    assert_eq!(
        report.usage.tokens, None,
        "no host-reported token exists, so there is no zero to report"
    );
    assert_eq!(report.usage.unknown_reasons["conductor_not_hosted"], 1);
    assert_eq!(report.usage.conductor.unknown, 1);
    assert_eq!(report.usage.conductor.host_reported, 0);
    assert_eq!(report.usage.unknown_cost_observations, 1);
    assert!(report.usage.cost.is_empty());
}

#[test]
fn an_empty_file_measures_no_observations_and_no_totals() {
    let dir = Dir::new("empty");
    let path = dir.path().join("telemetry.jsonl");
    fs::write(&path, "").expect("empty file");

    let measured = measure(&path);
    assert_eq!(measured.status, Status::Clean);
    assert_eq!(measured.input.observations, 0);
    let report = measured.measurements.expect("clean measurements");
    assert_eq!(report.runs, 0);
    assert_eq!(report.attempts, 0);
    assert_eq!(report.counts.events["spawn_confirmed"], 0);
    assert_eq!(report.durations_ns.prompt_accepted.observations, 0);
    assert_eq!(report.durations_ns.prompt_accepted.total_ns, None);
    assert_eq!(report.usage.tokens, None);
    assert!(report.usage.cost.is_empty());
    assert!(report.processes.is_empty());
}

#[test]
fn costs_are_grouped_by_source_and_currency_never_mixed() {
    let dir = Dir::new("cost");
    let mut writer = TelemetryWriter::open(dir.path()).expect("open");
    for (task, currency, micros) in [("a", "EUR", 5u64), ("b", "EUR", 7), ("c", "USD", 3)] {
        writer.record(
            ObservationDraft::new(
                "run",
                Role::Worker,
                Event::WorkerUsage {
                    usage: UsageObservation::host_reported(
                        TokenCounts::default(),
                        CostObservation {
                            source: CostSource::OperatorReported,
                            currency: Some(currency.to_owned()),
                            micros: Some(micros),
                        },
                    ),
                },
            )
            .with_attempt(attempt(task, 1)),
        );
    }
    let path = writer.path().to_path_buf();
    drop(writer);

    let report = measure(&path).measurements.expect("clean");
    assert_eq!(report.usage.cost_groups_total, 2);
    assert!(!report.usage.cost_truncated);
    assert_eq!(report.usage.cost.len(), 2);
    assert_eq!(report.usage.cost[0].currency, "EUR");
    assert_eq!(report.usage.cost[0].micros, Some(12));
    assert_eq!(report.usage.cost[0].observations, 2);
    assert_eq!(report.usage.cost[1].currency, "USD");
    assert_eq!(report.usage.cost[1].micros, Some(3));
}

#[test]
fn an_announced_cap_is_reported_without_hiding_the_recorded_totals() {
    let dir = Dir::new("cap");
    let mut writer = TelemetryWriter::open(dir.path()).expect("open");
    writer.record(with_attempt(
        Event::SpawnConfirmed {
            session: "ses_a".to_owned(),
            elapsed_ns: 700,
        },
        "build",
    ));
    writer.record(draft(Event::TelemetryLimitReached { written: 2 }));
    let path = writer.path().to_path_buf();
    drop(writer);

    let report = measure(&path).measurements.expect("clean");
    assert!(report.flags.truncated);
    assert_eq!(report.counts.events["telemetry_limit_reached"], 1);
    assert_eq!(report.durations_ns.spawn_confirmed.total_ns, Some(700));
    assert_eq!(report.scope, "recorded_observations");
}

#[test]
fn a_directory_is_refused_before_reading() {
    let dir = Dir::new("directory");
    let error = measure_file(dir.path()).expect_err("a directory is not a sidecar");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
}

#[cfg(unix)]
#[test]
fn a_symlink_is_not_followed() {
    let dir = Dir::new("symlink");
    let target = dir.path().join("real.jsonl");
    let mut writer = TelemetryWriter::open_file(&target).expect("open");
    writer.record(draft(session("ses_a")));
    drop(writer);
    let link = dir.path().join("link.jsonl");
    std::os::unix::fs::symlink(&target, &link).expect("symlink");

    let error = measure_file(&link).expect_err("a symlink is not a regular file");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
}
