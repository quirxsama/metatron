//! Versioned raw telemetry: an append-only JSONL sidecar.
//!
//! The checkpoint journal is the authority for run state and stays at version 3.
//! It carries no timestamp and has no place for orchestration cost, and the core
//! never reads a clock. Timing therefore has to be observed where it exists —
//! the conductor — and written beside the journal instead of into it.
//!
//! The full contract is in `docs/design/telemetry.md`. The properties this
//! module enforces:
//!
//! * the ledger is authority for state, this file only for observation; nothing
//!   here grants dispatch, approval or capacity authority;
//! * a write failure never fails, delays or alters a ledger write — [`TelemetryWriter::record`]
//!   returns nothing and records its own degradation;
//! * every line is self-describing and versioned, so a truncated file still
//!   yields the lines that survived;
//! * missing, duplicated, half-written or violating lines are reported by
//!   [`TelemetryReader::read`] as explicit faults, never dropped silently;
//! * wall-clock time is UTC and durations come from a process-local monotonic
//!   clock that must never be compared across process instances;
//! * no field can carry a prompt, source code or a secret: identifiers are
//!   bounded and control characters are refused.

use std::{
    collections::BTreeMap,
    fmt, fs,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use metatron_core::lifecycle::AttemptId;
use serde::{Deserialize, Serialize};

/// The one schema version this build writes and reads.
pub const SCHEMA_VERSION: &str = "metatron.telemetry/1";

/// The sidecar file name inside a run directory.
pub const FILE_NAME: &str = "telemetry.jsonl";

/// One serialized observation may not exceed this many bytes.
pub const MAX_LINE_BYTES: usize = 4096;

/// A run may not grow beyond this many observations.
pub const MAX_OBSERVATIONS: u64 = 10_000;

/// Every identifier in the schema is bounded to this many bytes.
const MAX_ID_BYTES: usize = 128;

/// A file larger than this is refused instead of read into memory.
const MAX_READ_BYTES: u64 = 64 * 1024 * 1024;

/// Which side of the run produced an observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Conductor,
    Worker,
}

/// Where a token count came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenSource {
    /// Measured and reported by the host for that session.
    HostReported,
    /// Not known. Never treated as zero.
    Unknown,
}

/// Where a cost figure came from.
///
/// `Actual` requires a billing or provider statement. The host's advisory
/// session `cost` is not used: the probe measured `0` for a paid model, so it is
/// indistinguishable from a real zero and is recorded as `Unknown`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostSource {
    Actual,
    Estimated,
    OperatorReported,
    Unknown,
}

/// Why a usage dimension is unknown when the reason is itself known.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnknownReason {
    /// The conductor has no host session of its own, so its usage cannot be
    /// observed through the host.
    ConductorNotHosted,
    /// The host answered but omitted the field.
    HostOmitted,
    /// This observation never asked for the value.
    NotObserved,
}

/// Token counters copied from a host report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenCounts {
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

/// A cost figure together with the source that makes it trustworthy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CostObservation {
    pub source: CostSource,
    /// Present exactly when the figure is present.
    pub currency: Option<String>,
    pub micros: Option<u64>,
}

impl CostObservation {
    /// A cost that is not known, for the given reason.
    pub fn unknown() -> Self {
        Self {
            source: CostSource::Unknown,
            currency: None,
            micros: None,
        }
    }
}

/// Tokens and cost as one observation records them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageObservation {
    /// Absent means unknown. A present block is reported even when every counter
    /// is zero, so "unknown" and "zero" stay distinguishable.
    pub tokens: Option<TokenCounts>,
    pub token_source: TokenSource,
    pub cost: CostObservation,
    /// Present when a value is unknown for a reason worth recording.
    pub unknown: Option<UnknownReason>,
}

