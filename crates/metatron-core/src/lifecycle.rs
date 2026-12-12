//! Pure run transitions. Only the runtime may attest persistence, host state,
//! worktree inspection and evidence. Never route public requests to
//! [`Run::apply_trusted`], [`Run::approve_budget`] or [`Run::record_budget`] by
//! deserializing their payloads as trusted actions: the budget writers are
//! trusted-control-only for the same reason the trusted actions are.
//!
//! Schema version 3 is the first release that carries the budget journal. The
//! version check is exact: a version 1 or 2 journal is refused with
//! `unsupported lifecycle checkpoint version` before a single event is
//! replayed, so the stricter record and field bounds that shipped with the
//! budget journal can never reject a stored version 1 or 2 event as malformed.
//!
//! Version 4 is opt-in and exists only for a run that activated a compiled
//! routing policy. An unrouted run keeps writing version 3 byte-for-byte, and
//! a version 3 journal cannot carry routing events. Activation freezes one
//! policy digest before the first dispatch; every later reservation records the
//! exact route it bound. Routing records observation, not authority to dispatch
//! on its own: a routed reservation still needs the ordinary persistence
//! acknowledgement, and a live route still needs the host's own served-model
//! evidence.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::plan::{Mode, Plan, Role, Task, ValidatedPlan, scopes_overlap};
use crate::worktree::evidence_path;

const CHECKPOINT_VERSION: u32 = 3;
/// Opt-in schema for a run that activated a compiled routing policy. It adds
/// one activation event and pairs every routed reservation with its route
/// binding; version 3 remains the default and is unchanged.
pub(crate) const ROUTING_CHECKPOINT_VERSION: u32 = 4;
const MAX_ATTEMPTS: u8 = 3;
const MAX_VERIFICATIONS_PER_ATTEMPT: u8 = 2;
const MAX_VERIFICATION_FIELD_BYTES: usize = 512;
/// Budget approvals one run may carry. The runtime reserves an approval credit
/// for every open attempt while this bound is not reached.
pub(crate) const MAX_BUDGET_APPROVALS: u8 = 16;
/// Budget records one attempt may carry: six records, so five refinements after
/// the first figure. The runtime reserves this many record credits per open
/// attempt, so the bound is also a capacity bound.
pub(crate) const MAX_BUDGET_RECORDS_PER_ATTEMPT: u8 = 6;
/// Budget actor and evidence bound: non-blank and strictly fewer than 96 bytes,
/// so a maximal accepted field stays inside the runtime's measured record and
/// approval reserves.
const MAX_BUDGET_FIELD_BYTES: usize = 96;
const MAX_BUDGET_CURRENCY_BYTES: usize = 32;
pub(crate) const MAX_SETTLEMENT_PATHS: usize = 32;
pub(crate) const MAX_SETTLEMENT_PATH_BYTES: usize = 256;
pub(crate) const MAX_SETTLEMENT_PATH_BYTES_TOTAL: usize = 2048;
const MAX_RELEASE_EVIDENCE_BYTES: usize = 512;
/// Worst-case encoded size of a settlement path list, reserved for every open
/// attempt so a maximal `Dirty` settlement stays writable at the contractual
/// minimum slack.
///
/// The payload is bounded by the raw-byte total, not by the per-path maximum:
/// 32 paths of 256 bytes (8192 raw) would already exceed
/// [`MAX_SETTLEMENT_PATH_BYTES_TOTAL`] and is refused before it can be
/// recorded. Accepted paths pass the evidence grammar
/// ([`crate::worktree::evidence_path`]), so they may contain non-ASCII text,
/// which JSON emits raw, and `"` or `\`, which escape to two bytes each. The
/// list therefore encodes to at most twice its raw bytes plus a small
/// per-path envelope, and the constant leaves headroom. Reserving the
/// per-path maximum instead (49 KiB per open attempt) would fit only eight of
/// the ten attempts an Orchestra run declares. Ten attempts admit while no
/// budget ceiling is frozen; once one is frozen, nine stay admissible with all
/// nine reconciliation and record credits booked, and the tenth is refused
/// `TooLarge` by the control reserve.
pub(crate) const MAX_SETTLEMENT_PATH_LIST_BYTES: usize =
    MAX_SETTLEMENT_PATH_BYTES_TOTAL * 2 + MAX_SETTLEMENT_PATHS * 4 + 256;

/// Worst-case encoded size of a release's inspected path list.
///
/// A release is not a settlement credit: it can be requested at any time while
/// a hold exists, including after capacity is filled. The inspected list has
/// the same bounded shape as a settlement list, so the runtime reserves this
/// much for every active hold, and alongside the settlement credit for every
/// open attempt that could leave one.
pub(crate) const MAX_RELEASE_PATH_LIST_BYTES: usize = MAX_SETTLEMENT_PATH_LIST_BYTES;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunContext {
    pub run_id: String,
    pub backend: String,
    pub worktree: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttemptId {
    pub run_id: String,
    pub task: String,
    pub number: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reservation {
    pub attempt: AttemptId,
    pub sequence: u64,
}

/// Which entry of the compiled decision a routed reservation bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteIntent {
    Primary,
    Fallback,
    Escalation,
}

impl RouteIntent {
    /// The stable wire value the route marker and the CLI use.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Fallback => "fallback",
            Self::Escalation => "escalation",
        }
    }
}

/// The operator's activation of one compiled policy for this run.
///
/// `plan_digest` must be recomputed from the run's validated plan during
/// replay; a stored digest alone is never trusted. Activation is accounting and
/// dispatch routing only: it grants no verification, integration or host
/// authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutingActivation {
    /// Lowercase 64-character SHA-256 of the compiled policy artifact.
    pub policy_digest: String,
    /// Lowercase 64-character digest of the run's validated plan, recomputed.
    pub plan_digest: String,
    /// Non-blank, fewer than 96 bytes.
    pub actor: String,
    /// Non-blank, at most 512 bytes.
    pub evidence: String,
}

/// The route a reservation bound, recorded immediately after its `Reserved`
/// event. Its presence is what distinguishes a routed v4 reservation from a
/// plain v3 one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutedReservation {
    pub reservation: Reservation,
    /// Must equal the active policy digest.
    pub policy_digest: String,
    pub intent: RouteIntent,
    /// Position inside the decision's primary/fallback chain, at most 8.
    pub chain_index: u8,
    /// Non-blank, at most 128 bytes.
    pub provider: String,
    /// Non-blank, at most 128 bytes.
    pub model: String,
}

/// Routing journal events. They are deliberately not [`TrustedAction`]s: only
/// this module's transitions may append them, so no adapter or control surface
/// can activate routing by deserializing a payload as an attestation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum RoutingEvent {
    Activated(RoutingActivation),
    Reserved(RoutedReservation),
}

/// A caller-supplied route for the next routed reservation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteBinding {
    pub intent: RouteIntent,
    pub chain_index: u8,
    pub provider: String,
    pub model: String,
}

const MAX_ROUTE_CHAIN_INDEX: u8 = 8;
const MAX_ROUTE_ACTOR_BYTES: usize = 96;
const MAX_ROUTE_EVIDENCE_BYTES: usize = 512;
const MAX_ROUTE_REF_BYTES: usize = 128;

