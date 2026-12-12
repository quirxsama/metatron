//! Offline measurement of a `metatron.telemetry/1` sidecar.
//!
//! The sidecar is the authority for raw observation, the checkpoint journal for
//! state (`docs/design/telemetry.md`). This module reads one sidecar and reports
//! only what the recorded lines prove. It never reads a ledger, a host, a clock
//! or the network, and it grants nothing: no dispatch, approval, reservation,
//! capacity or review decision may depend on this report.
//!
//! # Data contract
//!
//! `metatron.measure/1`. One report per file:
//!
//! | Field | Meaning |
//! |---|---|
//! | `schema` | Always `metatron.measure/1`. |
//! | `input` | `bytes` at measurement time, valid `observations`, total `fault_count`. |
//! | `status` | `clean` or `refused`. |
//! | `faults` | First [`MAX_LISTED_FAULTS`] faults, kind and line only. |
//! | `measurements` | Present only when `status` is `clean`; `null` otherwise. |
//!
//! A clean file yields:
//!
//! * `scope` — always `recorded_observations`. Every count, duration and cost is
//!   over the lines present, never a claim about the whole run.
//! * `runs`, `process_instances`, `attempts` — distinct counts.
//! * `counts` — roles, attempt- and run-scoped observations, event kinds, worker
//!   exits and observed session states. A zero is a measured zero.
//! * `durations_ns` — only the conductor-measured `elapsed_ns` of
//!   `spawn_confirmed`, `spawn_ambiguous`, `prompt_accepted` and
//!   `prompt_ambiguous`: observation count, sum, minimum and maximum. These are
//!   per-call durations one process measured, so adding them is valid; no value
//!   is derived by subtracting two processes' monotonic clocks.
//! * `processes` — per-instance observation count, first and last monotonic
//!   reading and the span between them. At most [`MAX_LISTED_PROCESSES`] are
//!   listed; `process_instances` carries the true count. Spans are never summed
//!   across instances.
//! * `usage` — observation counts, unknown reasons, host-reported token sums,
//!   cost sums grouped by source and currency, and exclusion counts.
//! * `coverage` — which attempts have a worker usage observation and which have
//!   a worker exit, plus unattributed observations and resumed runs.
//! * `flags` — `truncated` when the writer announced its observation cap;
//!   `resumed` when one run appears under more than one process instance.
//!
//! # Accounting that refuses to fake a total
//!
//! * **Faults refuse the measurement.** Any fault makes `measurements` `null`,
//!   as the reader's contract requires: a duplicate line, a sequence gap, a torn
//!   tail or a single malformed line must not be averaged away.
//! * **Unknown is never zero.** A missing token block or a cost without an
//!   amount contributes nothing and is counted as unknown. A token or cost total
//!   is `null` when no observation contributed, not `0`.
//! * **One attempt, one usage.** A worker usage observation counts only when its
//!   attempt has exactly one such observation. An attempt with several is
//!   excluded and counted in `excluded_attempts_multiple_usage`, so a repeated
//!   report cannot double a token or cost sum. An unattributed worker usage is
//!   counted, never assigned to an attempt.
//! * **Currencies are never mixed.** Cost sums are grouped by source and
//!   currency. At most [`MAX_LISTED_COST_GROUPS`] groups are listed and
//!   `cost_groups_total`/`cost_truncated` say so.
//! * **Overflow is explicit.** A sum that does not fit `u64` is `null` with an
//!   `overflowed` flag, never a saturated number.
//! * **No raw content.** The report carries no prompts, source, diffs, parser
//!   messages, reported timestamps or free text from the file. Faults name a
//!   kind, a line and (only for the schema-validated ids) an instance or
//!   observation id. A currency label is echoed only when it is a short ASCII
//!   alphanumeric token; anything else is grouped as `unrecognized`.
//!
//! # Limits
//!
//! * Input is one regular file, at most the reader's 64 MiB read bound. A
//!   symlink, directory, FIFO or device is refused instead of followed.
//! * The file is one observation source. A run whose sidecar was split or lost
//!   is a partial trace: faults refuse it, and a clean but cap-announced file is
//!   reported as `truncated`. Neither case claims a complete run.
//! * No derived metric is computed: no percentiles, rates, token-per-outcome,
//!   cost per attempt or wall time. Verification and review facts live in the
//!   ledger and are not joined here.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
};