impl UsageObservation {
    /// Usage the host reported, with a cost whose source the caller states.
    pub fn host_reported(tokens: TokenCounts, cost: CostObservation) -> Self {
        Self {
            tokens: Some(tokens),
            token_source: TokenSource::HostReported,
            cost,
            unknown: None,
        }
    }

    /// Usage that is not known, with the reason.
    pub fn unknown(reason: UnknownReason) -> Self {
        Self {
            tokens: None,
            token_source: TokenSource::Unknown,
            cost: CostObservation::unknown(),
            unknown: Some(reason),
        }
    }

    /// The structural rules the reader also enforces.
    fn inconsistency(&self) -> Option<&'static str> {
        let tokens_known = self.tokens.is_some();
        let tokens_claimed = self.token_source == TokenSource::HostReported;
        if tokens_known != tokens_claimed {
            return Some("token_source disagrees with tokens");
        }
        let cost_known = self.cost.micros.is_some();
        let cost_claimed = self.cost.source != CostSource::Unknown;
        if cost_known != cost_claimed {
            return Some("cost source disagrees with the amount");
        }
        if cost_known != self.cost.currency.is_some() {
            return Some("cost amount and currency must appear together");
        }
        let any_unknown = !tokens_known || !cost_known;
        if self.unknown.is_some() && !any_unknown {
            return Some("a reason is present but nothing is unknown");
        }
        None
    }
}

/// How a host call ended for one attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservedState {
    Live,
    Idle,
    Terminal,
    /// The host answered, but the answer does not decide the attempt.
    Undecidable,
}

/// The result of one conductor pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PassOutcome {
    Ok,
    Failed,
}

/// A worker's terminal state as the host described it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitState {
    Completed,
    Failed,
    Stopped,
}

/// What a retry record is based on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetryReasonSource {
    /// `TrustedAction::Retry(String)` carries the task id, not a reason.
    TaskIdOnly,
}

/// The event payload of one observation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    DispatchWaveStarted {
        admitted: usize,
    },
    DispatchWaveFinished {
        outcome: PassOutcome,
        /// Present only when the pass returned a report; the ledger is the
        /// authority for how much of a failed wave committed.
        reserved: Option<usize>,
        held: Option<usize>,
    },
    SpawnRequested {
        session: String,
    },
    SpawnConfirmed {
        session: String,
        elapsed_ns: u64,
    },
    SpawnAmbiguous {
        session: String,
        elapsed_ns: u64,
    },
    PromptRequested {
        session: String,
    },
    PromptAccepted {
        session: String,
        elapsed_ns: u64,
    },
    PromptAmbiguous {
        session: String,
        elapsed_ns: u64,
    },
    SessionObserved {
        state: ObservedState,
    },
    WorkerUsage {
        usage: UsageObservation,
    },
    ConductorUsage {
        usage: UsageObservation,
    },
    WorkerExit {
        exit: ExitState,
    },
    RetryRequested {
        task: String,
        reason_source: RetryReasonSource,
    },
    ReconcileFinished {
        outcome: PassOutcome,
        reconciled: Option<usize>,
        needs: Option<usize>,
    },
    TelemetryLimitReached {
        written: u64,
    },
}