fn digest_hex(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

impl RouteBinding {
    /// Structural check for new reservations, not proof of policy membership.
    pub fn is_valid(&self) -> bool {
        let valid_slot = match self.intent {
            RouteIntent::Primary | RouteIntent::Escalation => self.chain_index == 0,
            RouteIntent::Fallback => self.chain_index > 0,
        };
        valid_slot && route_binding_valid(self.chain_index, &self.provider, &self.model)
    }
}

// Historical v4 journals guaranteed the bounds but not the intent/index pairing.
fn route_binding_valid(chain_index: u8, provider: &str, model: &str) -> bool {
    chain_index <= MAX_ROUTE_CHAIN_INDEX
        && nonblank(provider)
        && provider.len() <= MAX_ROUTE_REF_BYTES
        && nonblank(model)
        && model.len() <= MAX_ROUTE_REF_BYTES
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerIdentity {
    pub handle: String,
    pub actor: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Pending,
    Ready,
    Running,
    Reported,
    Integrated,
    Verified,
    Failed,
    Retrying,
    Blocked,
    Cancelled,
    Skipped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Running,
    Paused,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Usage {
    Unknown,
    Reported { tokens: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerReport {
    pub attempt: AttemptId,
    pub worker: WorkerIdentity,
    pub artifact: String,
    pub usage: Usage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerExit {
    Completed,
    Failed,
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum TerminalObservation {
    /// The backend has conclusively ruled out a worker for this reservation.
    NoWorker,
    Worker {
        worker: WorkerIdentity,
        outcome: WorkerExit,
    },
}

/// The worktree state observed after a failed attempt.
///
/// A settlement that is not known baseline-clean retains the task's declared
/// write scopes; only [`Self::BaselineRestored`] and [`Self::Unchanged`] release
/// them. Unknown and dirty outcomes are reported, never repaired here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum FailedWorktree {
    /// The assigned checkout was confirmed reverted to its baseline.
    BaselineRestored,
    /// The assigned checkout was inspected and holds no changes.
    Unchanged,
    /// The inspection found changes. Paths are bounded evidence; they are not
    /// a complete diff and are never applied anywhere.
    Dirty { paths: Vec<String> },
    /// The checkout could not be inspected. The state is unknown, not clean.
    Unknown,
}

impl FailedWorktree {
    /// Whether this observation permits releasing the task's write scopes.
    pub fn releases_scopes(&self) -> bool {
        matches!(self, Self::BaselineRestored | Self::Unchanged)
    }
}

/// The selected checkout's Git object format, attested by the runtime.
///
/// It is mandatory at run creation and belongs to the bound checkout, not to
/// the journal. Every artifact fingerprint is checked against it when an
/// integration or verification is recorded and when a checkpoint is restored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObjectFormat {
    Sha1,
    Sha256,
}

impl ObjectFormat {
    /// Digest length in lowercase hexadecimal characters.
    pub const fn hex_len(self) -> usize {
        match self {
            Self::Sha1 => 40,
            Self::Sha256 => 64,
        }
    }
}

/// A full immutable SHA-1 or SHA-256 digest in lowercase hexadecimal.
/// The runtime must resolve and attest the digest; parsing only validates syntax.
///
/// Deserialization and [`Self::parse`] are the legacy checkpoint-v1
/// compatibility path: v1 checkpoints do not store the checkout's object
/// format, so they accept either length. The restored run re-checks every
/// fingerprint against the [`ObjectFormat`] supplied at creation and refuses a
/// mismatch during replay. Call [`Self::parse_bound`] when constructing a new
/// digest and the format is known.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct ArtifactFingerprint(String);

impl ArtifactFingerprint {
    /// Parses a digest without an object-format expectation.
    ///
    /// This is the compatibility path for legacy checkpoint-v1 artifacts; it
    /// accepts either a 40- or 64-character digest. A run is never created
    /// without an [`ObjectFormat`], and every observation is re-checked against
    /// it, so this leniency cannot admit a mismatch into a live run. Prefer
    /// [`Self::parse_bound`] wherever the format is known.
    pub fn parse(value: &str) -> std::result::Result<Self, LifecycleError> {
        validate_fingerprint(value, None)?;
        Ok(Self(value.into()))
    }

    /// Parses a digest that must match a known Git object format.
    pub fn parse_bound(
        value: &str,
        format: ObjectFormat,
    ) -> std::result::Result<Self, LifecycleError> {
        validate_fingerprint(value, Some(format))?;
        Ok(Self(value.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The object format implied by the digest length.
    pub fn format(&self) -> ObjectFormat {
        if self.0.len() == ObjectFormat::Sha1.hex_len() {
            ObjectFormat::Sha1
        } else {
            ObjectFormat::Sha256
        }
    }

    pub fn matches_format(&self, format: ObjectFormat) -> bool {
        self.0.len() == format.hex_len()
    }
}

impl TryFrom<String> for ArtifactFingerprint {
    type Error = LifecycleError;

    fn try_from(value: String) -> Result<Self> {
        validate_fingerprint(&value, None)?;
        Ok(Self(value))
    }
}

fn validate_fingerprint(value: &str, expected: Option<ObjectFormat>) -> Result<()> {
    require(
        matches!(value.len(), 40 | 64)
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')),
        "expected a full lowercase SHA-1 or SHA-256 fingerprint",
    )?;
    if let Some(format) = expected {
        require(
            value.len() == format.hex_len(),
            "fingerprint does not match the bound Git object format",
        )?;
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Integration {
    pub attempt: AttemptId,
    pub candidate: String,
    pub artifact: ArtifactFingerprint,
    pub integrator: String,
    pub evidence: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckOutcome {
    Passed,
    Failed,
    NotRun,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckObservation {
    pub attempt: AttemptId,
    pub artifact: ArtifactFingerprint,
    pub name: String,
    pub runner: String,
    pub outcome: CheckOutcome,
    pub evidence: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewOutcome {
    Accepted,
    Rejected,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewObservation {
    pub attempt: AttemptId,
    pub artifact: ArtifactFingerprint,
    pub reviewer: String,
    pub role: Role,
    pub outcome: ReviewOutcome,
    pub evidence: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verification {
    pub attempt: AttemptId,
    pub checks: Vec<CheckObservation>,
    pub review: ReviewObservation,
}

impl Verification {
    /// Outcomes only. Identity, completeness and freshness are validated by the
    /// journal; this predicate alone never authorizes a state transition.
    pub fn outcomes_passed(&self) -> bool {
        self.review.outcome == ReviewOutcome::Accepted
            && self
                .checks
                .iter()
                .all(|check| check.outcome == CheckOutcome::Passed)
    }
}

/// Replay-derived evidence for one completed, still-open attempt.
pub struct PendingReview<'a> {
    pub reported: Option<&'a str>,
    pub integration: Option<&'a Integration>,
    pub negative_sequence: Option<u64>,
    pub verifications_remaining: u8,
}

/// The run-wide budget ceiling frozen by the first [`Run::approve_budget`].
///
/// The ceiling is a journaled claim, not an attestation: this crate only records
/// and compares it. Figures are integer micro-units and token counts; no currency
/// conversion, rounding or exchange-rate lookup happens here.
///
/// Bounds: `currency` is non-blank and fewer than 32 bytes.
///
/// `unknown_attempts` caps how many attempts may stand with an unknown figure.
/// The count covers open attempts whose latest record is partial as well as
/// attempts closed without a record, and `N` admits a reservation only while
/// fewer than `N` are counted. Filling a partial record with known figures
/// lowers the count and admits reservations again, and a close without a
/// record can push the count to or past `N`. A cap of `0` refuses every
/// reservation once the ceiling is frozen, while an attempt already open can
/// still close and count as unknown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetCeiling {
    /// Non-blank, fewer than 32 bytes, exactly compared byte-for-byte.
    pub currency: String,
    pub cost_micros: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// Exclusive cap on counted unknown attempts: `N` admits reservations
    /// while fewer than `N` are counted, and `0` refuses every reservation
    /// once the ceiling is frozen.
    pub unknown_attempts: u32,
}

/// The approved estimate for one attempt. Every figure is a known, non-negative
/// integer because an estimate has no unknown dimension.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetEstimate {
    pub cost_micros: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// An approval that estimates one open attempt against the run ceiling.
///
/// `attempt` is the open attempt's task identifier: the journal never has two
/// open attempts for one task, so it resolves to exactly one [`AttemptId`] at the
/// time the event is recorded. Approvals are per attempt and never satisfy a
/// task or run approval requirement.
///
/// Bounds: `attempt` is non-blank; `actor` and `evidence` are non-blank and fewer
/// than 96 bytes; the ceiling obeys [`BudgetCeiling`]'s bounds. At most 16
/// approvals may be recorded in a run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetApproval {
    pub ceiling: BudgetCeiling,
    pub attempt: String,
    pub estimate: BudgetEstimate,
    /// Non-blank, fewer than 96 bytes.
    pub actor: String,
    /// Non-blank, fewer than 96 bytes.
    pub evidence: String,
}

/// A recorded, cumulative spend figure for one open attempt.
///
/// Each field is the attempt's total, not a delta. `None` contributes zero to
/// that dimension while the attempt counts against the ceiling's
/// `unknown_attempts` cap; a record with any unknown field is an unknown attempt.
/// A later record may raise a known figure or fill an unknown one, but it may not
/// lower a known figure or replace it with `None`.
///
/// A record replaces the attempt's estimate outright, so an all-unknown record
/// commits zero for every unrecorded dimension and relies on the cap instead: one
/// unknown slot can erase an arbitrarily large approved estimate from the totals.
///
/// Bounds: `attempt` and `currency` are non-blank; `currency` is fewer than 32
/// bytes and must equal the frozen ceiling; `actor` and `evidence` are non-blank
/// and fewer than 96 bytes. At most six records may be recorded per attempt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetRecord {
    pub attempt: String,
    pub currency: String,
    pub cost_micros: Option<u64>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    /// Non-blank, fewer than 96 bytes.
    pub actor: String,
    /// Non-blank, fewer than 96 bytes.
    pub evidence: String,
}

/// Summed budget figures. Recorded and estimated totals are always reported
/// separately; this type never merges them into one spend figure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetTotals {
    pub cost_micros: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// The budget state a run can report.
///
/// `ceiling` is `None` until the first approval freezes it. `recorded` sums each
/// attempt's latest cumulative figure. `estimated` sums the approved estimates of
/// attempts whose figures are not recorded yet. An attempt that closes without a
/// record leaves `estimated`: it commits zero for its unrecorded dimensions and
/// moves into `unknown_attempts`, where the ceiling's cap bounds it. An
/// all-unknown record replaces the estimate the same way, so one unknown slot can
/// erase an arbitrarily large estimate from the totals. `recorded` and
/// `estimated` are never added together. `unknown_attempts` counts attempts whose
/// latest record has at least one unknown figure, including attempts that closed
/// without ever being recorded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetStatus {
    pub ceiling: Option<BudgetCeiling>,
    pub recorded: BudgetTotals,
    pub estimated: BudgetTotals,
    pub unknown_attempts: u32,
}

/// Attestations from authenticated runtime control, adapters or evidence runners.
/// Serde is for the private ledger, not a public command/authentication protocol.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum TrustedAction {
    Approve {
        task: Option<String>,
        approval: String,
        actor: String,
    },
    /// Acknowledge only after atomically committing the reservation.
    ReservationPersisted(Reservation),
    Bind {
        attempt: AttemptId,
        worker: WorkerIdentity,
    },
    SpawnAmbiguous(AttemptId),
    Timeout(AttemptId),
    Terminal {
        attempt: AttemptId,
        observation: TerminalObservation,
    },
    ReconcileActive {
        attempt: AttemptId,
        worker: WorkerIdentity,
    },
    /// The backend identifies a stopped worker for a previously unbound reservation.
    ReconcileStopped {
        attempt: AttemptId,
        worker: WorkerIdentity,
        outcome: WorkerExit,
    },
    Integrate(Integration),
    /// A complete observation can succeed as a ledger write without verifying the task.
    Verify(Verification),
    /// Supersede the latest negative observation for this task and digest.
    /// `supersedes` is its event sequence. Previously negative gates need fresh
    /// evidence references. At most two observations may be recorded per attempt.
    Recheck {
        supersedes: u64,
        reason: String,
        verification: Verification,
    },
    SettleFailure {
        attempt: AttemptId,
        worktree: FailedWorktree,
        evidence: String,
    },
    /// Confirm that a held worktree and its scopes were inspected and may be
    /// released. This records a decision; it does not clean or revert anything.
    /// `inspected` asserts the roots that a clean post-settlement inspection
    /// covered and must be a bounded, non-empty, unique list of
    /// repository-relative evidence paths. Free text alone is refused.
    ReleaseWorktreeHold {
        task: String,
        inspected: Vec<String>,
        evidence: String,
    },
    Retry(String),
    Skip {
        task: String,
        evidence: String,
    },
    ChangeMode(Mode),
    Pause,
    Resume,
    Cancel,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum EventKind {
    Reserved(Reservation),
    Trusted(TrustedAction),
    WorkerReported(WorkerReport),
    RecoveryStarted,
    /// Budget accounting only. It is not a [`TrustedAction`], grants no
    /// dispatch or approval authority and cannot be recorded by
    /// [`ArchivedRun`].
    BudgetApproved(BudgetApproval),
    /// Budget accounting only, with the same limits as
    /// [`Self::BudgetApproved`].
    BudgetRecorded(BudgetRecord),
    /// Opt-in version 4 routing state. Not a [`TrustedAction`]: only
    /// [`Run::activate_routing`] and [`Run::reserve_routed`] append it.
    Routing(RoutingEvent),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub sequence: u64,
    pub kind: EventKind,
}

/// Private storage DTO. Rebuild a live run with [`Run::restore`]; loading this
/// value alone does not validate the journal or confer dispatch authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    version: u32,
    context: RunContext,
    plan: Plan,
    events: Vec<Event>,
}

/// Read-only inspection of a stored checkpoint.
///
/// These borrows answer what was recorded; they neither validate the journal nor
/// confer authority. Use [`ArchivedRun::replay_readonly`] to check the journal
/// against the state machine, and [`Run::restore`] to resume.
impl Checkpoint {
    /// The schema version the journal was written with.
    pub fn version(&self) -> u32 {
        self.version
    }

    /// The run context recorded in the journal. It is the journal's claim about
    /// its backend and checkout, not an attestation of either.
    pub fn context(&self) -> &RunContext {
        &self.context
    }

    /// The plan the journal was admitted under, before revalidation.
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// The recorded event journal, in stored order.
    pub fn events(&self) -> &[Event] {
        &self.events
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LifecycleError(&'static str);

impl LifecycleError {
    /// The stable refusal code this error carries.
    pub fn code(&self) -> &'static str {
        self.0
    }

    /// Refusal returned when a live checkout binding is presented to the
    /// archived replay path.
    ///
    /// Archived inspection has no runtime attestation of a backend or checkout
    /// to compare the journal against, so it cannot verify that binding and does
    /// not claim to. A caller that holds one resumes through [`Run::restore`],
    /// which verifies it and applies the recovery fence; accepting the
    /// observation here would either skip the comparison or hand out resumed
    /// authority from a read-only entry point.
    pub const LIVE_CHECKOUT_UNVERIFIED: Self =
        Self("archived replay cannot verify the live checkout binding");

    /// The approval is malformed, duplicates an attempt, or would exceed the
    /// sixteen-approval bound.
    pub const BUDGET_APPROVAL_INVALID: Self = Self("budget_approval_invalid");
    /// The approval does not name an attempt the journal has open.
    pub const BUDGET_ATTEMPT_UNKNOWN: Self = Self("budget_attempt_unknown");
    /// The first approval already froze a different ceiling.
    pub const BUDGET_CEILING_FROZEN: Self = Self("budget_ceiling_frozen");
    /// No approval has frozen a ceiling yet.
    pub const BUDGET_CEILING_MISSING: Self = Self("budget_ceiling_missing");
    /// The record names a currency other than the frozen ceiling's.
    pub const BUDGET_CURRENCY_MISMATCH: Self = Self("budget_currency_mismatch");
    /// The record is malformed or would exceed the six-record bound.
    pub const BUDGET_RECORD_INVALID: Self = Self("budget_record_invalid");
    /// The record would lower a known figure or replace it with `None`.
    pub const BUDGET_RECORD_CONTRADICTION: Self = Self("budget_record_contradiction");
    /// `reserve` is refused because a frozen ceiling or its unknown-attempt cap
    /// is exhausted.
    pub const BUDGET_EXHAUSTED: Self = Self("budget_exhausted");
    /// The activation payload is malformed or its plan digest does not match
    /// the run's validated plan.
    pub const ROUTING_ACTIVATION_INVALID: Self = Self("routing_activation_invalid");
    /// A routing policy is already active for this run.
    pub const ROUTING_ACTIVATION_REPEATED: Self = Self("routing_activation_repeated");
    /// Routing can only be activated before the first dispatch and outside a
    /// recovery fence.
    pub const ROUTING_ACTIVATION_LATE: Self = Self("routing_activation_late");
    /// A plain reservation is refused once routing is active; use a routed
    /// reservation.
    pub const ROUTING_REQUIRED: Self = Self("routing_required");
    /// A routed reservation needs an active routing policy first.
    pub const ROUTING_ACTIVATION_REQUIRED: Self = Self("routing_activation_required");
    /// The route binding is blank, over-long or names an out-of-range index.
    pub const ROUTING_BINDING_INVALID: Self = Self("routing_binding_invalid");
    /// A routing event appears in a journal version that cannot carry it.
    pub const ROUTING_EVENTS_REQUIRE_VERSION: Self =
        Self("routing_events_require_checkpoint_version_four");
    /// The routed journal is inconsistent: a reservation lacks its marker, a
    /// marker names another policy, or an activation is missing at version 4.
    pub const ROUTING_MISMATCH: Self = Self("routing_mismatch");
    /// A version 4 journal contains no activation event.
    pub const ROUTING_JOURNAL_INVALID: Self = Self("routing_journal_invalid");
}

impl fmt::Display for LifecycleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for LifecycleError {}

type Result<T> = std::result::Result<T, LifecycleError>;

#[derive(Debug)]
struct Progress {
    state: TaskState,
    attempts: u8,
}

#[derive(Debug)]
struct OpenAttempt {
    reservation: Reservation,
    persisted: bool,
    ambiguous: bool,
    timed_out: bool,
    /// A committed `ReconcileActive` cleared this attempt's fence, so the
    /// capacity credit for that write is spent. A new recovery fence or a
    /// second ambiguous spawn needs a fresh credit and clears this again.
    reconciled: bool,
    worker: Option<WorkerIdentity>,
    terminal: Option<TerminalObservation>,
    reported: Option<String>,
    integration: Option<Integration>,
    verification_count: u8,
}

pub(crate) struct OpenAttemptView<'a> {
    pub reservation: &'a Reservation,
    pub terminal: bool,
    pub bound: bool,
    pub ambiguous: bool,
    pub reconciled: bool,
    pub timed_out: bool,
    pub reported: bool,
    pub integrated: bool,
    pub checks: &'a [String],
    pub verifications_remaining: u8,
}

/// A failed attempt's frozen scope region.
///
/// It retains the task's declared writes, its declared reads and the observed
/// dirty paths, because the failure means none of them can be treated as
/// settled. `Unknown` has no observation to trust at all, so it freezes every
/// write.
#[derive(Debug)]
struct WorktreeHold {
    outcome: FailedWorktree,
    writes: Vec<String>,
    reads: Vec<String>,
    dirty: Vec<String>,
}

impl WorktreeHold {
    /// Paths this hold owns: declared writes plus observed dirty paths.
    fn frozen(&self) -> impl Iterator<Item = &String> {
        self.writes.iter().chain(&self.dirty)
    }

    /// Whether `task` may not be dispatched while this hold is in force.
    ///
    /// A candidate write or read conflicts with any frozen path
    /// ([`Self::frozen`]: declared writes plus observed dirty paths), because
    /// touching untrusted content there could capture or disturb it. A
    /// candidate write also conflicts with any path the failed task only read.
    /// Reads of a held read are admitted: the hold does not own that content.
    /// The whole-root sentence applies unchanged through [`scopes_overlap`], so
    /// a held read of `.` blocks every write.
    fn blocks(&self, task: &Task) -> bool {
        if matches!(self.outcome, FailedWorktree::Unknown) {
            // With no trustworthy tree observation, no declared write can be
            // proven safe. Read-only candidates stay admissible.
            return !task.writes.is_empty();
        }
        let writes_over_frozen = task
            .writes
            .iter()
            .any(|scope| self.frozen().any(|held| scopes_overlap(held, scope)));
        let writes_over_reads = task
            .writes
            .iter()
            .any(|scope| self.reads.iter().any(|held| scopes_overlap(held, scope)));
        let reads_over_frozen = task
            .reads
            .iter()
            .any(|scope| self.frozen().any(|held| scopes_overlap(held, scope)));
        writes_over_frozen || writes_over_reads || reads_over_frozen
    }
}

/// One attempt's cumulative budget accounting, keyed by its full identity so a
/// retry starts from a clean estimate instead of inheriting an earlier record.
#[derive(Debug)]
struct BudgetAttempt {
    /// Set by an approval; `None` when a record arrived before any approval.
    estimate: Option<BudgetEstimate>,
    /// The latest cumulative record. Records replace, they do not add.
    recorded: Option<BudgetFigures>,
    records: u8,
}

#[derive(Clone, Copy, Debug)]
struct BudgetFigures {
    cost_micros: Option<u64>,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
}

impl BudgetFigures {
    fn refines(self, next: Self) -> bool {
        refines(self.cost_micros, next.cost_micros)
            && refines(self.input_tokens, next.input_tokens)
            && refines(self.output_tokens, next.output_tokens)
    }
}

fn refines(previous: Option<u64>, next: Option<u64>) -> bool {
    previous.is_none_or(|before| next.is_some_and(|after| after >= before))
}

/// The active compiled policy for a routed run.
#[derive(Debug)]
struct ActiveRouting {
    policy_digest: String,
}

#[derive(Debug)]
pub struct Run {
    plan: ValidatedPlan,
    context: RunContext,
    mode: Mode,
    state: RunState,
    /// The schema this journal is written with. It starts at 3 and only an
    /// activation moves it to 4; replay adopts the stored version.
    schema: u32,
    /// `Some` once a routing activation was recorded.
    routing: Option<ActiveRouting>,
    /// A routed reservation recorded its `Reserved` event but its route marker
    /// has not been seen yet. Only a transient replay window: a checkpoint is
    /// written after the pair.
    routed_pending: Option<Reservation>,
    tasks: BTreeMap<String, Progress>,
    approvals: BTreeSet<(Option<String>, String)>,
    open: BTreeMap<String, OpenAttempt>,
    holds: BTreeMap<String, WorktreeHold>,
    handles: BTreeSet<String>,
    reconcile: BTreeSet<AttemptId>,
    last_negative: BTreeMap<(String, ArtifactFingerprint), u64>,
    budget_ceiling: Option<BudgetCeiling>,
    budgets: BTreeMap<AttemptId, BudgetAttempt>,
    budget_approvals: u8,
    object_format: ObjectFormat,
    dispatches: usize,
    events: Vec<Event>,
}

impl Run {
    /// `object_format` is the selected checkout's Git object format. It is
    /// mandatory: a run never silently accepts either digest length.
    pub fn new(
        plan: ValidatedPlan,
        context: RunContext,
        object_format: ObjectFormat,
    ) -> Result<Self> {
        require(
            [&context.run_id, &context.backend, &context.worktree]
                .into_iter()
                .all(|item| nonblank(item))
                && plan
                    .plan()
                    .run_id
                    .as_ref()
                    .is_none_or(|id| id == &context.run_id),
            "invalid run context",
        )?;
        let tasks = plan
            .plan()
            .tasks
            .iter()
            .map(|t| {
                (
                    t.id.clone(),
                    Progress {
                        state: TaskState::Pending,
                        attempts: 0,
                    },
                )
            })
            .collect();
        Ok(Self {
            mode: plan.plan().mode,
            plan,
            context,
            schema: CHECKPOINT_VERSION,
            routing: None,
            routed_pending: None,
            tasks,
            state: RunState::Running,
            approvals: BTreeSet::new(),
            open: BTreeMap::new(),
            holds: BTreeMap::new(),
            handles: BTreeSet::new(),
            reconcile: BTreeSet::new(),
            last_negative: BTreeMap::new(),
            budget_ceiling: None,
            budgets: BTreeMap::new(),
            budget_approvals: 0,
            object_format,
            dispatches: 0,
            events: Vec::new(),
        })
    }

    pub fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            // The stored version is 3 until the run opts into routing; the
            // activation itself is what makes this journal a version 4 one.
            version: if self.routing.is_some() {
                ROUTING_CHECKPOINT_VERSION
            } else {
                self.schema
            },
            context: self.context.clone(),
            plan: self.plan.plan().clone(),
            events: self.events.clone(),
        }
    }

    /// `observed` must come from the runtime after checking backend identity and
    /// worktree state; do not copy it out of the checkpoint. `object_format`
    /// must be the format the runtime attests for the selected checkout; the
    /// journal itself does not carry it. The caller must commit the recovery
    /// fence and reconciliation events before redispatch.
    pub fn restore(
        checkpoint: Checkpoint,
        observed: RunContext,
        object_format: ObjectFormat,
    ) -> Result<Self> {
        let mut run = Self::replay(checkpoint, observed, object_format)?;
        run.start_recovery()?;
        Ok(run)
    }

    pub(crate) fn replay(
        checkpoint: Checkpoint,
        observed: RunContext,
        object_format: ObjectFormat,
    ) -> Result<Self> {
        let Checkpoint {
            version,
            context,
            plan,
            events,
        } = checkpoint;
        require(
            version == CHECKPOINT_VERSION || version == ROUTING_CHECKPOINT_VERSION,
            "unsupported lifecycle checkpoint version",
        )?;
        require(context == observed, "recovery context mismatch")?;
        Self::rebuild(context, plan, events, object_format, version)
    }

    /// Rebuild the state machine from the journal alone. The caller has already
    /// checked the version and, on the resumable path, the attested context.
    /// Nothing here may append an event: the journal is the only input, and the
    /// recovery fence belongs to [`Self::restore`].
    fn rebuild(
        context: RunContext,
        plan: Plan,
        events: Vec<Event>,
        object_format: ObjectFormat,
        version: u32,
    ) -> Result<Self> {
        let plan =
            ValidatedPlan::new(plan).map_err(|_| LifecycleError("invalid checkpoint plan"))?;
        let mut run = Self::new(plan, context, object_format)?;
        run.schema = version;
        // A version 3 journal predates routing state entirely, so it may not
        // smuggle a routing event past the version check and flip itself to 4
        // during replay. Version 4 may carry them; their own ordering rules
        // run in `record_routing`.
        require_lifecycle(
            version == ROUTING_CHECKPOINT_VERSION
                || !events
                    .iter()
                    .any(|event| matches!(event.kind, EventKind::Routing(_))),
            LifecycleError::ROUTING_EVENTS_REQUIRE_VERSION,
        )?;
        for event in events {
            run.record(event)?;
        }
        run.finish_replay()?;
        Ok(run)
    }

    /// Refuse a journal that ended inside a routed transaction or, at version
    /// 4, without the activation that justified the version.
    fn finish_replay(&self) -> Result<()> {
        require_lifecycle(
            self.routed_pending.is_none(),
            LifecycleError::ROUTING_MISMATCH,
        )?;
        if self.schema == ROUTING_CHECKPOINT_VERSION {
            require_lifecycle(
                self.routing.is_some(),
                LifecycleError::ROUTING_JOURNAL_INVALID,
            )?;
        }
        Ok(())
    }

    pub(crate) fn start_recovery(&mut self) -> Result<()> {
        let needs_fence = self.open.values().any(|attempt| {
            attempt.terminal.is_none() && !self.reconcile.contains(&attempt.reservation.attempt)
        });
        if needs_fence {
            self.append(EventKind::RecoveryStarted)?;
        }
        Ok(())
    }

    pub(crate) fn open_attempts(&self) -> impl Iterator<Item = OpenAttemptView<'_>> {
        self.plan.plan().tasks.iter().filter_map(|task| {
            let attempt = self.open.get(&task.id)?;
            Some(OpenAttemptView {
                reservation: &attempt.reservation,
                terminal: attempt.terminal.is_some(),
                bound: attempt.worker.is_some(),
                ambiguous: attempt.ambiguous,
                reconciled: attempt.reconciled,
                timed_out: attempt.timed_out,
                reported: attempt.reported.is_some(),
                integrated: attempt.integration.is_some(),
                checks: &task.checks,
                verifications_remaining: MAX_VERIFICATIONS_PER_ATTEMPT - attempt.verification_count,
            })
        })
    }

    pub fn events(&self) -> &[Event] {
        &self.events
    }

    pub fn state(&self, task: &str) -> Result<TaskState> {
        let progress = self.progress(task)?;
        if progress.state != TaskState::Pending {
            return Ok(progress.state);
        }
        let specs = &self.plan.plan().tasks;
        let mut pending = vec![self.spec(task)?];
        let mut seen = BTreeSet::new();
        let mut ready = true;
        while let Some(spec) = pending.pop() {
            if !seen.insert(&spec.id) {
                continue;
            }
            for dep in &spec.depends_on {
                match self.tasks[dep].state {
                    TaskState::Verified => {}
                    TaskState::Failed | TaskState::Cancelled | TaskState::Skipped => {
                        return Ok(TaskState::Blocked);
                    }
                    _ => {
                        ready = false;
                        if let Some(prerequisite) = specs.iter().find(|t| &t.id == dep) {
                            pending.push(prerequisite);
                        }
                    }
                }
            }
        }
        Ok(if ready {
            TaskState::Ready
        } else {
            TaskState::Pending
        })
    }

    pub fn run_state(&self) -> RunState {
        self.state
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The validated plan this run was admitted under.
    pub fn validated_plan(&self) -> &ValidatedPlan {
        &self.plan
    }

    /// The active compiled policy digest, once routing was activated.
    pub fn routing_policy_digest(&self) -> Option<&str> {
        self.routing
            .as_ref()
            .map(|routing| routing.policy_digest.as_str())
    }

    pub fn dispatches(&self) -> usize {
        self.dispatches
    }

    pub fn occupied_slots(&self) -> usize {
        self.open.len()
    }

    /// Identity for preflighting a host envelope. Only a committed reservation
    /// at the snapshot revision authorizes submission.
    pub fn next_attempt(&self, task: &str) -> Result<AttemptId> {
        let attempts = self.progress(task)?.attempts;
        require(attempts < MAX_ATTEMPTS, "attempt limit reached")?;
        Ok(AttemptId {
            run_id: self.context.run_id.clone(),
            task: task.into(),
            number: attempts + 1,
        })
    }

    /// An observed worker exit awaiting disposition, not a verified result.
    pub fn pending_exit(&self, task: &str) -> Option<(&AttemptId, WorkerExit)> {
        let open = self.open.get(task)?;
        match open.terminal.as_ref()? {
            TerminalObservation::Worker { outcome, .. } => {
                Some((&open.reservation.attempt, *outcome))
            }
            TerminalObservation::NoWorker => None,
        }
    }

    /// Negative observations follow a task and digest across retries.
    pub fn pending_review(&self, id: &AttemptId) -> Option<PendingReview<'_>> {
        let attempt = self.attempt(id).ok()?;
        if !completed(attempt) {
            return None;
        }
        let integration = attempt.integration.as_ref();
        Some(PendingReview {
            reported: attempt.reported.as_deref(),
            integration,
            negative_sequence: integration.and_then(|item| {
                self.last_negative
                    .get(&(id.task.clone(), item.artifact.clone()))
                    .copied()
            }),
            verifications_remaining: MAX_VERIFICATIONS_PER_ATTEMPT - attempt.verification_count,
        })
    }

    pub fn unreconciled(&self) -> &BTreeSet<AttemptId> {
        &self.reconcile
    }

    /// The failure settlement outcome that retains this task's frozen region.
    /// While a hold exists the task cannot be retried and any candidate that
    /// conflicts with the declared writes, declared reads or observed dirty
    /// paths is excluded from the next ready batch until
    /// [`TrustedAction::ReleaseWorktreeHold`] records a structured clean
    /// inspection. An `Unknown` settlement blocks every candidate that declares
    /// a write.
    pub fn worktree_hold(&self, task: &str) -> Option<&FailedWorktree> {
        self.holds.get(task).map(|hold| &hold.outcome)
    }

    /// Tasks whose scopes are still frozen by a worktree hold.
    pub(crate) fn held_tasks(&self) -> impl Iterator<Item = &str> {
        self.holds.keys().map(String::as_str)
    }

    /// Whether an approval has frozen the run ceiling. The runtime reserves no
    /// budget capacity before that: nothing can be recorded without a ceiling.
    pub(crate) fn budget_frozen(&self) -> bool {
        self.budget_ceiling.is_some()
    }

    /// Records written for this attempt and whether it already carries an
    /// approval. The runtime reserves one record credit for each remaining write
    /// and one approval credit for an open attempt that has no approval yet.
    pub(crate) fn budget_credits(&self, attempt: &AttemptId) -> (u8, bool) {
        match self.budgets.get(attempt) {
            Some(budget) => (budget.records, budget.estimate.is_some()),
            None => (0, false),
        }
    }

    /// Approvals recorded in the run, against [`MAX_BUDGET_APPROVALS`].
    pub(crate) fn budget_approval_count(&self) -> u8 {
        self.budget_approvals
    }

    /// The Git object format bound at creation.
    pub fn object_format(&self) -> ObjectFormat {
        self.object_format
    }

    /// The run context this run was created or replayed with.
    pub fn context(&self) -> &RunContext {
        &self.context
    }

    /// The next batch under the shared plan scheduler and current run policy.
    pub fn ready(&self) -> Vec<&str> {
        if self.can_dispatch().is_err() {
            return Vec::new();
        }
        let plan = self.plan.plan();
        if !self.approved(None, &plan.approvals) {
            return Vec::new();
        }
        let verified: Vec<_> = self
            .tasks
            .iter()
            .filter(|(_, p)| p.state == TaskState::Verified)
            .map(|(id, _)| id.as_str())
            .collect();
        let eligible: Vec<_> = plan
            .tasks
            .iter()
            .filter(|task| {
                let p = &self.tasks[&task.id];
                matches!(p.state, TaskState::Pending | TaskState::Retrying)
                    && p.attempts < MAX_ATTEMPTS
                    && self.approved(Some(&task.id), &task.approvals)
                    && !self.held_scope_conflict(task)
            })
            .map(|t| t.id.as_str())
            .collect();
        let active: Vec<_> = self.open.keys().map(String::as_str).collect();
        let (parallel, budget) = self.limits(self.mode);
        self.plan.ready(
            &verified,
            &active,
            &eligible,
            parallel.saturating_sub(self.open.len()),
            budget.saturating_sub(self.dispatches),
        )
    }

    /// Reserve work from the next batch. The host must not spawn from this result;
    /// it first needs an acknowledgement of the durable checkpoint commit.
    ///
    /// Task, cancellation and readiness validation run first, so an exhausted
    /// ceiling never masks their diagnostics; the budget gate still refuses
    /// before any dispatch, slot or journal change.
    pub fn reserve(&mut self, task: &str) -> Result<Reservation> {
        let attempt = self.next_attempt(task)?;
        require_lifecycle(self.routing.is_none(), LifecycleError::ROUTING_REQUIRED)?;
        require(
            self.ready().contains(&task),
            "task is not in the next ready batch",
        )?;
        self.check_budget_exhaustion()?;
        let reservation = Reservation {
            attempt,
            sequence: self.next_sequence(),
        };
        self.append(EventKind::Reserved(reservation.clone()))?;
        Ok(reservation)
    }

    /// Activate one compiled routing policy for this run, before any dispatch.
    ///
    /// This opts the journal into version 4. The plan digest is recomputed from
    /// the validated plan, so an activation cannot name a policy compiled for a
    /// different plan. A run activates once; a later activation, a routed
    /// journal without one, and a version 3 journal carrying routing events are
    /// all refused on replay. Activation itself launches nothing.
    pub fn activate_routing(&mut self, activation: RoutingActivation) -> Result<()> {
        require_lifecycle(
            self.schema == CHECKPOINT_VERSION,
            LifecycleError::ROUTING_ACTIVATION_REPEATED,
        )?;
        require_lifecycle(
            self.routing.is_none(),
            LifecycleError::ROUTING_ACTIVATION_REPEATED,
        )?;
        require_lifecycle(
            self.dispatches == 0 && self.open.is_empty() && self.reconcile.is_empty(),
            LifecycleError::ROUTING_ACTIVATION_LATE,
        )?;
        self.validate_activation(&activation)?;
        self.append(EventKind::Routing(RoutingEvent::Activated(activation)))?;
        Ok(())
    }

    /// Reserve a task under the active routing policy and record the exact
    /// route in the same transaction as the reservation.
    ///
    /// The route marker is not authority to spawn: the caller still needs the
    /// ordinary [`TrustedAction::ReservationPersisted`] acknowledgement, and a
    /// live host still has to prove which model actually served the work. The
    /// binding is recorded as given; this method does not check it against the
    /// compiled artifact, only that its shape and the active digest match.
    pub fn reserve_routed(&mut self, task: &str, binding: RouteBinding) -> Result<Reservation> {
        let policy_digest = self
            .routing
            .as_ref()
            .ok_or(LifecycleError::ROUTING_ACTIVATION_REQUIRED)?
            .policy_digest
            .clone();
        require_lifecycle(binding.is_valid(), LifecycleError::ROUTING_BINDING_INVALID)?;
        let attempt = self.next_attempt(task)?;
        require(
            self.ready().contains(&task),
            "task is not in the next ready batch",
        )?;
        self.check_budget_exhaustion()?;
        let reservation = Reservation {
            attempt,
            sequence: self.next_sequence(),
        };
        self.append(EventKind::Reserved(reservation.clone()))?;
        self.append(EventKind::Routing(RoutingEvent::Reserved(
            RoutedReservation {
                reservation: reservation.clone(),
                policy_digest,
                intent: binding.intent,
                chain_index: binding.chain_index,
                provider: binding.provider,
                model: binding.model,
            },
        )))?;
        Ok(reservation)
    }

    fn validate_activation(&self, activation: &RoutingActivation) -> Result<()> {
        require_lifecycle(
            digest_hex(&activation.policy_digest),
            LifecycleError::ROUTING_ACTIVATION_INVALID,
        )?;
        require_lifecycle(
            digest_hex(&activation.plan_digest)
                && crate::routing::compile::plan_digest(&self.plan)
                    .is_ok_and(|digest| digest == activation.plan_digest),
            LifecycleError::ROUTING_ACTIVATION_INVALID,
        )?;
        require_lifecycle(
            nonblank(&activation.actor) && activation.actor.len() < MAX_ROUTE_ACTOR_BYTES,
            LifecycleError::ROUTING_ACTIVATION_INVALID,
        )?;
        require_lifecycle(
            nonblank(&activation.evidence) && activation.evidence.len() <= MAX_ROUTE_EVIDENCE_BYTES,
            LifecycleError::ROUTING_ACTIVATION_INVALID,
        )
    }

    fn record_routing(&mut self, event: &RoutingEvent) -> Result<()> {
        match event {
            RoutingEvent::Activated(activation) => {
                require_lifecycle(
                    self.routing.is_none(),
                    LifecycleError::ROUTING_ACTIVATION_REPEATED,
                )?;
                require_lifecycle(
                    self.dispatches == 0 && self.open.is_empty() && self.reconcile.is_empty(),
                    LifecycleError::ROUTING_ACTIVATION_LATE,
                )?;
                self.validate_activation(activation)?;
                self.routing = Some(ActiveRouting {
                    policy_digest: activation.policy_digest.clone(),
                });
            }
            RoutingEvent::Reserved(routed) => {
                let active = self
                    .routing
                    .as_ref()
                    .ok_or(LifecycleError::ROUTING_MISMATCH)?;
                require_lifecycle(
                    routed.policy_digest == active.policy_digest,
                    LifecycleError::ROUTING_MISMATCH,
                )?;
                require_lifecycle(
                    self.routed_pending.as_ref() == Some(&routed.reservation),
                    LifecycleError::ROUTING_MISMATCH,
                )?;
                require_lifecycle(
                    route_binding_valid(routed.chain_index, &routed.provider, &routed.model),
                    LifecycleError::ROUTING_BINDING_INVALID,
                )?;
                self.routed_pending = None;
            }
        }
        Ok(())
    }

    pub fn apply_trusted(&mut self, action: TrustedAction) -> Result<()> {
        self.append(EventKind::Trusted(action))
    }

    /// Record worker claims without giving them authority to settle a host
    /// attempt, integrate its artifact or satisfy the independent checks.
    /// The adapter must independently authenticate `observed`; do not use
    /// identity claims from the worker payload to construct it.
    pub fn report(&mut self, observed: &WorkerIdentity, report: WorkerReport) -> Result<()> {
        require(
            observed == &report.worker,
            "report sender identity mismatch",
        )?;
        self.append(EventKind::WorkerReported(report))
    }

    /// Record a budget approval for an open attempt and freeze the run ceiling.
    ///
    /// The first approval freezes [`BudgetCeiling`]; every later approval must
    /// repeat it exactly. An approval is accounting only: it does not satisfy a
    /// task or run approval requirement and it does not authorize dispatch.
    /// Approving an attempt the journal has not opened is refused, as is a
    /// duplicate approval for the same attempt and the seventeenth approval.
    pub fn approve_budget(&mut self, approval: BudgetApproval) -> Result<()> {
        self.append(EventKind::BudgetApproved(approval))
    }

    /// Record one attempt's cumulative spend. A `None` figure contributes zero to
    /// that dimension while the attempt counts against the ceiling's
    /// `unknown_attempts` cap.
    ///
    /// Refused without a frozen ceiling, for an attempt that is not open, for a
    /// currency that differs from the ceiling, for a malformed or over-limit
    /// record, and for a record that would lower a known figure or turn it back
    /// into an unknown one.
    pub fn record_budget(&mut self, record: BudgetRecord) -> Result<()> {
        self.append(EventKind::BudgetRecorded(record))
    }

    /// The frozen ceiling, separate recorded and estimated totals, and the count
    /// of attempts whose latest record is partially unknown, including attempts
    /// that closed without a record.
    pub fn budget_status(&self) -> BudgetStatus {
        let mut status = BudgetStatus {
            ceiling: self.budget_ceiling.clone(),
            recorded: BudgetTotals::default(),
            estimated: BudgetTotals::default(),
            unknown_attempts: 0,
        };
        for budget in self.budgets.values() {
            if let Some(figures) = budget.recorded {
                status.recorded.cost_micros = status
                    .recorded
                    .cost_micros
                    .saturating_add(figures.cost_micros.unwrap_or(0));
                status.recorded.input_tokens = status
                    .recorded
                    .input_tokens
                    .saturating_add(figures.input_tokens.unwrap_or(0));
                status.recorded.output_tokens = status
                    .recorded
                    .output_tokens
                    .saturating_add(figures.output_tokens.unwrap_or(0));
                if figures.cost_micros.is_none()
                    || figures.input_tokens.is_none()
                    || figures.output_tokens.is_none()
                {
                    status.unknown_attempts = status.unknown_attempts.saturating_add(1);
                }
            } else if let Some(estimate) = budget.estimate {
                status.estimated.cost_micros = status
                    .estimated
                    .cost_micros
                    .saturating_add(estimate.cost_micros);
                status.estimated.input_tokens = status
                    .estimated
                    .input_tokens
                    .saturating_add(estimate.input_tokens);
                status.estimated.output_tokens = status
                    .estimated
                    .output_tokens
                    .saturating_add(estimate.output_tokens);
            }
        }
        status
    }

    fn next_sequence(&self) -> u64 {
        self.events.len() as u64 + 1
    }

    fn append(&mut self, kind: EventKind) -> Result<()> {
        self.record(Event {
            sequence: self.next_sequence(),
            kind,
        })
    }

    fn record(&mut self, event: Event) -> Result<()> {
        require(event.sequence == self.next_sequence(), "out-of-order event")?;
        // A routed reservation and its route marker are one transaction. Any
        // event between them would leave a reservation whose route cannot be
        // recovered, so replay refuses before dispatching on the kind.
        require_lifecycle(
            self.routed_pending.is_none()
                || matches!(event.kind, EventKind::Routing(RoutingEvent::Reserved(_))),
            LifecycleError::ROUTING_MISMATCH,
        )?;
        match &event.kind {
            EventKind::Reserved(reservation) => self.record_reservation(reservation)?,
            EventKind::Trusted(action) => self.record_trusted(action)?,
            EventKind::WorkerReported(report) => self.record_report(report)?,
            EventKind::RecoveryStarted => {
                self.reconcile = self
                    .open
                    .values()
                    .filter(|attempt| attempt.terminal.is_none())
                    .map(|attempt| attempt.reservation.attempt.clone())
                    .collect();
                // A fence means every attempt it covers needs its
                // reconciliation credit again, including one reconciled
                // before an earlier crash.
                for attempt in self.open.values_mut() {
                    if attempt.terminal.is_none() {
                        attempt.reconciled = false;
                    }
                }
            }
            EventKind::BudgetApproved(approval) => self.record_budget_approval(approval)?,
            EventKind::BudgetRecorded(record) => self.record_budget_record(record)?,
            EventKind::Routing(event) => self.record_routing(event)?,
        }
        self.events.push(event);
        Ok(())
    }

    fn record_reservation(&mut self, reservation: &Reservation) -> Result<()> {
        let id = &reservation.attempt;
        let progress = self.progress(&id.task)?;
        require(
            id.run_id == self.context.run_id
                && id.number == progress.attempts + 1
                && reservation.sequence == self.next_sequence(),
            "invalid reservation identity",
        )?;
        require(
            self.ready().contains(&id.task.as_str()),
            "task is not in the next ready batch",
        )?;

        let progress = self.progress_mut(&id.task);
        progress.attempts = id.number;
        progress.state = TaskState::Ready;
        self.dispatches += 1;
        if self.routing.is_some() {
            self.routed_pending = Some(reservation.clone());
        }
        self.open.insert(
            id.task.clone(),
            OpenAttempt {
                reservation: reservation.clone(),
                persisted: false,
                ambiguous: false,
                timed_out: false,
                reconciled: false,
                worker: None,
                terminal: None,
                reported: None,
                integration: None,
                verification_count: 0,
            },
        );
        Ok(())
    }

    fn record_trusted(&mut self, action: &TrustedAction) -> Result<()> {
        match action {
            TrustedAction::Approve {
                task,
                approval,
                actor,
            } => {
                let required = match task {
                    Some(task) => &self.spec(task)?.approvals,
                    None => &self.plan.plan().approvals,
                };
                require(
                    self.state != RunState::Cancelled
                        && nonblank(actor)
                        && required.contains(approval),
                    "invalid approval",
                )?;
                require(
                    self.approvals.insert((task.clone(), approval.clone())),
                    "approval already recorded",
                )
            }
            TrustedAction::ReservationPersisted(reservation) => {
                self.can_dispatch()?;
                let attempt = self.attempt_mut(&reservation.attempt)?;
                require(
                    attempt.reservation == *reservation
                        && !attempt.persisted
                        && attempt.terminal.is_none(),
                    "invalid persistence acknowledgement",
                )?;
                attempt.persisted = true;
                Ok(())
            }
            TrustedAction::Bind { attempt, worker } => {
                let open = self.attempt(attempt)?;
                require(
                    open.persisted && !self.reconcile.contains(attempt),
                    "reservation not persisted or not reconciled",
                )?;
                self.bind(attempt, worker)
            }
            TrustedAction::SpawnAmbiguous(id) => {
                let attempt = self.attempt_mut(id)?;
                require(
                    attempt.persisted
                        && attempt.worker.is_none()
                        && attempt.terminal.is_none()
                        && !attempt.ambiguous,
                    "attempt has no unsettled spawn",
                )?;
                attempt.ambiguous = true;
                // A second unsettled spawn needs a reconciliation credit of
                // its own, even if an earlier fence was already cleared.
                attempt.reconciled = false;
                Ok(())
            }
            TrustedAction::Timeout(id) => {
                let attempt = self.attempt_mut(id)?;
                require(
                    attempt.persisted && attempt.terminal.is_none() && !attempt.timed_out,
                    "attempt cannot time out",
                )?;
                attempt.timed_out = true;
                Ok(())
            }
            TrustedAction::Terminal {
                attempt,
                observation,
            } => self.record_terminal(attempt, observation),
            TrustedAction::ReconcileActive { attempt, worker } => {
                require(
                    self.reconcile.contains(attempt) || self.attempt(attempt)?.ambiguous,
                    "attempt does not need reconciliation",
                )?;
                match &self.attempt(attempt)?.worker {
                    Some(bound) => require(worker == bound, "worker identity mismatch")?,
                    None => self.bind(attempt, worker)?,
                }
                self.reconcile.remove(attempt);
                self.attempt_mut(attempt)?.reconciled = true;
                Ok(())
            }
            TrustedAction::ReconcileStopped {
                attempt,
                worker,
                outcome,
            } => {
                require(
                    self.reconcile.contains(attempt) || self.attempt(attempt)?.ambiguous,
                    "attempt does not need reconciliation",
                )?;
                self.bind(attempt, worker)?;
                self.record_terminal(
                    attempt,
                    &TerminalObservation::Worker {
                        worker: worker.clone(),
                        outcome: *outcome,
                    },
                )
            }
            TrustedAction::Integrate(integration) => self.record_integration(integration),
            TrustedAction::Verify(verification) => self.record_verification(verification, None),
            TrustedAction::Recheck {
                supersedes,
                reason,
                verification,
            } => {
                require(verification_field(reason), "invalid recheck reason")?;
                self.record_verification(verification, Some(*supersedes))
            }
            TrustedAction::SettleFailure {
                attempt,
                worktree,
                evidence,
            } => {
                require(
                    self.attempt(attempt)?.terminal.is_some() && nonblank(evidence),
                    "terminal and worktree observations required",
                )?;
                require(
                    match worktree {
                        FailedWorktree::Dirty { paths } => bounded_paths(paths),
                        FailedWorktree::BaselineRestored
                        | FailedWorktree::Unchanged
                        | FailedWorktree::Unknown => true,
                    },
                    "dirty worktree requires bounded unique relative paths",
                )?;
                let next = if self.state == RunState::Cancelled {
                    TaskState::Cancelled
                } else {
                    TaskState::Failed
                };
                let task = attempt.task.clone();
                let spec = self.spec(&task)?;
                let writes = spec.writes.clone();
                let reads = spec.reads.clone();
                let dirty = match worktree {
                    FailedWorktree::Dirty { paths } => paths.clone(),
                    _ => Vec::new(),
                };
                self.finish(attempt, next);
                if !worktree.releases_scopes() {
                    self.holds.insert(
                        task,
                        WorktreeHold {
                            outcome: worktree.clone(),
                            writes,
                            reads,
                            dirty,
                        },
                    );
                }
                Ok(())
            }
            TrustedAction::ReleaseWorktreeHold {
                task,
                inspected,
                evidence,
            } => {
                require(
                    self.holds.contains_key(task)
                        && bounded_paths(inspected)
                        && nonblank(evidence)
                        && evidence.len() <= MAX_RELEASE_EVIDENCE_BYTES,
                    "invalid or absent worktree hold release",
                )?;
                self.holds.remove(task);
                Ok(())
            }
            TrustedAction::Retry(task) => {
                require(
                    self.state != RunState::Cancelled
                        && self.progress(task)?.state == TaskState::Failed
                        && self.progress(task)?.attempts < MAX_ATTEMPTS
                        && self.dispatches < self.limits(self.mode).1
                        && !self.holds.contains_key(task),
                    "task cannot retry",
                )?;
                self.progress_mut(task).state = TaskState::Retrying;
                Ok(())
            }
            TrustedAction::Skip { task, evidence } => {
                require(
                    nonblank(evidence)
                        && !self.open.contains_key(task)
                        && matches!(
                            self.progress(task)?.state,
                            TaskState::Pending | TaskState::Failed | TaskState::Retrying
                        ),
                    "task cannot be skipped",
                )?;
                self.progress_mut(task).state = TaskState::Skipped;
                Ok(())
            }
            TrustedAction::ChangeMode(mode) => {
                let (parallel, budget) = self.limits(*mode);
                require(
                    self.state != RunState::Cancelled
                        && self.open.len() <= parallel
                        && self.dispatches <= budget,
                    "mode cannot cover outstanding or consumed resources",
                )?;
                self.mode = *mode;
                Ok(())
            }
            TrustedAction::Pause => {
                require(self.state == RunState::Running, "run cannot be paused")?;
                self.state = RunState::Paused;
                Ok(())
            }
            TrustedAction::Resume => {
                require(self.state == RunState::Paused, "run cannot be resumed")?;
                require(self.reconcile.is_empty(), "reconciliation required")?;
                self.state = RunState::Running;
                Ok(())
            }
            TrustedAction::Cancel => {
                require(self.state != RunState::Cancelled, "run already cancelled")?;
                self.state = RunState::Cancelled;
                for (id, task) in &mut self.tasks {
                    if !self.open.contains_key(id)
                        && matches!(task.state, TaskState::Pending | TaskState::Retrying)
                    {
                        task.state = TaskState::Cancelled;
                    }
                }
                Ok(())
            }
        }
    }

    /// Refuse a new reservation when the frozen ceiling would be crossed by
    /// recorded totals plus the estimates still counted as pending, or when the
    /// recorded unknown-attempt count has reached the ceiling's exclusive cap.
    ///
    /// Recorded figures replace their attempt's estimate; an attempt is pending
    /// only until its first record, so the two totals are never added together.
    /// An attempt that closes without a record is converted to an all-unknown
    /// record, so its estimate stops consuming the ceiling and it counts as
    /// unknown instead.
    fn check_budget_exhaustion(&self) -> Result<()> {
        let Some(ceiling) = &self.budget_ceiling else {
            return Ok(());
        };
        let (mut cost, mut input, mut output) = (0u128, 0u128, 0u128);
        let mut unknown = 0u32;
        for budget in self.budgets.values() {
            if let Some(figures) = budget.recorded {
                cost += u128::from(figures.cost_micros.unwrap_or(0));
                input += u128::from(figures.input_tokens.unwrap_or(0));
                output += u128::from(figures.output_tokens.unwrap_or(0));
                if figures.cost_micros.is_none()
                    || figures.input_tokens.is_none()
                    || figures.output_tokens.is_none()
                {
                    unknown = unknown.saturating_add(1);
                }
            } else if let Some(estimate) = budget.estimate {
                cost += u128::from(estimate.cost_micros);
                input += u128::from(estimate.input_tokens);
                output += u128::from(estimate.output_tokens);
            }
        }
        require_lifecycle(
            cost <= u128::from(ceiling.cost_micros)
                && input <= u128::from(ceiling.input_tokens)
                && output <= u128::from(ceiling.output_tokens)
                && unknown < ceiling.unknown_attempts,
            LifecycleError::BUDGET_EXHAUSTED,
        )
    }

    /// Resolve an open attempt's task identifier to its full identity. A task
    /// has at most one open attempt, and a closed attempt is not found.
    fn budget_attempt(&self, attempt: &str) -> Result<AttemptId> {
        self.open
            .values()
            .find(|open| open.reservation.attempt.task == attempt)
            .map(|open| open.reservation.attempt.clone())
            .ok_or(LifecycleError::BUDGET_ATTEMPT_UNKNOWN)
    }

    fn record_budget_approval(&mut self, approval: &BudgetApproval) -> Result<()> {
        require_lifecycle(
            nonblank(&approval.attempt)
                && budget_field(&approval.actor)
                && budget_field(&approval.evidence)
                && budget_currency(&approval.ceiling.currency)
                && self.budget_approvals < MAX_BUDGET_APPROVALS,
            LifecycleError::BUDGET_APPROVAL_INVALID,
        )?;
        let id = self.budget_attempt(&approval.attempt)?;
        match &self.budget_ceiling {
            Some(frozen) => require_lifecycle(
                frozen == &approval.ceiling,
                LifecycleError::BUDGET_CEILING_FROZEN,
            )?,
            None => self.budget_ceiling = Some(approval.ceiling.clone()),
        }
        require_lifecycle(
            self.budgets
                .get(&id)
                .is_none_or(|budget| budget.estimate.is_none()),
            LifecycleError::BUDGET_APPROVAL_INVALID,
        )?;
        let budget = self.budgets.entry(id).or_insert(BudgetAttempt {
            estimate: None,
            recorded: None,
            records: 0,
        });
        budget.estimate = Some(approval.estimate);
        self.budget_approvals += 1;
        Ok(())
    }

    fn record_budget_record(&mut self, record: &BudgetRecord) -> Result<()> {
        require_lifecycle(
            nonblank(&record.attempt)
                && budget_field(&record.actor)
                && budget_field(&record.evidence),
            LifecycleError::BUDGET_RECORD_INVALID,
        )?;
        let ceiling = self
            .budget_ceiling
            .as_ref()
            .ok_or(LifecycleError::BUDGET_CEILING_MISSING)?;
        require_lifecycle(
            budget_currency(&record.currency),
            LifecycleError::BUDGET_RECORD_INVALID,
        )?;
        let id = self.budget_attempt(&record.attempt)?;
        require_lifecycle(
            record.currency == ceiling.currency,
            LifecycleError::BUDGET_CURRENCY_MISMATCH,
        )?;
        let budget = self.budgets.get(&id);
        require_lifecycle(
            budget.is_none_or(|budget| budget.records < MAX_BUDGET_RECORDS_PER_ATTEMPT),
            LifecycleError::BUDGET_RECORD_INVALID,
        )?;
        let figures = BudgetFigures {
            cost_micros: record.cost_micros,
            input_tokens: record.input_tokens,
            output_tokens: record.output_tokens,
        };
        if let Some(previous) = budget.and_then(|budget| budget.recorded) {
            require_lifecycle(
                previous.refines(figures),
                LifecycleError::BUDGET_RECORD_CONTRADICTION,
            )?;
        }
        let budget = self.budgets.entry(id).or_insert(BudgetAttempt {
            estimate: None,
            recorded: None,
            records: 0,
        });
        budget.recorded = Some(figures);
        budget.records += 1;
        Ok(())
    }

    fn can_dispatch(&self) -> Result<()> {
        require(self.state == RunState::Running, "run is not dispatching")?;
        require(self.reconcile.is_empty(), "reconciliation required")?;
        require(
            !self.open.values().any(|a| {
                a.worker.is_none() && a.terminal.is_none() && (a.ambiguous || a.timed_out)
            }),
            "ambiguous spawn requires reconciliation",
        )
    }

    fn limits(&self, mode: Mode) -> (usize, usize) {
        let (parallel, dispatches) = mode.limits();
        let plan = self.plan.plan();
        (
            parallel.min(plan.max_parallel),
            dispatches.min(plan.max_dispatches),
        )
    }

    fn approved(&self, task: Option<&String>, names: &[String]) -> bool {
        names
            .iter()
            .all(|name| self.approvals.contains(&(task.cloned(), name.clone())))
    }

    /// A retained failure region blocks any candidate that would write into it,
    /// write over a path the failed task only read, or read a path in the frozen
    /// set. See [`WorktreeHold::blocks`].
    fn held_scope_conflict(&self, task: &Task) -> bool {
        self.holds.values().any(|hold| hold.blocks(task))
    }

    fn require_object_format(&self, fingerprint: &ArtifactFingerprint) -> Result<()> {
        require(
            fingerprint.matches_format(self.object_format),
            "fingerprint does not match the run's Git object format",
        )
    }

    fn bind(&mut self, id: &AttemptId, worker: &WorkerIdentity) -> Result<()> {
        let attempt = self.attempt(id)?;
        require(
            attempt.worker.is_none()
                && attempt.terminal.is_none()
                && nonblank(&worker.actor)
                && nonblank(&worker.handle)
                && !self.handles.contains(&worker.handle),
            "invalid or reused worker identity",
        )?;
        self.attempt_mut(id)?.worker = Some(worker.clone());
        self.handles.insert(worker.handle.clone());
        self.progress_mut(&id.task).state = TaskState::Running;
        Ok(())
    }

    fn record_terminal(&mut self, id: &AttemptId, observation: &TerminalObservation) -> Result<()> {
        let attempt = self.attempt_mut(id)?;
        let matches_worker = match observation {
            TerminalObservation::NoWorker => attempt.worker.is_none(),
            TerminalObservation::Worker { worker, .. } => attempt.worker.as_ref() == Some(worker),
        };
        require(
            attempt.terminal.is_none() && matches_worker,
            "invalid terminal observation for attempt",
        )?;
        attempt.terminal = Some(observation.clone());
        self.reconcile.remove(id);
        Ok(())
    }

    fn record_report(&mut self, report: &WorkerReport) -> Result<()> {
        require(
            self.state != RunState::Cancelled && !self.reconcile.contains(&report.attempt),
            "run is cancelled or attempt requires reconciliation",
        )?;
        let attempt = self.attempt_mut(&report.attempt)?;
        require(
            attempt.worker.as_ref() == Some(&report.worker)
                && attempt.reported.is_none()
                && valid_artifact_ref(&report.artifact)
                && (attempt.terminal.is_none() || completed(attempt)),
            "invalid worker report for attempt",
        )?;
        attempt.reported = Some(report.artifact.clone());
        self.progress_mut(&report.attempt.task).state = TaskState::Reported;
        Ok(())
    }

    fn record_integration(&mut self, integration: &Integration) -> Result<()> {
        let id = &integration.attempt;
        self.require_object_format(&integration.artifact)?;
        let attempt = self.attempt(id)?;
        require(
            self.state != RunState::Cancelled
                && completed(attempt)
                && attempt.integration.is_none()
                && attempt.reported.as_ref() == Some(&integration.candidate)
                && attempt
                    .worker
                    .as_ref()
                    .is_some_and(|w| w.actor != integration.integrator)
                && [&integration.integrator, &integration.evidence]
                    .into_iter()
                    .all(|item| nonblank(item)),
            "integration requires a completed worker and matching candidate",
        )?;
        self.attempt_mut(id)?.integration = Some(integration.clone());
        self.progress_mut(&id.task).state = TaskState::Integrated;
        Ok(())
    }

    fn record_verification(
        &mut self,
        verification: &Verification,
        supersedes: Option<u64>,
    ) -> Result<()> {
        let id = &verification.attempt;
        self.require_object_format(&verification.review.artifact)?;
        for check in &verification.checks {
            self.require_object_format(&check.artifact)?;
        }
        let spec = self.spec(&id.task)?;
        let attempt = self.attempt(id)?;
        require(
            attempt.verification_count < MAX_VERIFICATIONS_PER_ATTEMPT,
            "verification observation limit reached for attempt",
        )?;
        let integration = attempt
            .integration
            .as_ref()
            .ok_or(LifecycleError("artifact has not been integrated"))?;
        let author = &attempt
            .worker
            .as_ref()
            .ok_or(LifecycleError("artifact has no attested author"))?
            .actor;
        let artifact = &integration.artifact;
        let review = &verification.review;
        let reviewer_role = if spec.role == Role::Oracle {
            Role::Oracle
        } else {
            Role::Sentinel
        };
        require(
            self.state != RunState::Cancelled
                && &review.attempt == id
                && &review.artifact == artifact
                && &review.reviewer != author
                && review.reviewer != integration.integrator
                && review.role == reviewer_role
                && verification_field(&review.reviewer)
                && verification_field(&review.evidence),
            "invalid independent review",
        )?;
        require(
            verification.checks.len() == spec.checks.len(),
            "expected exactly one observation for each required check",
        )?;
        let mut checks = BTreeSet::new();
        for check in &verification.checks {
            require(
                &check.attempt == id
                    && &check.artifact == artifact
                    && &check.runner != author
                    && verification_field(&check.runner)
                    && verification_field(&check.evidence)
                    && spec.checks.contains(&check.name)
                    && checks.insert(&check.name),
                "invalid acceptance check observation",
            )?;
        }
        let key = (id.task.clone(), artifact.clone());
        require(
            self.last_negative.get(&key).copied() == supersedes,
            "recheck must explicitly supersede the latest negative observation",
        )?;
        if let Some(sequence) = supersedes {
            let previous = self
                .events
                .iter()
                .find(|event| event.sequence == sequence)
                .and_then(|event| match &event.kind {
                    EventKind::Trusted(TrustedAction::Verify(previous))
                    | EventKind::Trusted(TrustedAction::Recheck {
                        verification: previous,
                        ..
                    }) => Some(previous),
                    _ => None,
                })
                .ok_or(LifecycleError("missing prior verification observation"))?;
            require(
                fresh_evidence(previous, verification),
                "recheck of a negative gate requires fresh evidence",
            )?;
        }
        if verification.outcomes_passed() {
            self.last_negative.remove(&key);
            self.finish(id, TaskState::Verified);
        } else {
            self.last_negative.insert(key, self.next_sequence());
            self.attempt_mut(id)?.verification_count += 1;
        }
        Ok(())
    }

    fn finish(&mut self, id: &AttemptId, state: TaskState) {
        self.open.remove(&id.task);
        // A closed attempt can never be approved or recorded again, so an
        // estimate it never converted into a record must not keep consuming the
        // ceiling as a committed figure. Convert it to an all-unknown record: it
        // commits zero for every dimension, counts against the unknown-attempt
        // cap and stays in the journal's accounting instead of being dropped.
        if let Some(budget) = self.budgets.get_mut(id)
            && budget.recorded.is_none()
        {
            budget.recorded = Some(BudgetFigures {
                cost_micros: None,
                input_tokens: None,
                output_tokens: None,
            });
        }
        self.progress_mut(&id.task).state = state;
    }

    fn spec(&self, id: &str) -> Result<&Task> {
        self.plan
            .plan()
            .tasks
            .iter()
            .find(|t| t.id == id)
            .ok_or(LifecycleError("unknown task"))
    }

    fn progress(&self, id: &str) -> Result<&Progress> {
        self.tasks.get(id).ok_or(LifecycleError("unknown task"))
    }

    fn progress_mut(&mut self, id: &str) -> &mut Progress {
        self.tasks.get_mut(id).expect("validated task identity")
    }

    fn attempt(&self, id: &AttemptId) -> Result<&OpenAttempt> {
        self.open
            .get(&id.task)
            .filter(|a| a.reservation.attempt == *id)
            .ok_or(LifecycleError("unknown or closed attempt"))
    }

    fn attempt_mut(&mut self, id: &AttemptId) -> Result<&mut OpenAttempt> {
        self.open
            .get_mut(&id.task)
            .filter(|a| a.reservation.attempt == *id)
            .ok_or(LifecycleError("unknown or closed attempt"))
    }
}

/// A stored journal replayed for inspection, without a live checkout.
///
/// [`Run::restore`] resumes, so it needs a runtime-attested [`RunContext`] to
/// compare against the journal and appends a recovery fence for every attempt
/// the journal left open. Reading an archived run has neither: no checkout is
/// bound and no session will supervise the run, so appending a fence would fork
/// the journal from the state it records.
///
/// This value therefore replays the journal into the same state machine and
/// hands out shared borrows only. It is not `Clone`, it does not implement
/// `Deref`/`DerefMut`, and no method returns a `&mut Run` or an owned `Run`, so
/// [`Run::reserve`], [`Run::apply_trusted`], [`Run::report`],
/// [`Run::approve_budget`], [`Run::record_budget`] and the recovery fence stay
/// unreachable. Inspecting an archive grants no authority to the run it
/// describes.
#[derive(Debug)]
pub struct ArchivedRun {
    run: Run,
}

impl ArchivedRun {
    /// Replay `checkpoint` without binding a live checkout.
    ///
    /// `observed` is the runtime's attestation of the backend and checkout. Pass
    /// `None` when the run is archived and nothing is bound: the recorded
    /// context is then reported as the journal's claim.
    ///
    /// `Some` is refused with [`LifecycleError::LIVE_CHECKOUT_UNVERIFIED`]. A
    /// caller holding a live attestation must resume through [`Run::restore`],
    /// which verifies it. Ignoring it here would silently skip that check, and
    /// honouring it would hand out resumed authority from a read-only path.
    ///
    /// `object_format` must be the archived repository's Git object format. It
    /// is not part of a version-1 checkpoint, so it cannot be recovered from the
    /// journal; every recorded fingerprint is re-checked against it exactly as
    /// [`Run::restore`] does. Journal validation is otherwise identical and
    /// fails closed with the same [`LifecycleError`], and no recovery fence is
    /// appended.
    pub fn replay_readonly(
        checkpoint: Checkpoint,
        observed: Option<&RunContext>,
        object_format: ObjectFormat,
    ) -> Result<Self> {
        if observed.is_some() {
            return Err(LifecycleError::LIVE_CHECKOUT_UNVERIFIED);
        }
        let Checkpoint {
            version,
            context,
            plan,
            events,
        } = checkpoint;
        require(
            version == CHECKPOINT_VERSION || version == ROUTING_CHECKPOINT_VERSION,
            "unsupported lifecycle checkpoint version",
        )?;
        Ok(Self {
            run: Run::rebuild(context, plan, events, object_format, version)?,
        })
    }

    /// The recorded run context, as claimed by the journal.
    pub fn context(&self) -> &RunContext {
        self.run.context()
    }

    /// The stored journal, unchanged and without a recovery fence.
    pub fn events(&self) -> &[Event] {
        self.run.events()
    }

    /// The replayed run, readable and never mutable through this handle.
    pub fn run(&self) -> &Run {
        &self.run
    }
}

fn completed(attempt: &OpenAttempt) -> bool {
    matches!(
        attempt.terminal,
        Some(TerminalObservation::Worker {
            outcome: WorkerExit::Completed,
            ..
        })
    )
}

fn nonblank(text: &str) -> bool {
    !text.trim().is_empty()
}

fn verification_field(value: &str) -> bool {
    value.len() <= MAX_VERIFICATION_FIELD_BYTES && nonblank(value)
}

/// Budget actor and evidence bounds: non-blank and strictly fewer than 96
/// bytes, so a maximal accepted value never reaches the cap.
fn budget_field(value: &str) -> bool {
    nonblank(value) && value.len() < MAX_BUDGET_FIELD_BYTES
}

/// Currency bounds: non-blank and strictly fewer than 32 bytes.
fn budget_currency(value: &str) -> bool {
    nonblank(value) && value.len() < MAX_BUDGET_CURRENCY_BYTES
}

/// Settlement and release evidence paths are bounded because they are recorded
/// in the checkpoint and are only a sample of an inspection result, never a
/// complete diff. `evidence_path` applies the evidence grammar, not the
/// declared-plan grammar, so a legal on-disk name is never refused.
fn bounded_paths(paths: &[String]) -> bool {
    !paths.is_empty()
        && paths.len() <= MAX_SETTLEMENT_PATHS
        && paths
            .iter()
            .all(|path| path.len() <= MAX_SETTLEMENT_PATH_BYTES && evidence_path(path))
        && paths.iter().map(String::len).sum::<usize>() <= MAX_SETTLEMENT_PATH_BYTES_TOTAL
        && paths.iter().collect::<BTreeSet<_>>().len() == paths.len()
}

fn fresh_evidence(previous: &Verification, current: &Verification) -> bool {
    (previous.review.outcome != ReviewOutcome::Rejected
        || previous.review.evidence != current.review.evidence)
        && previous
            .checks
            .iter()
            .filter(|check| check.outcome != CheckOutcome::Passed)
            .all(|check| {
                current
                    .checks
                    .iter()
                    .any(|new| new.name == check.name && new.evidence != check.evidence)
            })
}

fn valid_artifact_ref(value: &str) -> bool {
    (1..=512).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_graphic())
}

fn require(condition: bool, message: &'static str) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(LifecycleError(message))
    }
}

fn require_lifecycle(condition: bool, error: LifecycleError) -> Result<()> {
    if condition { Ok(()) } else { Err(error) }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::{Value, json};

    use super::*;

    const PLAN: &str = r#"{
      "mode": "Standard", "run_id": "run-1", "max_parallel": 2, "max_dispatches": 6,
      "tasks": [
        {"id": "A", "role": "FORGE", "archangel": "MICHAEL", "goal": "Implement A",
         "depends_on": [], "reads": [], "writes": ["a"], "checks": ["test"],
         "skills": [], "approvals": []},
        {"id": "B", "role": "FORGE", "archangel": "MICHAEL", "goal": "Implement B",
         "depends_on": [], "reads": [], "writes": ["b"], "checks": ["test"],
         "skills": [], "approvals": []},
        {"id": "C", "role": "FORGE", "archangel": "MICHAEL", "goal": "Implement C",
         "depends_on": [], "reads": [], "writes": ["c"], "checks": ["test"],
         "skills": [], "approvals": []}
      ]
    }"#;

    /// Same three independent tasks with a third parallel slot, so a candidate
    /// stays ready while two attempts occupy the other slots.
    const WIDE_PLAN: &str = r#"{
      "mode": "Standard", "run_id": "run-1", "max_parallel": 3, "max_dispatches": 8,
      "tasks": [
        {"id": "A", "role": "FORGE", "archangel": "MICHAEL", "goal": "Implement A",
         "depends_on": [], "reads": [], "writes": ["a"], "checks": ["test"],
         "skills": [], "approvals": []},
        {"id": "B", "role": "FORGE", "archangel": "MICHAEL", "goal": "Implement B",
         "depends_on": [], "reads": [], "writes": ["b"], "checks": ["test"],
         "skills": [], "approvals": []},
        {"id": "C", "role": "FORGE", "archangel": "MICHAEL", "goal": "Implement C",
         "depends_on": [], "reads": [], "writes": ["c"], "checks": ["test"],
         "skills": [], "approvals": []}
      ]
    }"#;

    fn context(worktree: &str) -> RunContext {
        RunContext {
            run_id: "run-1".into(),
            backend: "backend-1".into(),
            worktree: worktree.into(),
        }
    }

    fn fresh(worktree: &str) -> Run {
        Run::new(
            ValidatedPlan::parse(PLAN).unwrap(),
            context(worktree),
            ObjectFormat::Sha1,
        )
        .unwrap()
    }

    fn wide(worktree: &str) -> Run {
        Run::new(
            ValidatedPlan::parse(WIDE_PLAN).unwrap(),
            context(worktree),
            ObjectFormat::Sha1,
        )
        .unwrap()
    }

    fn worker(handle: &str) -> WorkerIdentity {
        WorkerIdentity {
            handle: handle.into(),
            actor: format!("actor-{handle}"),
        }
    }

    fn reserve(run: &mut Run, task: &str) -> Reservation {
        let reservation = run.reserve(task).unwrap();
        run.apply_trusted(TrustedAction::ReservationPersisted(reservation.clone()))
            .unwrap();
        reservation
    }

    fn bind(run: &mut Run, reservation: &Reservation, handle: &str) -> WorkerIdentity {
        let worker = worker(handle);
        run.apply_trusted(TrustedAction::Bind {
            attempt: reservation.attempt.clone(),
            worker: worker.clone(),
        })
        .unwrap();
        worker
    }

    fn complete(run: &mut Run, reservation: &Reservation, handle: &str) {
        let worker = worker(handle);
        run.report(
            &worker,
            WorkerReport {
                attempt: reservation.attempt.clone(),
                worker: worker.clone(),
                artifact: "candidate".into(),
                usage: Usage::Unknown,
            },
        )
        .unwrap();
        run.apply_trusted(TrustedAction::Terminal {
            attempt: reservation.attempt.clone(),
            observation: TerminalObservation::Worker {
                worker,
                outcome: WorkerExit::Completed,
            },
        })
        .unwrap();
    }

    fn deliverable() -> ArtifactFingerprint {
        ArtifactFingerprint::parse_bound(&"a".repeat(40), ObjectFormat::Sha1).unwrap()
    }

    fn integrate(run: &mut Run, reservation: &Reservation) {
        run.apply_trusted(TrustedAction::Integrate(Integration {
            attempt: reservation.attempt.clone(),
            candidate: "candidate".into(),
            artifact: deliverable(),
            integrator: "integrator".into(),
            evidence: "scope-inspection".into(),
        }))
        .unwrap();
    }

    fn verify(run: &mut Run, reservation: &Reservation) {
        let artifact = deliverable();
        run.apply_trusted(TrustedAction::Verify(Verification {
            attempt: reservation.attempt.clone(),
            checks: vec![CheckObservation {
                attempt: reservation.attempt.clone(),
                artifact: artifact.clone(),
                name: "test".into(),
                runner: "check-runner".into(),
                outcome: CheckOutcome::Passed,
                evidence: "check-output".into(),
            }],
            review: ReviewObservation {
                attempt: reservation.attempt.clone(),
                artifact,
                reviewer: "reviewer".into(),
                role: Role::Sentinel,
                outcome: ReviewOutcome::Accepted,
                evidence: "review-findings".into(),
            },
        }))
        .unwrap();
    }

    /// Settle an unbound attempt as failed without retaining its scopes.
    fn settle_failure(run: &mut Run, reservation: &Reservation) {
        run.apply_trusted(TrustedAction::Terminal {
            attempt: reservation.attempt.clone(),
            observation: TerminalObservation::NoWorker,
        })
        .unwrap();
        run.apply_trusted(TrustedAction::SettleFailure {
            attempt: reservation.attempt.clone(),
            worktree: FailedWorktree::BaselineRestored,
            evidence: "clean-inspection".into(),
        })
        .unwrap();
    }

    /// A journal whose recorded checkout no longer exists: `A` fully verified,
    /// `B` reserved and bound but not terminal, `C` still ready.
    fn archived_journal(worktree: &str) -> Run {
        let mut run = fresh(worktree);
        let a = reserve(&mut run, "A");
        bind(&mut run, &a, "handle-A");
        complete(&mut run, &a, "handle-A");
        integrate(&mut run, &a);
        verify(&mut run, &a);
        let b = reserve(&mut run, "B");
        bind(&mut run, &b, "handle-B");
        run
    }

    fn stored(run: &Run) -> Checkpoint {
        serde_json::from_str(&serde_json::to_string(&run.checkpoint()).unwrap()).unwrap()
    }

    fn tampered(checkpoint: &Checkpoint) -> Value {
        serde_json::to_value(checkpoint).unwrap()
    }

    #[test]
    fn archived_replay_reproduces_state_after_the_checkout_is_gone() {
        let checkout = tempfile::tempdir().unwrap();
        let worktree = checkout.path().to_str().unwrap().to_owned();
        let run = archived_journal(&worktree);
        assert_eq!(run.state("A").unwrap(), TaskState::Verified);
        assert_eq!(run.state("B").unwrap(), TaskState::Running);
        let checkpoint = stored(&run);
        let events = run.events().to_vec();
        let dispatches = run.dispatches();
        let ready: Vec<String> = run.ready().into_iter().map(str::to_owned).collect();
        assert_eq!(ready, vec!["C".to_owned()]);
        assert_eq!(dispatches, 2);
        drop(run);

        checkout.close().unwrap();
        assert!(
            !Path::new(&worktree).exists(),
            "the bound checkout directory is gone"
        );

        // The read-only accessors describe the stored journal without a run.
        assert_eq!(checkpoint.version(), CHECKPOINT_VERSION);
        assert_eq!(checkpoint.context(), &context(&worktree));
        assert_eq!(checkpoint.plan().run_id.as_deref(), Some("run-1"));
        assert_eq!(checkpoint.plan().tasks.len(), 3);
        assert_eq!(checkpoint.events(), events.as_slice());

        let archived =
            ArchivedRun::replay_readonly(checkpoint.clone(), None, ObjectFormat::Sha1).unwrap();
        assert_eq!(archived.context(), &context(&worktree));
        assert_eq!(archived.events(), events.as_slice());
        assert_eq!(archived.run().run_state(), RunState::Running);
        assert_eq!(archived.run().state("A").unwrap(), TaskState::Verified);
        assert_eq!(archived.run().state("B").unwrap(), TaskState::Running);
        assert_eq!(archived.run().dispatches(), dispatches);
        assert_eq!(archived.run().ready(), vec!["C"]);

        // Resuming the same journal requires the attested context and fences the
        // open attempt; the archive reports the stored journal unchanged.
        let resumed = Run::restore(checkpoint, context(&worktree), ObjectFormat::Sha1).unwrap();
        assert_eq!(resumed.events().len(), events.len() + 1);
        assert!(matches!(
            resumed.events().last().unwrap().kind,
            EventKind::RecoveryStarted
        ));
        assert_eq!(resumed.unreconciled().len(), 1);
        assert_eq!(archived.events().len(), events.len());
        assert!(archived.run().unreconciled().is_empty());
    }

    #[test]
    fn archived_replay_refuses_a_journal_the_state_machine_rejects() {
        let mut run = fresh("tree-A");
        let _ = reserve(&mut run, "A");
        let checkpoint = stored(&run);
        let observed = context("tree-A");

        // Corrupted order: the second event claims a later slot.
        let mut out_of_order = tampered(&checkpoint);
        out_of_order["events"][1]["sequence"] = json!(7);
        let out_of_order: Checkpoint = serde_json::from_value(out_of_order).unwrap();
        let archived = ArchivedRun::replay_readonly(out_of_order.clone(), None, ObjectFormat::Sha1)
            .unwrap_err();
        let restored =
            Run::restore(out_of_order, observed.clone(), ObjectFormat::Sha1).unwrap_err();
        assert_eq!(archived.to_string(), "out-of-order event");
        assert_eq!(archived.to_string(), restored.to_string());

        // Unknown event: the journal names an attempt it never opened.
        let mut unknown = tampered(&checkpoint);
        let events = unknown["events"].as_array_mut().unwrap();
        let sequence = events.len() as u64 + 1;
        events.push(json!({
            "sequence": sequence,
            "kind": {"trusted": {"bind": {
                "attempt": {"run_id": "run-1", "task": "A", "number": 9},
                "worker": {"handle": "handle-A", "actor": "actor-A"}
            }}}
        }));
        let unknown: Checkpoint = serde_json::from_value(unknown).unwrap();
        let archived =
            ArchivedRun::replay_readonly(unknown.clone(), None, ObjectFormat::Sha1).unwrap_err();
        let restored = Run::restore(unknown, observed, ObjectFormat::Sha1).unwrap_err();
        assert_eq!(archived.to_string(), "unknown or closed attempt");
        assert_eq!(archived.to_string(), restored.to_string());
    }

    #[test]
    fn archived_replay_refuses_an_unsupported_checkpoint_version() {
        let mut run = fresh("tree-A");
        let _ = reserve(&mut run, "A");
        let mut future = tampered(&stored(&run));
        future["version"] = json!(ROUTING_CHECKPOINT_VERSION + 1);
        let future: Checkpoint = serde_json::from_value(future).unwrap();
        assert_eq!(future.version(), ROUTING_CHECKPOINT_VERSION + 1);

        let archived =
            ArchivedRun::replay_readonly(future.clone(), None, ObjectFormat::Sha1).unwrap_err();
        let restored = Run::restore(future, context("tree-A"), ObjectFormat::Sha1).unwrap_err();
        assert_eq!(
            archived.to_string(),
            "unsupported lifecycle checkpoint version"
        );
        assert_eq!(archived.to_string(), restored.to_string());
    }

    #[test]
    fn archived_replay_grants_no_dispatch_or_reservation_authority() {
        let checkpoint = stored(&fresh("tree-A"));
        assert_eq!(checkpoint.events().len(), 0);

        // The stored state alone says work is available.
        let archived =
            ArchivedRun::replay_readonly(checkpoint.clone(), None, ObjectFormat::Sha1).unwrap();
        assert_eq!(archived.run().ready(), vec!["A", "B"]);
        assert_eq!(archived.run().dispatches(), 0);

        // A live checkout binding is refused, not silently skipped: the archive
        // can never claim the attestation that would authorise dispatch.
        let error = ArchivedRun::replay_readonly(
            checkpoint.clone(),
            Some(&context("tree-A")),
            ObjectFormat::Sha1,
        )
        .unwrap_err();
        assert_eq!(error, LifecycleError::LIVE_CHECKOUT_UNVERIFIED);

        // Authority comes only from the resumable path, on a separate value.
        let mut live = Run::restore(checkpoint, context("tree-A"), ObjectFormat::Sha1).unwrap();
        assert_eq!(live.events().len(), archived.events().len());
        assert_eq!(live.ready(), vec!["A", "B"]);
        let reservation = live.reserve("A").unwrap();
        assert_eq!(reservation.attempt.number, 1);
        assert_eq!(live.dispatches(), 1);

        // The archive holds its own replay: it never dispatched and never
        // reserved. Its `&Run` exposes no mutation, so this stays true for the
        // lifetime of the value.
        assert_eq!(archived.run().dispatches(), 0);
        assert_eq!(archived.events().len(), 0);
        assert_eq!(archived.run().ready(), vec!["A", "B"]);
        assert_eq!(archived.run().occupied_slots(), 0);
    }

    fn ceiling(cost: u64, input: u64, output: u64, unknown: u32) -> BudgetCeiling {
        BudgetCeiling {
            currency: "USD".into(),
            cost_micros: cost,
            input_tokens: input,
            output_tokens: output,
            unknown_attempts: unknown,
        }
    }

    fn estimate(cost: u64, input: u64, output: u64) -> BudgetEstimate {
        BudgetEstimate {
            cost_micros: cost,
            input_tokens: input,
            output_tokens: output,
        }
    }

    fn approval(attempt: &str, ceiling: BudgetCeiling, estimate: BudgetEstimate) -> BudgetApproval {
        BudgetApproval {
            ceiling,
            attempt: attempt.into(),
            estimate,
            actor: "operator".into(),
            evidence: "budget-grant".into(),
        }
    }

    fn record(
        attempt: &str,
        cost: Option<u64>,
        input: Option<u64>,
        output: Option<u64>,
    ) -> BudgetRecord {
        BudgetRecord {
            attempt: attempt.into(),
            currency: "USD".into(),
            cost_micros: cost,
            input_tokens: input,
            output_tokens: output,
            actor: "operator".into(),
            evidence: "ledger-entry".into(),
        }
    }

    #[test]
    fn budget_journal_round_trips_at_version_three() {
        let mut run = fresh("tree-A");
        let _ = reserve(&mut run, "A");
        let frozen = ceiling(10_000, 1_000, 1_000, 2);
        run.approve_budget(approval("A", frozen.clone(), estimate(1_000, 100, 100)))
            .unwrap();
        run.record_budget(record("A", Some(900), Some(90), Some(80)))
            .unwrap();

        let status = run.budget_status();
        assert_eq!(status.ceiling, Some(frozen));
        assert_eq!(
            status.recorded,
            BudgetTotals {
                cost_micros: 900,
                input_tokens: 90,
                output_tokens: 80,
            }
        );
        assert_eq!(status.estimated, BudgetTotals::default());
        assert_eq!(status.unknown_attempts, 0);
        assert_eq!(
            run.events()
                .iter()
                .filter(|event| matches!(event.kind, EventKind::BudgetApproved(_)))
                .count(),
            1
        );

        let checkpoint = stored(&run);
        assert_eq!(checkpoint.version(), 3);
        let wire = serde_json::to_value(&checkpoint).unwrap();
        assert_eq!(wire["version"], json!(3));
        let restored = Run::restore(checkpoint, context("tree-A"), ObjectFormat::Sha1).unwrap();
        assert_eq!(restored.budget_status(), status);
        assert_eq!(
            restored
                .events()
                .iter()
                .filter(|event| matches!(event.kind, EventKind::BudgetRecorded(_)))
                .count(),
            1
        );
        // The recovery fence is the only appended event; the budget journal is
        // replayed, not rewritten.
        assert!(matches!(
            restored.events().last().unwrap().kind,
            EventKind::RecoveryStarted
        ));
    }

    #[test]
    fn budget_first_approval_freezes_the_ceiling() {
        let mut run = fresh("tree-A");
        let _ = reserve(&mut run, "A");
        let frozen = ceiling(1_000, 1_000, 1_000, 2);
        run.approve_budget(approval("A", frozen.clone(), estimate(100, 10, 10)))
            .unwrap();
        assert_eq!(run.budget_status().ceiling, Some(frozen.clone()));

        let _ = reserve(&mut run, "B");
        let error = run
            .approve_budget(approval(
                "B",
                ceiling(2_000, 1_000, 1_000, 2),
                estimate(0, 0, 0),
            ))
            .unwrap_err();
        assert_eq!(error, LifecycleError::BUDGET_CEILING_FROZEN);

        let mut other_currency = frozen.clone();
        other_currency.currency = "EUR".into();
        let error = run
            .approve_budget(approval("B", other_currency, estimate(0, 0, 0)))
            .unwrap_err();
        assert_eq!(error, LifecycleError::BUDGET_CEILING_FROZEN);

        run.approve_budget(approval("B", frozen.clone(), estimate(0, 0, 0)))
            .unwrap();
        assert_eq!(run.budget_status().ceiling, Some(frozen));
        assert_eq!(run.budget_status().estimated.cost_micros, 100);
    }

    #[test]
    fn budget_records_require_the_frozen_currency() {
        let mut run = fresh("tree-A");
        let _ = reserve(&mut run, "A");
        assert_eq!(
            run.record_budget(record("A", Some(1), Some(1), Some(1)))
                .unwrap_err(),
            LifecycleError::BUDGET_CEILING_MISSING
        );

        run.approve_budget(approval(
            "A",
            ceiling(1_000, 1_000, 1_000, 2),
            estimate(10, 1, 1),
        ))
        .unwrap();
        let mut mismatched = record("A", Some(1), Some(1), Some(1));
        mismatched.currency = "EUR".into();
        assert_eq!(
            run.record_budget(mismatched).unwrap_err(),
            LifecycleError::BUDGET_CURRENCY_MISMATCH
        );
        run.record_budget(record("A", Some(1), Some(1), Some(1)))
            .unwrap();
        assert_eq!(run.budget_status().recorded.cost_micros, 1);
    }

    #[test]
    fn budget_estimates_block_reserve_until_a_record_replaces_them() {
        let mut run = fresh("tree-A");
        let _ = reserve(&mut run, "A");
        run.approve_budget(approval(
            "A",
            ceiling(100, 1_000, 1_000, 4),
            estimate(101, 1, 1),
        ))
        .unwrap();
        assert_eq!(run.budget_status().estimated.cost_micros, 101);
        assert_eq!(
            run.reserve("B").unwrap_err(),
            LifecycleError::BUDGET_EXHAUSTED
        );

        run.record_budget(record("A", Some(50), Some(1), Some(1)))
            .unwrap();
        assert_eq!(run.budget_status().estimated, BudgetTotals::default());
        assert_eq!(run.budget_status().recorded.cost_micros, 50);
        let b = run.reserve("B").unwrap();
        assert_eq!(b.attempt.task, "B");
    }

    #[test]
    fn budget_unknown_attempt_cap_blocks_reserve() {
        let mut run = fresh("tree-A");
        let _ = reserve(&mut run, "A");
        run.approve_budget(approval(
            "A",
            ceiling(1_000, 1_000, 1_000, 1),
            estimate(1, 1, 1),
        ))
        .unwrap();
        run.record_budget(record("A", None, None, None)).unwrap();
        assert_eq!(run.budget_status().unknown_attempts, 1);
        assert_eq!(
            run.reserve("B").unwrap_err(),
            LifecycleError::BUDGET_EXHAUSTED
        );

        // A later record may fill unknown figures with known ones; the counter
        // then drops and dispatch is admitted again.
        run.record_budget(record("A", Some(1), Some(1), Some(1)))
            .unwrap();
        assert_eq!(run.budget_status().unknown_attempts, 0);
        let b = run.reserve("B").unwrap();
        assert_eq!(b.attempt.task, "B");
    }

    #[test]
    fn budget_settle_without_record_retries_the_estimate_as_unknown() {
        let mut run = wide("tree-A");
        let frozen = ceiling(1_000, 10_000, 10_000, 4);
        let a = reserve(&mut run, "A");
        run.approve_budget(approval("A", frozen.clone(), estimate(600, 0, 0)))
            .unwrap();
        let b = reserve(&mut run, "B");
        run.approve_budget(approval("B", frozen, estimate(600, 0, 0)))
            .unwrap();
        assert_eq!(run.budget_status().estimated.cost_micros, 1_200);
        assert_eq!(
            run.reserve("C").unwrap_err(),
            LifecycleError::BUDGET_EXHAUSTED
        );

        settle_failure(&mut run, &a);
        settle_failure(&mut run, &b);

        let status = run.budget_status();
        assert_eq!(status.recorded, BudgetTotals::default());
        assert_eq!(status.estimated, BudgetTotals::default());
        assert_eq!(status.unknown_attempts, 2);

        // A closed attempt stays unapprovable and unrecordable.
        assert_eq!(
            run.record_budget(record("B", Some(0), Some(0), Some(0)))
                .unwrap_err(),
            LifecycleError::BUDGET_ATTEMPT_UNKNOWN
        );
        assert_eq!(
            run.approve_budget(approval(
                "B",
                run.budget_status().ceiling.unwrap(),
                estimate(0, 0, 0),
            ))
            .unwrap_err(),
            LifecycleError::BUDGET_ATTEMPT_UNKNOWN
        );

        // The freed ceiling admits C, and retrying A creates a fresh attempt
        // instead of colliding with the closed one.
        run.apply_trusted(TrustedAction::Retry("A".into())).unwrap();
        let c = run.reserve("C").unwrap();
        assert_eq!(c.attempt.task, "C");
        let retried = run.reserve("A").unwrap();
        assert_eq!(
            retried.attempt,
            AttemptId {
                run_id: "run-1".into(),
                task: "A".into(),
                number: 2,
            }
        );

        run.approve_budget(approval(
            "A",
            run.budget_status().ceiling.unwrap(),
            estimate(600, 0, 0),
        ))
        .unwrap();
        let status = run.budget_status();
        assert_eq!(status.estimated.cost_micros, 600);
        assert_eq!(status.unknown_attempts, 2);
    }

    #[test]
    fn budget_settle_with_record_keeps_the_recorded_figures() {
        let mut run = fresh("tree-A");
        let frozen = ceiling(1_000, 1_000, 1_000, 2);
        let a = reserve(&mut run, "A");
        run.approve_budget(approval("A", frozen, estimate(600, 100, 50)))
            .unwrap();
        run.record_budget(record("A", Some(400), Some(80), Some(40)))
            .unwrap();
        settle_failure(&mut run, &a);

        let status = run.budget_status();
        assert_eq!(
            status.recorded,
            BudgetTotals {
                cost_micros: 400,
                input_tokens: 80,
                output_tokens: 40,
            }
        );
        assert_eq!(status.estimated, BudgetTotals::default());
        assert_eq!(status.unknown_attempts, 0);

        let c = run.reserve("C").unwrap();
        assert_eq!(c.attempt.task, "C");
    }

    #[test]
    fn budget_settle_without_record_exhausts_the_exclusive_unknown_cap() {
        let mut run = fresh("tree-A");
        let frozen = ceiling(1_000, 1_000, 1_000, 1);
        let a = reserve(&mut run, "A");
        run.approve_budget(approval("A", frozen.clone(), estimate(600, 10, 10)))
            .unwrap();
        let b = reserve(&mut run, "B");
        run.approve_budget(approval("B", frozen, estimate(600, 10, 10)))
            .unwrap();

        // Both closes succeed; each pushes the unknown count by one and the
        // journal keeps a contiguous, ordered record of them.
        settle_failure(&mut run, &a);
        settle_failure(&mut run, &b);
        assert_eq!(run.events().len(), 10);
        assert!(matches!(
            run.events().last().unwrap().kind,
            EventKind::Trusted(TrustedAction::SettleFailure { .. })
        ));
        let status = run.budget_status();
        assert_eq!(status.recorded, BudgetTotals::default());
        assert_eq!(status.estimated, BudgetTotals::default());
        assert_eq!(status.unknown_attempts, 2);
        assert_eq!(
            run.reserve("C").unwrap_err(),
            LifecycleError::BUDGET_EXHAUSTED
        );
    }

    #[test]
    fn budget_settled_without_record_keeps_totals_within_the_ceiling() {
        let mut run = wide("tree-A");
        let frozen = ceiling(1_000, 100, 100, 4);
        let a = reserve(&mut run, "A");
        run.approve_budget(approval("A", frozen.clone(), estimate(600, 60, 60)))
            .unwrap();
        let b = reserve(&mut run, "B");
        run.approve_budget(approval("B", frozen, estimate(500, 50, 50)))
            .unwrap();
        assert_eq!(
            run.reserve("C").unwrap_err(),
            LifecycleError::BUDGET_EXHAUSTED
        );

        settle_failure(&mut run, &a);
        settle_failure(&mut run, &b);
        let status = run.budget_status();
        let ceiling = status.ceiling.clone().unwrap();
        assert!(status.recorded.cost_micros + status.estimated.cost_micros <= ceiling.cost_micros);
        assert!(
            status.recorded.input_tokens + status.estimated.input_tokens <= ceiling.input_tokens
        );
        assert!(
            status.recorded.output_tokens + status.estimated.output_tokens <= ceiling.output_tokens
        );
        assert_eq!(status.unknown_attempts, 2);
        let c = run.reserve("C").unwrap();
        assert_eq!(c.attempt.task, "C");
    }

    #[test]
    fn budget_exhaustion_does_not_mask_reserve_diagnostics() {
        let mut run = fresh("tree-A");
        let _ = reserve(&mut run, "A");
        run.approve_budget(approval(
            "A",
            ceiling(100, 100, 100, 1),
            estimate(101, 0, 0),
        ))
        .unwrap();

        // An otherwise-ready task is still refused by the budget gate.
        assert_eq!(
            run.reserve("B").unwrap_err(),
            LifecycleError::BUDGET_EXHAUSTED
        );
        // A nonexistent task and a cancelled run keep their own diagnostics.
        assert_eq!(run.reserve("Z").unwrap_err().to_string(), "unknown task");
        run.apply_trusted(TrustedAction::Cancel).unwrap();
        assert_eq!(
            run.reserve("B").unwrap_err().to_string(),
            "task is not in the next ready batch"
        );
        // Neither refusal dispatched or consumed a slot.
        assert_eq!(run.dispatches(), 1);
        assert_eq!(run.occupied_slots(), 1);
    }

    #[test]
    fn budget_approvals_are_bounded() {
        let tasks: Vec<Value> = (0..17)
            .map(|index| {
                json!({
                    "id": format!("T{index}"), "role": "FORGE", "archangel": "MICHAEL",
                    "goal": "Implement", "depends_on": [], "reads": [],
                    "writes": [format!("t{index}")], "checks": ["test"], "skills": [],
                    "approvals": []
                })
            })
            .collect();
        let plan = ValidatedPlan::parse(
            &json!({
                "mode": "Orchestra", "run_id": "run-1", "max_parallel": 10,
                "max_dispatches": 40, "tasks": tasks
            })
            .to_string(),
        )
        .unwrap();
        let mut run = Run::new(plan, context("tree-A"), ObjectFormat::Sha1).unwrap();
        let frozen = ceiling(1_000_000, 1_000_000, 1_000_000, 4);
        for index in 0..16 {
            let task = format!("T{index}");
            let reservation = reserve(&mut run, &task);
            run.approve_budget(approval(&task, frozen.clone(), estimate(0, 0, 0)))
                .unwrap();
            // Record the spend so settling does not close the attempt unknown;
            // this test bounds approvals, and an unknown attempt would consume
            // the ceiling's cap instead.
            run.record_budget(record(&task, Some(0), Some(0), Some(0)))
                .unwrap();
            run.apply_trusted(TrustedAction::Terminal {
                attempt: reservation.attempt.clone(),
                observation: TerminalObservation::NoWorker,
            })
            .unwrap();
            run.apply_trusted(TrustedAction::SettleFailure {
                attempt: reservation.attempt,
                worktree: FailedWorktree::BaselineRestored,
                evidence: "clean-inspection".into(),
            })
            .unwrap();
        }
        assert_eq!(run.budget_status().ceiling, Some(frozen.clone()));

        let reservation = reserve(&mut run, "T16");
        assert_eq!(
            run.approve_budget(approval("T16", frozen, estimate(0, 0, 0)))
                .unwrap_err(),
            LifecycleError::BUDGET_APPROVAL_INVALID
        );
        // The refused approval left no event behind.
        assert_eq!(
            run.events().last().unwrap().sequence,
            reservation.sequence + 1
        );
    }

    #[test]
    fn budget_records_are_bounded_and_must_refine() {
        let mut run = fresh("tree-A");
        let _ = reserve(&mut run, "A");
        let frozen = ceiling(1_000_000, 1_000_000, 1_000_000, 4);
        run.approve_budget(approval("A", frozen.clone(), estimate(0, 0, 0)))
            .unwrap();
        for value in 0..6u64 {
            run.record_budget(record("A", Some(value), Some(value), Some(value)))
                .unwrap();
        }
        assert_eq!(
            run.record_budget(record("A", Some(9), Some(9), Some(9)))
                .unwrap_err(),
            LifecycleError::BUDGET_RECORD_INVALID
        );

        let _ = reserve(&mut run, "B");
        run.approve_budget(approval("B", frozen, estimate(0, 0, 0)))
            .unwrap();
        run.record_budget(record("B", Some(100), Some(100), Some(100)))
            .unwrap();
        assert_eq!(
            run.record_budget(record("B", Some(99), Some(100), Some(100)))
                .unwrap_err(),
            LifecycleError::BUDGET_RECORD_CONTRADICTION
        );
        assert_eq!(
            run.record_budget(record("B", None, Some(100), Some(100)))
                .unwrap_err(),
            LifecycleError::BUDGET_RECORD_CONTRADICTION
        );
        run.record_budget(record("B", Some(100), Some(101), Some(100)))
            .unwrap();
        // Attempt A's latest record contributes 5 and attempt B's contributes 101.
        assert_eq!(run.budget_status().recorded.input_tokens, 106);
    }

    #[test]
    fn budget_fields_are_bounded() {
        let mut run = fresh("tree-A");
        let _ = reserve(&mut run, "A");
        let frozen = ceiling(1_000, 1_000, 1_000, 2);
        let valid = approval("A", frozen.clone(), estimate(0, 0, 0));
        let invalid = LifecycleError::BUDGET_APPROVAL_INVALID;

        let mut blank_attempt = valid.clone();
        blank_attempt.attempt = "  ".into();
        assert_eq!(
            run.approve_budget(blank_attempt).unwrap_err(),
            invalid.clone()
        );
        let mut blank_actor = valid.clone();
        blank_actor.actor.clear();
        assert_eq!(
            run.approve_budget(blank_actor).unwrap_err(),
            invalid.clone()
        );
        let mut long_actor = valid.clone();
        long_actor.actor = "x".repeat(96);
        assert_eq!(run.approve_budget(long_actor).unwrap_err(), invalid.clone());
        let mut blank_evidence = valid.clone();
        blank_evidence.evidence.clear();
        assert_eq!(
            run.approve_budget(blank_evidence).unwrap_err(),
            invalid.clone()
        );
        let mut blank_currency = valid.clone();
        blank_currency.ceiling.currency.clear();
        assert_eq!(
            run.approve_budget(blank_currency).unwrap_err(),
            invalid.clone()
        );
        let mut long_currency = valid.clone();
        long_currency.ceiling.currency = "x".repeat(32);
        assert_eq!(run.approve_budget(long_currency).unwrap_err(), invalid);
        let mut unknown_attempt = valid.clone();
        unknown_attempt.attempt = "Z".into();
        assert_eq!(
            run.approve_budget(unknown_attempt).unwrap_err(),
            LifecycleError::BUDGET_ATTEMPT_UNKNOWN
        );
        run.approve_budget(valid).unwrap();

        let invalid = LifecycleError::BUDGET_RECORD_INVALID;
        let mut blank_attempt = record("  ", Some(1), Some(1), Some(1));
        blank_attempt.attempt = " ".into();
        assert_eq!(
            run.record_budget(blank_attempt).unwrap_err(),
            invalid.clone()
        );
        let mut blank_actor = record("A", Some(1), Some(1), Some(1));
        blank_actor.actor.clear();
        assert_eq!(run.record_budget(blank_actor).unwrap_err(), invalid.clone());
        let mut long_evidence = record("A", Some(1), Some(1), Some(1));
        long_evidence.evidence = "x".repeat(96);
        assert_eq!(
            run.record_budget(long_evidence).unwrap_err(),
            invalid.clone()
        );
        let mut blank_currency = record("A", Some(1), Some(1), Some(1));
        blank_currency.currency.clear();
        assert_eq!(
            run.record_budget(blank_currency).unwrap_err(),
            invalid.clone()
        );
        let mut long_currency = record("A", Some(1), Some(1), Some(1));
        long_currency.currency = "x".repeat(32);
        assert_eq!(run.record_budget(long_currency).unwrap_err(), invalid);
        let mut unknown_attempt = record("Z", Some(1), Some(1), Some(1));
        assert_eq!(
            run.record_budget(unknown_attempt.clone()).unwrap_err(),
            LifecycleError::BUDGET_ATTEMPT_UNKNOWN
        );
        unknown_attempt.attempt = "A".into();
        unknown_attempt.currency = "x".repeat(31);
        assert_eq!(
            run.record_budget(unknown_attempt).unwrap_err(),
            LifecycleError::BUDGET_CURRENCY_MISMATCH
        );

        // The bound is strictly fewer than 96 bytes, so 95 is accepted.
        let mut maximal = record("A", Some(1), Some(1), Some(1));
        maximal.actor = "a".repeat(95);
        maximal.evidence = "e".repeat(95);
        run.record_budget(maximal).unwrap();
    }

    #[test]
    fn budget_v1_and_v2_journals_are_refused() {
        let mut run = fresh("tree-A");
        let _ = reserve(&mut run, "A");
        for version in [1, 2] {
            let mut legacy = tampered(&stored(&run));
            legacy["version"] = json!(version);
            let legacy: Checkpoint = serde_json::from_value(legacy).unwrap();
            assert_eq!(legacy.version(), version);
            assert_eq!(
                Run::restore(legacy.clone(), context("tree-A"), ObjectFormat::Sha1)
                    .unwrap_err()
                    .to_string(),
                "unsupported lifecycle checkpoint version"
            );
            assert_eq!(
                ArchivedRun::replay_readonly(legacy, None, ObjectFormat::Sha1)
                    .unwrap_err()
                    .to_string(),
                "unsupported lifecycle checkpoint version"
            );
        }
    }

    #[test]
    fn version_two_journal_with_tightened_payloads_is_refused_by_the_version_fence() {
        let mut run = fresh("tree-A");
        let _ = reserve(&mut run, "A");
        run.approve_budget(approval(
            "A",
            ceiling(1_000, 1_000, 1_000, 2),
            estimate(10, 1, 1),
        ))
        .unwrap();

        // A version-2 journal can legally carry eight records for one attempt
        // and 200-byte actor and evidence fields: both were accepted before the
        // budget journal tightened them.
        let field = "x".repeat(200);
        let mut legacy = tampered(&stored(&run));
        let events = legacy["events"].as_array_mut().unwrap();
        for _ in 0..8 {
            let sequence = events.len() as u64 + 1;
            events.push(json!({
                "sequence": sequence,
                "kind": {"budget_recorded": {
                    "attempt": "A",
                    "currency": "USD",
                    "cost_micros": 1,
                    "input_tokens": 1,
                    "output_tokens": 1,
                    "actor": field.clone(),
                    "evidence": field.clone()
                }}
            }));
        }
        legacy["version"] = json!(2);
        let legacy: Checkpoint = serde_json::from_value(legacy).unwrap();

        // The version fence refuses the journal outright; no stored event is
        // judged against the tightened bounds.
        let fence = "unsupported lifecycle checkpoint version";
        assert_eq!(
            Run::restore(legacy.clone(), context("tree-A"), ObjectFormat::Sha1)
                .unwrap_err()
                .to_string(),
            fence
        );
        assert_eq!(
            ArchivedRun::replay_readonly(legacy.clone(), None, ObjectFormat::Sha1)
                .unwrap_err()
                .to_string(),
            fence
        );

        // Read under the current schema, the same payload is refused per event:
        // it is the fence, not a payload check, that refuses the old journal.
        let mut current = tampered(&legacy);
        current["version"] = json!(CHECKPOINT_VERSION);
        let current: Checkpoint = serde_json::from_value(current).unwrap();
        assert_eq!(
            Run::restore(current, context("tree-A"), ObjectFormat::Sha1).unwrap_err(),
            LifecycleError::BUDGET_RECORD_INVALID
        );
    }

    #[test]
    fn archived_replay_reproduces_budget_status_without_authority() {
        let mut run = fresh("tree-A");
        let _ = reserve(&mut run, "A");
        let frozen = ceiling(10_000, 1_000, 1_000, 2);
        run.approve_budget(approval("A", frozen, estimate(500, 50, 50)))
            .unwrap();
        run.record_budget(record("A", Some(400), Some(40), None))
            .unwrap();
        let status = run.budget_status();
        assert_eq!(status.unknown_attempts, 1);

        let checkpoint = stored(&run);
        let archived = ArchivedRun::replay_readonly(checkpoint, None, ObjectFormat::Sha1).unwrap();
        assert_eq!(archived.run().budget_status(), status);
        assert_eq!(archived.events(), run.events());
        // `ArchivedRun` only hands out `&Run`; approve_budget and record_budget
        // require `&mut Run`, so the archive cannot add a budget event.
        assert_eq!(
            archived
                .events()
                .iter()
                .filter(|event| matches!(
                    event.kind,
                    EventKind::BudgetApproved(_) | EventKind::BudgetRecorded(_)
                ))
                .count(),
            2
        );
    }

    fn plan_digest_of(run: &Run) -> String {
        crate::routing::compile::plan_digest(run.validated_plan()).unwrap()
    }

    fn activation(run: &Run, policy: &str) -> RoutingActivation {
        RoutingActivation {
            policy_digest: policy.into(),
            plan_digest: plan_digest_of(run),
            actor: "operator".into(),
            evidence: "policy-file".into(),
        }
    }

    fn route(index: u8) -> RouteBinding {
        RouteBinding {
            intent: RouteIntent::Primary,
            chain_index: index,
            provider: "host-m-a".into(),
            model: "model-a".into(),
        }
    }

    fn routed(run: &mut Run, task: &str) -> Reservation {
        let reservation = run.reserve_routed(task, route(0)).unwrap();
        run.apply_trusted(TrustedAction::ReservationPersisted(reservation.clone()))
            .unwrap();
        reservation
    }

    #[test]
    fn activation_opts_a_run_into_version_four_and_routes_the_reservation() {
        let mut run = fresh("tree-A");
        let policy = "b".repeat(64);
        let start = activation(&run, &policy);
        run.activate_routing(start).unwrap();
        assert_eq!(run.routing_policy_digest(), Some(policy.as_str()));

        let _ = routed(&mut run, "A");
        let checkpoint = stored(&run);
        assert_eq!(checkpoint.version(), ROUTING_CHECKPOINT_VERSION);
        // activation, Reserved, routed marker, ReservationPersisted
        assert_eq!(checkpoint.events().len(), 4);

        let archived = ArchivedRun::replay_readonly(checkpoint, None, ObjectFormat::Sha1).unwrap();
        assert_eq!(
            archived.run().routing_policy_digest(),
            Some(policy.as_str())
        );
        assert_eq!(archived.run().dispatches(), 1);
        assert_eq!(archived.run().occupied_slots(), 1);
        // One parallel slot is occupied by the routed attempt.
        assert_eq!(archived.run().ready(), vec!["B"]);
    }

    #[test]
    fn an_unrouted_run_keeps_the_version_three_checkpoint() {
        let mut run = fresh("tree-A");
        let _ = reserve(&mut run, "A");
        assert_eq!(stored(&run).version(), CHECKPOINT_VERSION);
    }

    #[test]
    fn a_version_three_journal_refuses_routing_events() {
        let mut run = fresh("tree-A");
        let start = activation(&run, &"b".repeat(64));
        run.activate_routing(start).unwrap();
        let _ = routed(&mut run, "A");

        let mut downgraded = tampered(&stored(&run));
        downgraded["version"] = json!(CHECKPOINT_VERSION);
        let downgraded: Checkpoint = serde_json::from_value(downgraded).unwrap();
        let error = ArchivedRun::replay_readonly(downgraded, None, ObjectFormat::Sha1).unwrap_err();
        assert_eq!(error, LifecycleError::ROUTING_EVENTS_REQUIRE_VERSION);
    }

    #[test]
    fn activation_requires_the_run_plan_digest_and_a_clean_journal() {
        let mut run = fresh("tree-A");
        let mut wrong = activation(&run, &"b".repeat(64));
        wrong.plan_digest = "c".repeat(64);
        assert_eq!(
            run.activate_routing(wrong).unwrap_err(),
            LifecycleError::ROUTING_ACTIVATION_INVALID
        );

        let mut short = activation(&run, &"b".repeat(64));
        short.policy_digest = "not-a-digest".into();
        assert_eq!(
            run.activate_routing(short).unwrap_err(),
            LifecycleError::ROUTING_ACTIVATION_INVALID
        );

        let _ = reserve(&mut run, "A");
        let late = activation(&run, &"b".repeat(64));
        assert_eq!(
            run.activate_routing(late).unwrap_err(),
            LifecycleError::ROUTING_ACTIVATION_LATE
        );
    }

    #[test]
    fn activation_is_refused_twice_and_plain_reserve_then_fails_closed() {
        let mut run = fresh("tree-A");
        let first = activation(&run, &"b".repeat(64));
        run.activate_routing(first.clone()).unwrap();
        assert_eq!(
            run.activate_routing(first).unwrap_err(),
            LifecycleError::ROUTING_ACTIVATION_REPEATED
        );
        assert_eq!(
            run.reserve("A").unwrap_err(),
            LifecycleError::ROUTING_REQUIRED
        );
    }

    #[test]
    fn a_routed_reservation_requires_activation_and_valid_binding() {
        let mut run = fresh("tree-A");
        assert_eq!(
            run.reserve_routed("A", route(0)).unwrap_err(),
            LifecycleError::ROUTING_ACTIVATION_REQUIRED
        );

        let start = activation(&run, &"b".repeat(64));
        run.activate_routing(start).unwrap();

        let mut blank = route(0);
        blank.provider = " ".into();
        assert_eq!(
            run.reserve_routed("A", blank).unwrap_err(),
            LifecycleError::ROUTING_BINDING_INVALID
        );

        let mut long = route(0);
        long.model = "m".repeat(129);
        assert_eq!(
            run.reserve_routed("A", long).unwrap_err(),
            LifecycleError::ROUTING_BINDING_INVALID
        );

        assert_eq!(
            run.reserve_routed("A", route(9)).unwrap_err(),
            LifecycleError::ROUTING_BINDING_INVALID
        );
        assert_eq!(
            serde_json::to_value(RouteIntent::Fallback).unwrap(),
            json!("fallback")
        );
    }

    #[test]
    fn new_reservations_require_the_index_of_their_intent() {
        let mut run = fresh("tree-A");
        run.activate_routing(activation(&run, &"b".repeat(64)))
            .unwrap();
        let before = stored(&run);
        for (intent, index) in [
            (RouteIntent::Primary, 1),
            (RouteIntent::Fallback, 0),
            (RouteIntent::Fallback, 9),
            (RouteIntent::Escalation, 1),
        ] {
            assert_eq!(
                run.reserve_routed(
                    "A",
                    RouteBinding {
                        intent,
                        ..route(index)
                    }
                )
                .unwrap_err(),
                LifecycleError::ROUTING_BINDING_INVALID
            );
            assert_eq!(stored(&run), before);
        }
        for (intent, index) in [
            (RouteIntent::Fallback, 1),
            (RouteIntent::Fallback, 8),
            (RouteIntent::Escalation, 0),
        ] {
            let mut run = fresh("tree-A");
            run.activate_routing(activation(&run, &"b".repeat(64)))
                .unwrap();
            run.reserve_routed(
                "A",
                RouteBinding {
                    intent,
                    ..route(index)
                },
            )
            .unwrap();
        }
    }

    #[test]
    fn a_version_four_journal_requires_an_activation() {
        let run = fresh("tree-A");
        let mut empty = tampered(&stored(&run));
        empty["version"] = json!(ROUTING_CHECKPOINT_VERSION);
        let empty: Checkpoint = serde_json::from_value(empty).unwrap();
        assert_eq!(
            ArchivedRun::replay_readonly(empty, None, ObjectFormat::Sha1).unwrap_err(),
            LifecycleError::ROUTING_JOURNAL_INVALID
        );
    }

    #[test]
    fn a_routed_reservation_must_be_immediately_followed_by_its_marker() {
        let mut run = fresh("tree-A");
        let start = activation(&run, &"b".repeat(64));
        run.activate_routing(start).unwrap();
        let _ = routed(&mut run, "A");

        let mut dangling = tampered(&stored(&run));
        // Keep the activation and the `Reserved` event, drop the routed marker
        // and its later persistence acknowledgement: the journal ends inside
        // the routed transaction.
        dangling["events"].as_array_mut().unwrap().truncate(2);
        let dangling: Checkpoint = serde_json::from_value(dangling).unwrap();
        let error = ArchivedRun::replay_readonly(dangling, None, ObjectFormat::Sha1).unwrap_err();
        assert_eq!(error, LifecycleError::ROUTING_MISMATCH);
    }

    #[test]
    fn a_routed_marker_must_name_the_active_policy() {
        let mut run = fresh("tree-A");
        let start = activation(&run, &"b".repeat(64));
        run.activate_routing(start).unwrap();
        let _ = routed(&mut run, "A");

        let mut mismatched = tampered(&stored(&run));
        let events = mismatched["events"].as_array_mut().unwrap();
        events[2]["kind"]["routing"]["reserved"]["policy_digest"] = json!("c".repeat(64));
        let mismatched: Checkpoint = serde_json::from_value(mismatched).unwrap();
        let error = ArchivedRun::replay_readonly(mismatched, None, ObjectFormat::Sha1).unwrap_err();
        assert_eq!(error, LifecycleError::ROUTING_MISMATCH);
    }
}