use metatron_core::lifecycle::AttemptId;
use serde::Serialize;

use crate::telemetry::{
    CostSource, Event, ExitState, Fault, ObservedState, Role, TelemetryReader, TelemetryReport,
    UnknownReason, UsageObservation,
};

/// The report schema this build writes.
pub const MEASURE_VERSION: &str = "metatron.measure/1";

/// A refused or degraded file lists at most this many faults.
pub const MAX_LISTED_FAULTS: usize = 64;

/// At most this many process instances are listed with their spans.
pub const MAX_LISTED_PROCESSES: usize = 16;

/// At most this many `(source, currency)` cost groups are listed.
pub const MAX_LISTED_COST_GROUPS: usize = 16;

const EVENT_KINDS: [&str; 15] = [
    "dispatch_wave_started",
    "dispatch_wave_finished",
    "spawn_requested",
    "spawn_confirmed",
    "spawn_ambiguous",
    "prompt_requested",
    "prompt_accepted",
    "prompt_ambiguous",
    "session_observed",
    "worker_usage",
    "conductor_usage",
    "worker_exit",
    "retry_requested",
    "reconcile_finished",
    "telemetry_limit_reached",
];

const ROLES: [&str; 2] = ["conductor", "worker"];
const EXITS: [&str; 3] = ["completed", "failed", "stopped"];
const STATES: [&str; 4] = ["live", "idle", "terminal", "undecidable"];
const UNKNOWN_REASONS: [&str; 4] = [
    "conductor_not_hosted",
    "host_omitted",
    "not_observed",
    "unrecorded",
];

/// Whether the file could be measured as a whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// No fault: `measurements` is present.
    Clean,
    /// At least one fault: `measurements` is absent by contract.
    Refused,
}

/// What was read, before any metric.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InputSummary {
    /// File size at measurement time.
    pub bytes: u64,
    /// Lines that passed every reader check.
    pub observations: usize,
    /// Every fault the reader found, including those beyond the listed ones.
    pub fault_count: usize,
}

/// One fault, with no free text from the file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FaultReport {
    pub kind: &'static str,
    pub line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub found: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
}

impl FaultReport {
    fn new(line: Option<usize>, kind: &'static str) -> Self {
        Self {
            kind,
            line,
            detail: None,
            instance: None,
            id: None,
            expected: None,
            found: None,
            bytes: None,
        }
    }
}

/// The whole report for one file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Measurement {
    pub schema: &'static str,
    pub input: InputSummary,
    pub status: Status,
    /// The first [`MAX_LISTED_FAULTS`] faults; `input.fault_count` is the total.
    pub faults: Vec<FaultReport>,
    /// `null` whenever `status` is [`Status::Refused`].
    pub measurements: Option<Measurements>,
}

/// Metrics over recorded observations. Present only for a clean file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Measurements {
    /// Always `recorded_observations`: no total describes the whole run.
    pub scope: &'static str,
    pub runs: usize,
    pub process_instances: usize,
    pub attempts: usize,
    pub counts: Counts,
    pub durations_ns: DurationMeasures,
    /// At most [`MAX_LISTED_PROCESSES`]; spans are never summed across instances.
    pub processes: Vec<ProcessSpan>,
    pub usage: UsageMeasures,
    pub coverage: Coverage,
    pub flags: Flags,
}