impl Event {
    /// The stable wire name of this event.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::DispatchWaveStarted { .. } => "dispatch_wave_started",
            Self::DispatchWaveFinished { .. } => "dispatch_wave_finished",
            Self::SpawnRequested { .. } => "spawn_requested",
            Self::SpawnConfirmed { .. } => "spawn_confirmed",
            Self::SpawnAmbiguous { .. } => "spawn_ambiguous",
            Self::PromptRequested { .. } => "prompt_requested",
            Self::PromptAccepted { .. } => "prompt_accepted",
            Self::PromptAmbiguous { .. } => "prompt_ambiguous",
            Self::SessionObserved { .. } => "session_observed",
            Self::WorkerUsage { .. } => "worker_usage",
            Self::ConductorUsage { .. } => "conductor_usage",
            Self::WorkerExit { .. } => "worker_exit",
            Self::RetryRequested { .. } => "retry_requested",
            Self::ReconcileFinished { .. } => "reconcile_finished",
            Self::TelemetryLimitReached { .. } => "telemetry_limit_reached",
        }
    }

    fn identifiers(&self) -> impl Iterator<Item = (&'static str, &str)> {
        let pair = match self {
            Self::SpawnRequested { session }
            | Self::SpawnConfirmed { session, .. }
            | Self::SpawnAmbiguous { session, .. }
            | Self::PromptRequested { session }
            | Self::PromptAccepted { session, .. }
            | Self::PromptAmbiguous { session, .. } => Some(("session", session.as_str())),
            Self::RetryRequested { task, .. } => Some(("task", task.as_str())),
            _ => None,
        };
        pair.into_iter()
    }
}

/// Which process instance wrote an observation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessRef {
    /// Unique per writer instance; not a security token.
    pub instance: String,
    /// RFC 3339 UTC, when this instance opened.
    pub started_at_utc: String,
}

/// One sidecar line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub schema_version: String,
    pub observation_id: String,
    pub sequence: u64,
    pub process: ProcessRef,
    pub observed_at_utc: String,
    /// Nanoseconds since this process instance opened. Comparable only inside
    /// the same [`ProcessRef::instance`].
    pub monotonic_ns: u64,
    pub run_id: String,
    pub attempt_id: Option<AttemptId>,
    pub role: Role,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub event: Event,
}

impl Observation {
    /// Every structural rule the reader enforces.
    fn inconsistency(&self) -> Option<&'static str> {
        if self.schema_version != SCHEMA_VERSION {
            return Some("schema version");
        }
        if self.observation_id != format!("{}:{:016}", self.process.instance, self.sequence) {
            return Some("observation id does not match the instance and sequence");
        }
        if self.sequence == 0 {
            return Some("sequence starts at one");
        }
        for (_, value) in std::iter::once(("run_id", self.run_id.as_str()))
            .chain(self.model.as_deref().map(|value| ("model", value)))
            .chain(self.provider.as_deref().map(|value| ("provider", value)))
            .chain(self.event.identifiers())
        {
            if !valid_identifier(value) {
                return Some("an identifier is empty, unbounded or contains a control character");
            }
        }
        if let Some(attempt) = &self.attempt_id {
            for value in [&attempt.run_id, &attempt.task] {
                if !valid_identifier(value) {
                    return Some("an attempt identifier is invalid");
                }
            }
            if attempt.run_id != self.run_id {
                return Some("the attempt belongs to a different run");
            }
        }
        match &self.event {
            Event::WorkerUsage { usage } | Event::ConductorUsage { usage } => usage.inconsistency(),
            _ => None,
        }
    }
}

/// A draft the conductor hands to the writer.
///
/// The writer stamps the schema version, process, sequence, UTC time and
/// monotonic reading, so a caller cannot forge them.
#[derive(Clone, Debug, PartialEq)]
pub struct ObservationDraft {
    pub run_id: String,
    pub attempt_id: Option<AttemptId>,
    pub role: Role,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub event: Event,
}

impl ObservationDraft {
    pub fn new(run_id: impl Into<String>, role: Role, event: Event) -> Self {
        Self {
            run_id: run_id.into(),
            attempt_id: None,
            role,
            model: None,
            provider: None,
            event,
        }
    }

    pub fn with_attempt(mut self, attempt: AttemptId) -> Self {
        self.attempt_id = Some(attempt);
        self
    }

    pub fn with_model(mut self, provider: impl Into<String>, model: impl Into<String>) -> Self {
        self.provider = Some(provider.into());
        self.model = Some(model.into());
        self
    }
}