/// Measured counts. Every kind is present, so zero stays distinguishable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub roles: BTreeMap<&'static str, usize>,
    /// Observations carrying an attempt id.
    pub attempt_scoped: usize,
    /// Observations without one.
    pub run_scoped: usize,
    pub events: BTreeMap<&'static str, usize>,
    pub worker_exits: BTreeMap<&'static str, usize>,
    pub session_observed: BTreeMap<&'static str, usize>,
}

/// One process instance's observations and internal span.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProcessSpan {
    pub instance: String,
    pub observations: usize,
    pub first_monotonic_ns: u64,
    pub last_monotonic_ns: u64,
    /// Between the first and last observation in file order; `null` when the
    /// last reading is earlier than the first, or only one observation exists.
    pub observed_span_ns: Option<u64>,
}

/// Per-event durations the conductor measured itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct DurationMeasures {
    pub spawn_confirmed: DurationAggregate,
    pub spawn_ambiguous: DurationAggregate,
    pub prompt_accepted: DurationAggregate,
    pub prompt_ambiguous: DurationAggregate,
}

impl DurationMeasures {
    fn record(&mut self, event: &Event) {
        match event {
            Event::SpawnConfirmed { elapsed_ns, .. } => self.spawn_confirmed.push(*elapsed_ns),
            Event::SpawnAmbiguous { elapsed_ns, .. } => self.spawn_ambiguous.push(*elapsed_ns),
            Event::PromptAccepted { elapsed_ns, .. } => self.prompt_accepted.push(*elapsed_ns),
            Event::PromptAmbiguous { elapsed_ns, .. } => self.prompt_ambiguous.push(*elapsed_ns),
            _ => {}
        }
    }
}

/// Sum, minimum and maximum over one process's measured call durations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct DurationAggregate {
    pub observations: usize,
    /// `null` when nothing was recorded or the sum does not fit `u64`.
    pub total_ns: Option<u64>,
    pub min_ns: Option<u64>,
    pub max_ns: Option<u64>,
    /// The sum did not fit `u64`; `total_ns` is `null`, not a saturated value.
    pub overflowed: bool,
}

impl DurationAggregate {
    fn push(&mut self, value: u64) {
        self.observations += 1;
        self.min_ns = Some(self.min_ns.map_or(value, |min| min.min(value)));
        self.max_ns = Some(self.max_ns.map_or(value, |max| max.max(value)));
        if !self.overflowed {
            match self.total_ns.unwrap_or(0).checked_add(value) {
                Some(sum) => self.total_ns = Some(sum),
                None => {
                    self.overflowed = true;
                    self.total_ns = None;
                }
            }
        }
    }
}

/// Usage observation counts. `host_reported` and `unknown` are disjoint.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct UsageCounts {
    pub host_reported: usize,
    pub unknown: usize,
}

/// Host-reported token totals and measured cost sums.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UsageMeasures {
    /// Every worker usage observation, attributable or not.
    pub worker: UsageCounts,
    /// Worker usage observations without an attempt id.
    pub worker_unattributed: usize,
    /// Every conductor usage observation.
    pub conductor: UsageCounts,
    /// Observations whose token block is absent, by stated reason.
    pub unknown_reasons: BTreeMap<&'static str, usize>,
    /// `null` when no observation contributed or a sum did not fit `u64`.
    pub tokens: Option<TokenTotal>,
    pub tokens_overflowed: bool,
    /// At most [`MAX_LISTED_COST_GROUPS`] groups; each listed sum is accurate.
    pub cost: Vec<CostTotal>,
    pub cost_groups_total: usize,
    pub cost_truncated: bool,
    /// Usage observations whose cost source is `unknown`.
    pub unknown_cost_observations: usize,
    /// Attempts with more than one worker usage observation, excluded from sums.
    pub excluded_attempts_multiple_usage: usize,
}

/// Tokens summed from host reports only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TokenTotal {
    /// Attempts with exactly one usage observation that reported tokens.
    pub contributing_worker_attempts: usize,
    /// Conductor waves whose usage observation reported tokens.
    pub contributing_conductor_waves: usize,
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

/// One measured cost sum, never mixed with another currency.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CostTotal {
    pub source: &'static str,
    pub currency: String,
    /// `null` only when the sum does not fit `u64`; `overflowed` then says so.
    pub micros: Option<u64>,
    pub observations: usize,
    pub overflowed: bool,
}

/// Which attempts have the observations an analysis layer would join.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Coverage {
    pub attempts_with_worker_usage: usize,
    pub attempts_without_worker_usage: usize,
    pub attempts_with_worker_exit: usize,
    pub attempts_without_worker_exit: usize,
    /// Worker exit observations without an attempt id.
    pub unattributed_worker_exit: usize,
    /// Runs seen under more than one process instance (a resumed run).
    pub runs_with_multiple_instances: usize,
}

/// Conditions that bound what the numbers can mean.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Flags {
    /// The writer announced its observation cap; later observations do not exist.
    pub truncated: bool,
    /// At least one run was observed by more than one process instance.
    pub resumed: bool,
}

/// Measure one `telemetry.jsonl`.
///
/// An unreadable path, or one that is not a regular file, is an I/O error. A
/// readable file with bad lines is `Ok` with [`Status::Refused`]: the caller sees
/// exactly which faults prevented a measurement.
pub fn measure_file(path: &Path) -> io::Result<Measurement> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the telemetry input is not a regular file",
        ));
    }
    let report = TelemetryReader::read(path)?;
    Ok(measure(&report, metadata.len()))
}

fn measure(report: &TelemetryReport, bytes: u64) -> Measurement {
    let input = InputSummary {
        bytes,
        observations: report.observations.len(),
        fault_count: report.faults.len(),
    };
    let faults: Vec<FaultReport> = report
        .faults
        .iter()
        .take(MAX_LISTED_FAULTS)
        .map(map_fault)
        .collect();
    if !report.is_clean() {
        return Measurement {
            schema: MEASURE_VERSION,
            input,
            status: Status::Refused,
            faults,
            measurements: None,
        };
    }
    Measurement {
        schema: MEASURE_VERSION,
        input,
        status: Status::Clean,
        faults,
        measurements: Some(clean_measurements(report)),
    }
}

fn map_fault(fault: &Fault) -> FaultReport {
    match fault {
        Fault::FileTooLarge { bytes } => {
            let mut report = FaultReport::new(None, "file_too_large");
            report.bytes = Some(*bytes);
            report
        }
        Fault::TornTail { line } => FaultReport::new(Some(*line), "torn_tail"),
        // A parser message can echo a value from the line, so only the kind and
        // line are reported.
        Fault::MalformedLine { line, .. } => FaultReport::new(Some(*line), "malformed_line"),
        // The declared version is arbitrary file text and is not echoed.
        Fault::UnsupportedSchemaVersion { line, .. } => {
            FaultReport::new(Some(*line), "unsupported_schema_version")
        }
        Fault::DuplicateObservation { line, id } => {
            let mut report = FaultReport::new(Some(*line), "duplicate_observation");
            report.id = Some(id.clone());
            report
        }
        Fault::SequenceGap {
            line,
            instance,
            expected,
            found,
        } => {
            let mut report = FaultReport::new(Some(*line), "sequence_gap");
            report.instance = Some(instance.clone());
            report.expected = Some(*expected);
            report.found = Some(*found);
            report
        }
        Fault::InconsistentObservation { line, detail } => {
            let mut report = FaultReport::new(Some(*line), "inconsistent_observation");
            report.detail = Some(detail);
            report
        }
    }
}

#[derive(Default)]
struct InstanceStats {
    observations: usize,
    first: u64,
    last: u64,
}

#[derive(Default)]
struct TokenAccumulator {
    input: u128,
    output: u128,
    reasoning: u128,
    cache_read: u128,
    cache_write: u128,
    worker_attempts: usize,
    conductor_waves: usize,
}