/// What a writer has done and what went wrong while doing it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TelemetryHealth {
    pub path: PathBuf,
    pub observations_written: u64,
    pub failed_writes: u64,
    /// The first write that did not land, described for the operator. Presence
    /// is never authority: it only means telemetry is incomplete.
    pub degraded: Option<String>,
    /// Set when the run reached [`MAX_OBSERVATIONS`]; no further line is written.
    pub stopped: bool,
}

/// Append-only telemetry writer bound to one run directory.
pub struct TelemetryWriter {
    path: PathBuf,
    file: fs::File,
    process: ProcessRef,
    origin: Instant,
    sequence: u64,
    written: u64,
    /// Observations already present when this writer opened.
    existing: u64,
    stopped: bool,
    fault: Option<String>,
    failed_writes: u64,
}

impl fmt::Debug for TelemetryWriter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TelemetryWriter")
            .field("path", &self.path)
            .field("process", &self.process.instance)
            .field("written", &self.written)
            .field("stopped", &self.stopped)
            .field("failed_writes", &self.failed_writes)
            .finish()
    }
}

impl TelemetryWriter {
    /// Open `<dir>/telemetry.jsonl` for the run in `dir`.
    pub fn open(dir: &Path) -> io::Result<Self> {
        Self::open_file(dir.join(FILE_NAME))
    }

    /// Open an explicit path in append mode.
    ///
    /// A file whose last byte is not a newline has a torn tail. The writer adds
    /// the missing boundary byte, records the degradation and appends; it never
    /// deletes the surviving bytes, and the reader reports the torn line as
    /// malformed.
    pub fn open_file(path: impl Into<PathBuf>) -> io::Result<Self> {
        let path = path.into();
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .open(&path)?;
        let (lines, torn) = scan_file(&mut file)?;
        let mut fault = None;
        if torn {
            file.write_all(b"\n")?;
            fault = Some("repaired a torn tail with a line boundary".to_owned());
        }
        let stopped = lines >= MAX_OBSERVATIONS;
        if stopped && fault.is_none() {
            fault = Some("the observation limit was already reached".to_owned());
        }
        Ok(Self {
            path,
            file,
            process: ProcessRef {
                instance: process_instance(),
                started_at_utc: format_utc(SystemTime::now()),
            },
            origin: Instant::now(),
            sequence: 1,
            written: 0,
            existing: lines,
            stopped,
            fault,
            failed_writes: 0,
        })
    }

    /// Record one observation. Never returns an error: a failed write is
    /// reported by [`TelemetryWriter::health`] and nothing else changes.
    pub fn record(&mut self, draft: ObservationDraft) {
        if self.stopped {
            return;
        }
        match self.write_draft(&draft) {
            Ok(()) => {
                self.sequence += 1;
                self.written += 1;
                if self.existing + self.written >= MAX_OBSERVATIONS {
                    let written = self.existing + self.written;
                    let marker = ObservationDraft::new(
                        draft.run_id,
                        draft.role,
                        Event::TelemetryLimitReached { written },
                    );
                    let _ = self.write_draft(&marker);
                    self.stopped = true;
                }
            }
            Err(cause) => {
                self.failed_writes += 1;
                if self.fault.is_none() {
                    self.fault = Some(cause);
                }
            }
        }
    }

    /// What this writer has done so far.
    pub fn health(&self) -> TelemetryHealth {
        TelemetryHealth {
            path: self.path.clone(),
            observations_written: self.written,
            failed_writes: self.failed_writes,
            degraded: self.fault.clone(),
            stopped: self.stopped,
        }
    }