impl TokenAccumulator {
    fn add(&mut self, usage: &UsageObservation, worker: bool) {
        let Some(tokens) = usage.tokens.as_ref() else {
            return;
        };
        if worker {
            self.worker_attempts += 1;
        } else {
            self.conductor_waves += 1;
        }
        self.input += u128::from(tokens.input);
        self.output += u128::from(tokens.output);
        self.reasoning += u128::from(tokens.reasoning);
        self.cache_read += u128::from(tokens.cache_read);
        self.cache_write += u128::from(tokens.cache_write);
    }

    fn finish(self) -> (Option<TokenTotal>, bool) {
        if self.worker_attempts == 0 && self.conductor_waves == 0 {
            return (None, false);
        }
        let values = [
            self.input,
            self.output,
            self.reasoning,
            self.cache_read,
            self.cache_write,
        ];
        let mut sums = [0u64; 5];
        for (slot, value) in sums.iter_mut().zip(values) {
            match u64::try_from(value) {
                Ok(value) => *slot = value,
                Err(_) => return (None, true),
            }
        }
        let total = TokenTotal {
            contributing_worker_attempts: self.worker_attempts,
            contributing_conductor_waves: self.conductor_waves,
            input: sums[0],
            output: sums[1],
            reasoning: sums[2],
            cache_read: sums[3],
            cache_write: sums[4],
        };
        (Some(total), false)
    }
}

fn clean_measurements(report: &TelemetryReport) -> Measurements {
    let mut events: BTreeMap<&'static str, usize> =
        EVENT_KINDS.iter().map(|kind| (*kind, 0)).collect();
    let mut roles: BTreeMap<&'static str, usize> = ROLES.iter().map(|role| (*role, 0)).collect();
    let mut exits: BTreeMap<&'static str, usize> = EXITS.iter().map(|exit| (*exit, 0)).collect();
    let mut states: BTreeMap<&'static str, usize> =
        STATES.iter().map(|state| (*state, 0)).collect();
    let mut unknown_reasons: BTreeMap<&'static str, usize> =
        UNKNOWN_REASONS.iter().map(|reason| (*reason, 0)).collect();

    let mut durations = DurationMeasures::default();
    let mut instances: BTreeMap<String, InstanceStats> = BTreeMap::new();
    let mut runs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut attempts: BTreeSet<AttemptId> = BTreeSet::new();
    let mut attempt_usage: BTreeMap<AttemptId, Vec<&UsageObservation>> = BTreeMap::new();
    let mut attempt_exit: BTreeSet<AttemptId> = BTreeSet::new();
    let mut tokens = TokenAccumulator::default();
    let mut costs: BTreeMap<(&'static str, String), (u128, usize)> = BTreeMap::new();
    let mut worker = UsageCounts::default();
    let mut conductor = UsageCounts::default();
    let mut worker_unattributed = 0usize;
    let mut unattributed_worker_exit = 0usize;
    let mut unknown_cost_observations = 0usize;
    let mut attempt_scoped = 0usize;
    let mut run_scoped = 0usize;

    for observation in &report.observations {
        *events
            .get_mut(observation.event.kind())
            .expect("every event kind is listed") += 1;
        match observation.role {
            Role::Conductor => *roles.get_mut("conductor").expect("listed") += 1,
            Role::Worker => *roles.get_mut("worker").expect("listed") += 1,
        }
        let stats = instances
            .entry(observation.process.instance.clone())
            .or_insert(InstanceStats {
                observations: 0,
                first: observation.monotonic_ns,
                last: observation.monotonic_ns,
            });
        stats.observations += 1;
        stats.last = observation.monotonic_ns;
        runs.entry(observation.run_id.clone())
            .or_default()
            .insert(observation.process.instance.clone());
        match &observation.attempt_id {
            Some(attempt) => {
                attempt_scoped += 1;
                attempts.insert(attempt.clone());
            }
            None => run_scoped += 1,
        }
        durations.record(&observation.event);

        match &observation.event {
            Event::WorkerUsage { usage } | Event::ConductorUsage { usage } => {
                let is_worker = matches!(observation.event, Event::WorkerUsage { .. });
                let counts = if is_worker {
                    &mut worker
                } else {
                    &mut conductor
                };
                if usage.tokens.is_some() {
                    counts.host_reported += 1;
                } else {
                    counts.unknown += 1;
                    *unknown_reasons
                        .get_mut(unknown_reason(usage.unknown))
                        .expect("listed") += 1;
                }
                if usage.cost.source == CostSource::Unknown {
                    unknown_cost_observations += 1;
                }
                if is_worker {
                    match &observation.attempt_id {
                        Some(attempt) => attempt_usage
                            .entry(attempt.clone())
                            .or_default()
                            .push(usage),
                        None => worker_unattributed += 1,
                    }
                } else {
                    tokens.add(usage, false);
                    if let Some(micros) = usage.cost.micros {
                        add_cost(&mut costs, usage, micros);
                    }
                }
            }
            Event::WorkerExit { exit } => {
                *exits.get_mut(exit_name(*exit)).expect("listed") += 1;
                match &observation.attempt_id {
                    Some(attempt) => {
                        attempt_exit.insert(attempt.clone());
                    }
                    None => unattributed_worker_exit += 1,
                }
            }
            Event::SessionObserved { state } => {
                *states.get_mut(observed_state_name(*state)).expect("listed") += 1;
            }
            _ => {}
        }
    }

    let mut excluded_attempts_multiple_usage = 0usize;
    for usages in attempt_usage.values() {
        match usages.as_slice() {
            [usage] => {
                tokens.add(usage, true);
                if let Some(micros) = usage.cost.micros {
                    add_cost(&mut costs, usage, micros);
                }
            }
            _ => excluded_attempts_multiple_usage += 1,
        }
    }
    let (token_total, tokens_overflowed) = tokens.finish();

    let cost_groups_total = costs.len();
    let mut cost: Vec<CostTotal> = costs
        .into_iter()
        .map(|((source, currency), (micros, observations))| {
            let (micros, overflowed) = match u64::try_from(micros) {
                Ok(value) => (Some(value), false),
                Err(_) => (None, true),
            };
            CostTotal {
                source,
                currency,
                micros,
                observations,
                overflowed,
            }
        })
        .collect();
    cost.truncate(MAX_LISTED_COST_GROUPS);

    let runs_with_multiple_instances = runs.values().filter(|seen| seen.len() > 1).count();
    let process_instances = instances.len();
    let mut processes: Vec<ProcessSpan> = instances
        .into_iter()
        .map(|(instance, stats)| ProcessSpan {
            observed_span_ns: if stats.observations > 1 {
                stats.last.checked_sub(stats.first)
            } else {
                None
            },
            instance,
            observations: stats.observations,
            first_monotonic_ns: stats.first,
            last_monotonic_ns: stats.last,
        })
        .collect();
    processes.truncate(MAX_LISTED_PROCESSES);

    let attempts_with_worker_usage = attempt_usage.len();
    let attempts_with_worker_exit = attempt_exit.len();
    let truncated = events
        .get("telemetry_limit_reached")
        .is_some_and(|count| *count > 0);

    Measurements {
        scope: "recorded_observations",
        runs: runs.len(),
        process_instances,
        attempts: attempts.len(),
        counts: Counts {
            roles,
            attempt_scoped,
            run_scoped,
            events,
            worker_exits: exits,
            session_observed: states,
        },
        durations_ns: durations,
        processes,
        usage: UsageMeasures {
            worker,
            worker_unattributed,
            conductor,
            unknown_reasons,
            tokens: token_total,
            tokens_overflowed,
            cost,
            cost_groups_total,
            cost_truncated: cost_groups_total > MAX_LISTED_COST_GROUPS,
            unknown_cost_observations,
            excluded_attempts_multiple_usage,
        },
        coverage: Coverage {
            attempts_with_worker_usage,
            attempts_without_worker_usage: attempts
                .len()
                .saturating_sub(attempts_with_worker_usage),
            attempts_with_worker_exit,
            attempts_without_worker_exit: attempts.len().saturating_sub(attempts_with_worker_exit),
            unattributed_worker_exit,
            runs_with_multiple_instances,
        },
        flags: Flags {
            truncated,
            resumed: runs_with_multiple_instances > 0,
        },
    }
}

fn add_cost(
    costs: &mut BTreeMap<(&'static str, String), (u128, usize)>,
    usage: &UsageObservation,
    micros: u64,
) {
    let key = (
        cost_source_name(usage.cost.source),
        currency_key(usage.cost.currency.as_deref()),
    );
    let group = costs.entry(key).or_insert((0, 0));
    group.0 += u128::from(micros);
    group.1 += 1;
}

fn cost_source_name(source: CostSource) -> &'static str {
    match source {
        CostSource::Actual => "actual",
        CostSource::Estimated => "estimated",
        CostSource::OperatorReported => "operator_reported",
        CostSource::Unknown => "unknown",
    }
}

/// Echo a currency only when it is a short alphanumeric token, else bucket it.
///
/// The schema does not bound `currency`, so it is not trusted as text for the
/// report; grouping still stays currency-correct because every bucket is
/// separate.
fn currency_key(currency: Option<&str>) -> String {
    match currency {
        Some(value)
            if !value.is_empty()
                && value.len() <= 8
                && value.bytes().all(|byte| byte.is_ascii_alphanumeric()) =>
        {
            value.to_owned()
        }
        _ => "unrecognized".to_owned(),
    }
}

fn unknown_reason(reason: Option<UnknownReason>) -> &'static str {
    match reason {
        Some(UnknownReason::ConductorNotHosted) => "conductor_not_hosted",
        Some(UnknownReason::HostOmitted) => "host_omitted",
        Some(UnknownReason::NotObserved) => "not_observed",
        None => "unrecorded",
    }
}