    /// The path this writer appends to.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn write_draft(&mut self, draft: &ObservationDraft) -> Result<(), String> {
        let observation = self.stamp(draft);
        if let Some(reason) = observation.inconsistency() {
            return Err(format!("refused an invalid observation: {reason}"));
        }
        let mut line = serde_json::to_vec(&observation)
            .map_err(|error| format!("could not encode the observation: {error}"))?;
        if line.len() + 1 > MAX_LINE_BYTES {
            return Err(format!(
                "the observation encoded to {} bytes, over the {MAX_LINE_BYTES}-byte limit",
                line.len() + 1
            ));
        }
        line.push(b'\n');
        self.file
            .write_all(&line)
            .map_err(|error| format!("write failed: {error}"))
    }

    fn stamp(&self, draft: &ObservationDraft) -> Observation {
        Observation {
            schema_version: SCHEMA_VERSION.to_owned(),
            observation_id: format!("{}:{:016}", self.process.instance, self.sequence),
            sequence: self.sequence,
            process: self.process.clone(),
            observed_at_utc: format_utc(SystemTime::now()),
            monotonic_ns: self.origin.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64,
            run_id: draft.run_id.clone(),
            attempt_id: draft.attempt_id.clone(),
            role: draft.role,
            model: draft.model.clone(),
            provider: draft.provider.clone(),
            event: draft.event.clone(),
        }
    }
}

/// One reason a sidecar cannot be read as valid data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The file is larger than the reader will load.
    FileTooLarge {
        bytes: u64,
    },
    /// The final line has no terminating newline.
    TornTail {
        line: usize,
    },
    MalformedLine {
        line: usize,
        detail: String,
    },
    UnsupportedSchemaVersion {
        line: usize,
        version: String,
    },
    DuplicateObservation {
        line: usize,
        id: String,
    },
    SequenceGap {
        line: usize,
        instance: String,
        expected: u64,
        found: u64,
    },
    InconsistentObservation {
        line: usize,
        detail: &'static str,
    },
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FileTooLarge { bytes } => {
                write!(f, "the file is {bytes} bytes, over the read limit")
            }
            Self::TornTail { line } => write!(f, "line {line} has no terminating newline"),
            Self::MalformedLine { line, detail } => write!(f, "line {line} is not valid: {detail}"),
            Self::UnsupportedSchemaVersion { line, version } => {
                write!(f, "line {line} declares unsupported schema {version:?}")
            }
            Self::DuplicateObservation { line, id } => {
                write!(f, "line {line} repeats observation {id}")
            }
            Self::SequenceGap {
                line,
                instance,
                expected,
                found,
            } => write!(
                f,
                "line {line}: instance {instance} jumps from {expected} to {found}"
            ),
            Self::InconsistentObservation { line, detail } => {
                write!(f, "line {line} is inconsistent: {detail}")
            }
        }
    }
}

/// What one sidecar file contained and what was wrong with it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TelemetryReport {
    /// Observations that passed every check, in file order.
    pub observations: Vec<Observation>,
    /// Everything that did not. A non-empty list means the file is not valid
    /// data as a whole; a caller must refuse to compute a metric from it.
    pub faults: Vec<Fault>,
}

impl TelemetryReport {
    pub fn is_clean(&self) -> bool {
        self.faults.is_empty()
    }
}

/// Reads a sidecar without repairing or guessing.
pub struct TelemetryReader;

impl TelemetryReader {
    /// Read and validate one file.
    ///
    /// An unreadable path is an I/O error. A readable file with bad lines is a
    /// clean `Ok` with faults, so the caller can see exactly what survived.
    pub fn read(path: &Path) -> io::Result<TelemetryReport> {
        let bytes = fs::metadata(path)?.len();
        if bytes > MAX_READ_BYTES {
            return Ok(TelemetryReport {
                observations: Vec::new(),
                faults: vec![Fault::FileTooLarge { bytes }],
            });
        }
        let file = fs::File::open(path)?;
        let mut reader = BufReader::new(file);
        let mut report = TelemetryReport::default();
        let mut seen = BTreeMap::<String, (u64, String)>::new();
        let mut line = Vec::new();
        let mut number = 0usize;
        loop {
            line.clear();
            let read = reader.read_until(b'\n', &mut line)?;
            if read == 0 {
                break;
            }
            number += 1;
            let terminated = line.last() == Some(&b'\n');
            if !terminated {
                report.faults.push(Fault::TornTail { line: number });
                break;
            }
            line.pop();
            parse_line(number, &line, &mut seen, &mut report);
        }
        Ok(report)
    }
}