fn exit_name(exit: ExitState) -> &'static str {
    match exit {
        ExitState::Completed => "completed",
        ExitState::Failed => "failed",
        ExitState::Stopped => "stopped",
    }
}

fn observed_state_name(state: ObservedState) -> &'static str {
    match state {
        ObservedState::Live => "live",
        ObservedState::Idle => "idle",
        ObservedState::Terminal => "terminal",
        ObservedState::Undecidable => "undecidable",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn currency_labels_are_bounded_tokens() {
        assert_eq!(currency_key(Some("USD")), "USD");
        assert_eq!(currency_key(Some("EUR2")), "EUR2");
        assert_eq!(currency_key(Some("prompt text")), "unrecognized");
        assert_eq!(currency_key(Some("line\nbreak")), "unrecognized");
        assert_eq!(currency_key(Some("toolongccy")), "unrecognized");
        assert_eq!(currency_key(None), "unrecognized");
    }

    #[test]
    fn duration_aggregates_keep_unknown_and_overflow_distinct() {
        let empty = DurationAggregate::default();
        assert_eq!(empty.observations, 0);
        assert_eq!(empty.total_ns, None);
        assert_eq!(empty.min_ns, None);
        assert!(!empty.overflowed);

        let mut measured = DurationAggregate::default();
        measured.push(5);
        measured.push(3);
        assert_eq!(measured.observations, 2);
        assert_eq!(measured.total_ns, Some(8));
        assert_eq!(measured.min_ns, Some(3));
        assert_eq!(measured.max_ns, Some(5));

        let mut saturated = DurationAggregate::default();
        saturated.push(u64::MAX);
        saturated.push(1);
        assert!(saturated.overflowed);
        assert_eq!(saturated.total_ns, None);
        assert_eq!(saturated.max_ns, Some(u64::MAX));
    }
}