fn parse_line(
    number: usize,
    line: &[u8],
    seen: &mut BTreeMap<String, (u64, String)>,
    report: &mut TelemetryReport,
) {
    let value: serde_json::Value = match serde_json::from_slice(line) {
        Ok(value) => value,
        Err(error) => {
            report.faults.push(Fault::MalformedLine {
                line: number,
                detail: truncated(&error.to_string()),
            });
            return;
        }
    };
    let version = value
        .get("schema_version")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    if version != SCHEMA_VERSION {
        report.faults.push(Fault::UnsupportedSchemaVersion {
            line: number,
            version,
        });
        return;
    }
    let observation: Observation = match serde_json::from_value(value) {
        Ok(observation) => observation,
        Err(error) => {
            report.faults.push(Fault::MalformedLine {
                line: number,
                detail: truncated(&error.to_string()),
            });
            return;
        }
    };
    if let Some(detail) = observation.inconsistency() {
        report.faults.push(Fault::InconsistentObservation {
            line: number,
            detail,
        });
        return;
    }
    if seen
        .values()
        .any(|(_, id)| id == &observation.observation_id)
    {
        // A repeated id is the same observation offered twice. Keeping both
        // would double-count it, so the repeat is a fault and not data.
        report.faults.push(Fault::DuplicateObservation {
            line: number,
            id: observation.observation_id.clone(),
        });
        return;
    }
    let instance = observation.process.instance.clone();
    let expected = seen.get(&instance).map_or(1, |(last, _)| last + 1);
    if observation.sequence != expected {
        // A jump proves a line was lost; the line that arrived is still real,
        // so it stays while the hole is reported.
        report.faults.push(Fault::SequenceGap {
            line: number,
            instance: instance.clone(),
            expected,
            found: observation.sequence,
        });
    }
    seen.insert(
        instance,
        (observation.sequence, observation.observation_id.clone()),
    );
    report.observations.push(observation);
}

fn truncated(detail: &str) -> String {
    detail.chars().take(120).collect()
}

/// A monotonic duration between two observations, or why it cannot be given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockError {
    /// The observations came from different process instances.
    CrossProcess,
    /// The later observation predates the earlier one, which a monotonic clock
    /// cannot do; the pair is not a duration.
    Backwards,
}

impl fmt::Display for ClockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CrossProcess => f.write_str(
                "monotonic readings from different process instances are not comparable",
            ),
            Self::Backwards => f.write_str("the later observation predates the earlier one"),
        }
    }
}

/// Subtract two process-local monotonic readings.
///
/// Refuses pairs that a wall clock would happily turn into a plausible wrong
/// number.
pub fn elapsed_ns(earlier: &Observation, later: &Observation) -> Result<u64, ClockError> {
    if earlier.process.instance != later.process.instance {
        return Err(ClockError::CrossProcess);
    }
    later
        .monotonic_ns
        .checked_sub(earlier.monotonic_ns)
        .ok_or(ClockError::Backwards)
}

/// Count complete lines and whether the last byte ends a line.
fn scan_file(file: &mut fs::File) -> io::Result<(u64, bool)> {
    if file.metadata()?.len() == 0 {
        return Ok((0, false));
    }
    file.seek(SeekFrom::Start(0))?;
    let mut buffer = [0u8; 8192];
    let mut lines = 0u64;
    let mut last = 0u8;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        lines += buffer[..read].iter().filter(|byte| **byte == b'\n').count() as u64;
        last = buffer[read - 1];
    }
    file.seek(SeekFrom::End(0))?;
    Ok((lines, last != b'\n'))
}

fn valid_identifier(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_ID_BYTES && !value.chars().any(char::is_control)
}

/// A per-writer identifier. Not a security token: the host password protects
/// the host, and the id only has to separate two processes' monotonic clocks.
fn process_instance() -> String {
    use std::{
        collections::hash_map::RandomState,
        hash::{BuildHasher, Hasher},
    };
    let state = RandomState::new();
    let mut first = state.build_hasher();
    first.write_u32(std::process::id());
    let mut second = state.build_hasher();
    second.write_u128(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos()),
    );
    format!("p-{:016x}{:016x}", first.finish(), second.finish())
}

/// RFC 3339 UTC with microsecond precision.
fn format_utc(time: SystemTime) -> String {
    let (seconds, micros) = match time.duration_since(UNIX_EPOCH) {
        Ok(elapsed) => (elapsed.as_secs() as i64, elapsed.subsec_micros()),
        Err(error) => {
            let before = error.duration();
            let micros = before.subsec_micros();
            let seconds = -(before.as_secs() as i64) - i64::from(micros > 0);
            (seconds, (1_000_000 - micros) % 1_000_000)
        }
    };
    let days = seconds.div_euclid(86_400);
    let of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let (hour, minute, second) = (of_day / 3_600, of_day % 3_600 / 60, of_day % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{micros:06}Z")
}

/// Days since 1970-01-01 to a civil date (Howard Hinnant's `civil_from_days`).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = (z - era * 146_097) as u64;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era as i64 + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_position = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_position + 2) / 5 + 1) as u32;
    let month = if month_position < 10 {
        month_position + 3
    } else {
        month_position - 9
    } as u32;
    (year + i64::from(month <= 2), month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn utc_formatting_matches_known_epochs() {
        for (seconds, expected) in [
            (0, "1970-01-01T00:00:00.000000Z"),
            (951_782_400, "2000-02-29T00:00:00.000000Z"),
            (1_709_164_800, "2024-02-29T00:00:00.000000Z"),
            (1_735_689_600, "2025-01-01T00:00:00.000000Z"),
        ] {
            assert_eq!(
                format_utc(UNIX_EPOCH + Duration::from_secs(seconds)),
                expected
            );
        }
    }

    #[test]
    fn utc_formatting_handles_microseconds_and_the_pre_epoch_edge() {
        assert_eq!(
            format_utc(UNIX_EPOCH + Duration::from_micros(1_735_689_600_123_456)),
            "2025-01-01T00:00:00.123456Z"
        );
        assert_eq!(
            format_utc(UNIX_EPOCH - Duration::from_micros(1)),
            "1969-12-31T23:59:59.999999Z"
        );
    }

    #[test]
    fn identifiers_refuse_control_characters_and_overlong_text() {
        assert!(valid_identifier("ses_abc"));
        assert!(!valid_identifier(""));
        assert!(!valid_identifier("prompt\nsecond line"));
        assert!(!valid_identifier(&"x".repeat(MAX_ID_BYTES + 1)));
    }

    #[test]
    fn usage_consistency_rules_hold() {
        let zero =
            UsageObservation::host_reported(TokenCounts::default(), CostObservation::unknown());
        assert_eq!(zero.inconsistency(), None);
        assert_eq!(
            UsageObservation::unknown(UnknownReason::ConductorNotHosted).inconsistency(),
            None
        );

        let mismatched = UsageObservation {
            tokens: None,
            token_source: TokenSource::HostReported,
            cost: CostObservation::unknown(),
            unknown: Some(UnknownReason::HostOmitted),
        };
        assert!(mismatched.inconsistency().is_some());

        let unpriced = UsageObservation {
            tokens: Some(TokenCounts::default()),
            token_source: TokenSource::HostReported,
            cost: CostObservation {
                source: CostSource::Actual,
                currency: None,
                micros: None,
            },
            unknown: None,
        };
        assert!(unpriced.inconsistency().is_some());
    }
}
