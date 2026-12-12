use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io;
use std::marker::PhantomData;

use serde::de::{MapAccess, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Deserializer, Serialize};

const PLAN_VERSION: u64 = 2;
const MAX_PLAN_BYTES: usize = 256 * 1024;
const MAX_SCOPES_PER_PLAN: usize = 512;
const MAX_SCOPES_PER_TASK: usize = 64;
/// Maximum byte length of one declared read/write scope.
pub const MAX_SCOPE_BYTES: usize = 1024;

/// Why a declared read or write scope is not a literal repository-relative path.
///
/// This is planning-time lexical validation only. Real enforcement is a separate
/// filesystem and Git check performed by the runtime against a bound project
/// root: links, case/Unicode aliases, renames and directory-vs-file ambiguity
/// cannot be decided from the scope text. See [`crate::worktree`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeError {
    /// The scope is an empty string.
    Empty,
    /// The scope exceeds [`MAX_SCOPE_BYTES`] UTF-8 bytes.
    TooLong,
    /// The scope starts with `/` or `\`.
    Absolute,
    /// The scope starts with a Windows drive prefix such as `C:`.
    DriveLetter,
    /// The scope starts with Git pathspec magic (`:` or `:(...)`).
    PathspecMagic,
    /// The scope starts with `!`, which Git pathspecs read as a negation.
    Negation,
    /// The scope starts with `^`, which Git pathspecs read as an exclusion.
    Exclusion,
    /// The scope ends with `/`, which could denote a directory rather than a file.
    TrailingSeparator,
    /// The scope contains `//` or another empty path component.
    EmptyComponent,
    /// The scope is `.`, the whole repository.
    DotOnly,
    /// The scope contains a `.` component.
    DotComponent,
    /// The scope contains a `..` component; lexical normalization is never applied.
    ParentTraversal,
    /// The scope contains a NUL byte.
    Nul,
    /// The scope contains an ASCII control character.
    Control,
    /// The scope contains a non-ASCII character.
    NonAscii,
    /// The scope contains Git glob syntax (`*`, `?`, `[`, `]`).
    Glob,
    /// The scope contains a character that is not portable across supported hosts.
    ReservedCharacter,
    /// A component starts with a space.
    LeadingSpace,
    /// A component ends with a space or a dot.
    TrailingSpaceOrDot,
    /// A component names Git metadata (`.git`).
    GitMetadata,
    /// A component is a reserved DOS device name, with or without an extension.
    ReservedName,
}

impl fmt::Display for ScopeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "scope is empty",
            Self::TooLong => "scope is too long",
            Self::Absolute => "scope is absolute",
            Self::DriveLetter => "scope starts with a drive letter",
            Self::PathspecMagic => "scope uses Git pathspec magic",
            Self::Negation => "scope uses Git pathspec negation",
            Self::Exclusion => "scope uses Git pathspec exclusion",
            Self::TrailingSeparator => "scope has a trailing separator",
            Self::EmptyComponent => "scope has an empty component",
            Self::DotOnly => "scope is the repository root",
            Self::DotComponent => "scope contains a '.' component",
            Self::ParentTraversal => "scope contains a '..' component",
            Self::Nul => "scope contains NUL",
            Self::Control => "scope contains a control character",
            Self::NonAscii => "scope contains a non-ASCII character",
            Self::Glob => "scope contains glob syntax",
            Self::ReservedCharacter => "scope contains a reserved character",
            Self::LeadingSpace => "a scope component starts with a space",
            Self::TrailingSpaceOrDot => "a scope component ends with a space or dot",
            Self::GitMetadata => "scope names Git metadata",
            Self::ReservedName => "a scope component is a reserved device name",
        })
    }
}

impl std::error::Error for ScopeError {}

/// Validates one declared scope as a literal repository-relative POSIX path.
///
/// This is planning-time lexical validation only; the scheduler compares scope
/// text. It does not resolve the path, follow links, inspect case sensitivity or
/// ask Git what the pathspec means. Real enforcement is a separate filesystem
/// and Git check against a bound project root, and inspection is not
/// confinement. A trailing separator is rejected because it could denote a
/// directory; an ordinary directory scope without one (such as `src`) remains
/// accepted, so the runtime must still decide file-versus-directory policy.
pub fn validate_scope(path: &str) -> Result<(), ScopeError> {
    let bytes = path.as_bytes();
    if bytes.is_empty() {
        return Err(ScopeError::Empty);
    }
    if bytes.len() > MAX_SCOPE_BYTES {
        return Err(ScopeError::TooLong);
    }
    if bytes[0] == b'/' || bytes[0] == b'\\' {
        return Err(ScopeError::Absolute);
    }
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(ScopeError::DriveLetter);
    }
    match bytes[0] {
        b':' => return Err(ScopeError::PathspecMagic),
        b'!' => return Err(ScopeError::Negation),
        b'^' => return Err(ScopeError::Exclusion),
        _ => {}
    }
    if bytes[bytes.len() - 1] == b'/' {
        return Err(ScopeError::TrailingSeparator);
    }
    for &byte in bytes {
        match byte {
            0 => return Err(ScopeError::Nul),
            b'*' | b'?' | b'[' | b']' => return Err(ScopeError::Glob),
            b'\\' | b'<' | b'>' | b'|' | b'"' | b'~' | b':' => {
                return Err(ScopeError::ReservedCharacter);
            }
            byte if byte.is_ascii_control() => return Err(ScopeError::Control),
            byte if !byte.is_ascii() => return Err(ScopeError::NonAscii),
            _ => {}
        }
    }
    if path == "." {
        return Err(ScopeError::DotOnly);
    }
    for part in path.split('/') {
        if part.is_empty() {
            return Err(ScopeError::EmptyComponent);
        }
        if part == "." {
            return Err(ScopeError::DotComponent);
        }
        if part == ".." {
            return Err(ScopeError::ParentTraversal);
        }
        if part.starts_with(' ') {
            return Err(ScopeError::LeadingSpace);
        }
        if part.ends_with([' ', '.']) {
            return Err(ScopeError::TrailingSpaceOrDot);
        }
        if part.eq_ignore_ascii_case(".git") {
            return Err(ScopeError::GitMetadata);
        }
        if reserved_name(part) {
            return Err(ScopeError::ReservedName);
        }
    }
    Ok(())
}

fn reserved_name(part: &str) -> bool {
    // DOS device names remain reserved with extensions (and spaces before them).
    let stem = part
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || matches!(
        stem.as_bytes(),
        [b'C', b'O', b'M', b'0'..=b'9'] | [b'L', b'P', b'T', b'0'..=b'9']
    )
}

/// Native v2 wire data. Deserialize requires an explicit version; use
/// [`ValidatedPlan::parse`] for legacy import and [`ValidatedPlan::new`] to validate
/// typed data before trusting its policy or graph.
///
/// Decoded plans are limited to 256 KiB of compact v2 JSON, 512 read and write
/// scopes combined, 64 combined per task, and 1024 bytes per scope. These are plan
/// limits, not a guarantee that the full checkpoint will fit. When decoding via
/// Serde directly, the caller must also bound the input (Serde sees decoded fields,
/// not the byte length of the enclosing document).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Object<WirePlan>")]
pub struct Plan {
    pub plan_version: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub objective: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub risk: Option<Risk>,
    pub approvals: Vec<String>,
    pub notes: Vec<String>,
    pub mode: Mode,
    pub max_parallel: usize,
    pub max_dispatches: usize,
    pub tasks: Vec<Task>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WirePlan {
    #[serde(default, deserialize_with = "present")]
    plan_version: Option<u64>,
    #[serde(default, deserialize_with = "present")]
    run_id: Option<String>,
    #[serde(default, deserialize_with = "present")]
    objective: Option<String>,
    #[serde(default, deserialize_with = "present")]
    risk: Option<Risk>,
    #[serde(default, deserialize_with = "deserialize_approvals")]
    approvals: Vec<String>,
    #[serde(default)]
    notes: Vec<String>,
    mode: Mode,
    max_parallel: usize,
    max_dispatches: usize,
    tasks: Vec<Object<Task>>,
}

impl WirePlan {
    fn into_plan(self, allow_legacy: bool) -> Result<Plan, PlanError> {
        match self.plan_version {
            Some(PLAN_VERSION) => {}
            Some(other) => return Err(unsupported_version(other)),
            None if allow_legacy => {}
            None => return Err(PlanError::Invalid("missing plan_version".into())),
        }
        Ok(Plan {
            plan_version: PLAN_VERSION,
            run_id: self.run_id,
            objective: self.objective,
            risk: self.risk,
            approvals: self.approvals,
            notes: self.notes,
            mode: self.mode,
            max_parallel: self.max_parallel,
            max_dispatches: self.max_dispatches,
            tasks: self.tasks.into_iter().map(|task| task.0).collect(),
        })
    }
}

impl TryFrom<Object<WirePlan>> for Plan {
    type Error = PlanError;

    fn try_from(Object(wire): Object<WirePlan>) -> Result<Self, Self::Error> {
        let plan = wire.into_plan(false)?;
        validate_size(&plan)?;
        Ok(plan)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub id: String,
    pub role: Role,
    pub archangel: Archangel,
    pub goal: String,
    #[serde(default)]
    pub non_goals: Vec<String>,
    pub depends_on: Vec<String>,
    pub reads: Vec<String>,
    pub writes: Vec<String>,
    pub checks: Vec<String>,
    pub skills: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_approvals")]
    pub approvals: Vec<String>,
    #[serde(default)]
    pub stop_conditions: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Lite,
    Standard,
    Orchestra,
}

impl Mode {
    /// Hard ceilings as `(max_parallel, max_dispatches)`.
    pub const fn limits(self) -> (usize, usize) {
        match self {
            Self::Lite => (1, 1),
            Self::Standard => (4, 12),
            Self::Orchestra => (10, 40),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    Low,
    Medium,
    High,
    Critical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Role {
    Scout,
    Visionary,
    Architect,
    Forge,
    Oracle,
    Sentinel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Archangel {
    Uriel,
    Jophiel,
    Raziel,
    Michael,
    Gabriel,
    Raphael,
}

#[derive(Debug)]
pub enum PlanError {
    Json(serde_json::Error),
    Invalid(String),
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(error) => error.fmt(f),
            Self::Invalid(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for PlanError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(error) => Some(error),
            Self::Invalid(_) => None,
        }
    }
}

fn unsupported_version(version: u64) -> PlanError {
    PlanError::Invalid(format!("unsupported plan_version: {version}"))
}

/// Version of the complexity-governor report policy.
pub const GOVERNOR_POLICY_VERSION: u32 = 1;

/// Whether a governor finding is advisory or, in a later enforcement slice, blocking.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GovernorSeverity {
    Reject,
    Warn,
}

/// The deterministic findings currently produced by the governor report.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GovernorCode {
    TaskCount,
    WriterCount,
    PlanningTaskCount,
    DocScopeCount,
    ChecksPerTask,
    VerificationTaskCount,
    ScoutTaskCount,
    DuplicateWork,
    OverlappingWriters,
}

/// One deterministic governor finding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GovernorFinding {
    pub code: GovernorCode,
    pub severity: GovernorSeverity,
    pub measured: usize,
    pub limit: usize,
    /// Task ids in plan order and, for overlap findings, the first overlapping scope pair.
    pub evidence: Vec<String>,
}

/// Deterministic, serializable governor report. It is recomputable from the plan
/// and the policy version; it is not persisted in a checkpoint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GovernorReport {
    pub policy_version: u32,
    pub findings: Vec<GovernorFinding>,
}

impl GovernorReport {
    /// True when a finding has [`GovernorSeverity::Reject`]. This is informational
    /// until a later slice wires rejection into plan admission.
    pub fn rejected(&self) -> bool {
        self.findings
            .iter()
            .any(|finding| finding.severity == GovernorSeverity::Reject)
    }

    pub fn warnings(&self) -> impl Iterator<Item = &GovernorFinding> {
        self.findings
            .iter()
            .filter(|finding| finding.severity == GovernorSeverity::Warn)
    }
}

#[derive(Debug)]
pub struct ValidatedPlan {
    plan: Plan,
    priority: Vec<usize>,
}

impl ValidatedPlan {
    /// Accepts an unversioned 3.0 plan or an explicit v2 plan, as a JSON object.
    /// Checks the 256 KiB raw UTF-8 limit, including whitespace, before decoding.
    pub fn parse(source: &str) -> Result<Self, PlanError> {
        if source.len() > MAX_PLAN_BYTES {
            return Err(PlanError::Invalid(format!(
                "plan input exceeds {MAX_PLAN_BYTES} JSON bytes"
            )));
        }
        let Object(wire) =
            serde_json::from_str::<Object<WirePlan>>(source).map_err(PlanError::Json)?;
        Self::new(wire.into_plan(true)?)
    }

    /// Revalidates owned wire data, such as a plan restored from a checkpoint.
    pub fn new(plan: Plan) -> Result<Self, PlanError> {
        if plan.plan_version != PLAN_VERSION {
            return Err(unsupported_version(plan.plan_version));
        }
        validate_size(&plan)?;
        for (name, value) in [("run_id", &plan.run_id), ("objective", &plan.objective)] {
            if value.as_ref().is_some_and(String::is_empty) {
                return Err(PlanError::Invalid(format!("{name} must not be empty")));
            }
        }
        if !nonblank_unique(&plan.approvals) {
            return Err(PlanError::Invalid(
                "plan approvals contain blank or duplicate entries".into(),
            ));
        }
        let (parallel, dispatches) = plan.mode.limits();
        for (field, count, limit) in [
            ("max_parallel", plan.max_parallel, parallel),
            ("max_dispatches", plan.max_dispatches, dispatches),
            ("task count", plan.tasks.len(), plan.max_dispatches),
        ] {
            if !(1..=limit).contains(&count) {
                return Err(PlanError::Invalid(format!("{field}: expected 1..={limit}")));
            }
        }
        for task in &plan.tasks {
            validate_task(task)?;
        }
        let priority = graph_priority(&plan.tasks)?;
        Ok(Self { plan, priority })
    }

    /// Deterministic advisory report over this validated plan.
    ///
    /// Computed on demand so checkpoint replay and scheduling do not pay for
    /// a report they do not use.
    pub fn governance(&self) -> GovernorReport {
        assess(&self.plan)
    }

    /// The normalized v2 wire data, retaining the original task order.
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// Selects task IDs by longest successor path, breaking ties in plan order.
    ///
    /// Pass only independently `verified` IDs, `active` IDs for all reservations and
    /// unsettled scope holders, and `eligible` IDs after lifecycle and approval checks.
    /// `slots` and `remaining_dispatches` are the state's already-available bounds
    /// (after accounting for outstanding and consumed resources). Each active ID
    /// also occupies one slot under the plan's concurrency cap. An unknown active
    /// ID or an ID marked both active and verified prevents all selection.
    ///
    /// Scope comparison is lexical only; this does not authorize dispatch or replace
    /// runtime project binding and filesystem checks.
    pub fn ready(
        &self,
        verified: &[&str],
        active: &[&str],
        eligible: &[&str],
        slots: usize,
        remaining_dispatches: usize,
    ) -> Vec<&str> {
        let active: HashSet<_> = active.iter().copied().collect();
        if verified.iter().any(|id| active.contains(id)) {
            return Vec::new();
        }
        let mut occupied: Vec<_> = self
            .plan
            .tasks
            .iter()
            .filter(|t| active.contains(t.id.as_str()))
            .collect();
        let limit = slots
            .min(remaining_dispatches)
            .min(self.plan.max_dispatches)
            .min(self.plan.max_parallel.saturating_sub(occupied.len()));
        let mut batch = Vec::new();
        if limit == 0 || occupied.len() != active.len() {
            return batch;
        }
        for &i in &self.priority {
            let task = &self.plan.tasks[i];
            let id = task.id.as_str();
            if !eligible.contains(&id)
                || verified.contains(&id)
                || active.contains(id)
                || !task
                    .depends_on
                    .iter()
                    .all(|dep| verified.contains(&dep.as_str()))
                || occupied.iter().any(|other| conflicts(task, other))
            {
                continue;
            }
            batch.push(id);
            if batch.len() == limit {
                break;
            }
            occupied.push(task);
        }
        batch
    }
}

/// Builds the deterministic report for a plan. Pure: no model call, no clock, no
/// mutation. Two runs over equal plans produce equal reports.
fn assess(plan: &Plan) -> GovernorReport {
    let tasks = &plan.tasks;
    let mut findings = Vec::new();
    report_count_limits(plan, &mut findings);

    let keys: Vec<WorkKey> = tasks
        .iter()
        .map(|task| WorkKey {
            role: task.role,
            goal: normalized_work_text(&task.goal),
            writes: sorted_writes(task),
        })
        .collect();

    // DuplicateWork: group tasks by role, normalized goal and sorted write set.
    let mut grouped = vec![false; tasks.len()];
    for (i, key) in keys.iter().enumerate() {
        if grouped[i] {
            continue;
        }
        let mut group = vec![i];
        for (j, other) in keys.iter().enumerate().skip(i + 1) {
            if other == key {
                group.push(j);
                grouped[j] = true;
            }
        }
        if group.len() > 1 {
            findings.push(GovernorFinding {
                code: GovernorCode::DuplicateWork,
                severity: GovernorSeverity::Reject,
                measured: group.len(),
                limit: 1,
                evidence: group.iter().map(|&index| tasks[index].id.clone()).collect(),
            });
        }
    }

    // OverlappingWriters: unrelated tasks that write an overlapping scope. The
    // scheduler already serializes them; this only names the missing ordering.
    let ancestors = ancestor_matrix(tasks);
    for (i, first) in tasks.iter().enumerate() {
        for (offset, second) in tasks.iter().enumerate().skip(i + 1) {
            if ancestors[i][offset] || ancestors[offset][i] {
                continue;
            }
            if let Some((left, right)) = first_overlapping_writes(first, second) {
                findings.push(GovernorFinding {
                    code: GovernorCode::OverlappingWriters,
                    severity: GovernorSeverity::Warn,
                    measured: 1,
                    limit: 0,
                    evidence: vec![
                        first.id.clone(),
                        second.id.clone(),
                        left.to_owned(),
                        right.to_owned(),
                    ],
                });
            }
        }
    }

    GovernorReport {
        policy_version: GOVERNOR_POLICY_VERSION,
        findings,
    }
}

fn report_count_limits(plan: &Plan, findings: &mut Vec<GovernorFinding>) {
    use GovernorCode as Code;

    let risk = match plan.risk {
        Some(Risk::Low) => 1,
        None | Some(Risk::Medium) => 2,
        Some(Risk::High) => 3,
        Some(Risk::Critical) => 4,
    };
    let writes: HashSet<_> = plan.tasks.iter().flat_map(|task| &task.writes).collect();
    let writer_count = plan
        .tasks
        .iter()
        .filter(|task| !task.writes.is_empty())
        .count();
    let doc_count = writes.iter().filter(|scope| scope.ends_with(".md")).count();
    let count_roles = |roles: &[Role]| {
        plan.tasks
            .iter()
            .filter(|task| roles.contains(&task.role))
            .count()
    };
    let mut report = |code, measured, limit, task_id: Option<&str>| {
        if measured > limit {
            findings.push(GovernorFinding {
                code,
                severity: GovernorSeverity::Reject,
                measured,
                limit,
                evidence: task_id.map(str::to_owned).into_iter().collect(),
            });
        }
    };

    report(
        Code::TaskCount,
        plan.tasks.len(),
        plan.max_dispatches.min(1 + 2 * writes.len() + 2 * risk),
        None,
    );
    report(
        Code::WriterCount,
        writer_count,
        writes.len().max(1) + 1 + usize::from(risk >= 3),
        None,
    );
    report(
        Code::PlanningTaskCount,
        count_roles(&[Role::Visionary, Role::Architect]),
        risk,
        None,
    );
    report(Code::DocScopeCount, doc_count, risk, None);
    for task in &plan.tasks {
        report(
            Code::ChecksPerTask,
            task.checks.len(),
            2 + 2 * risk,
            Some(&task.id),
        );
    }
    report(
        Code::VerificationTaskCount,
        count_roles(&[Role::Oracle, Role::Sentinel]),
        risk,
        None,
    );
    report(
        Code::ScoutTaskCount,
        count_roles(&[Role::Scout]),
        risk,
        None,
    );
}

#[derive(PartialEq, Eq)]
struct WorkKey {
    role: Role,
    goal: String,
    writes: Vec<String>,
}

fn normalized_work_text(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn sorted_writes(task: &Task) -> Vec<String> {
    let mut writes = task.writes.clone();
    writes.sort();
    writes
}

fn first_overlapping_writes<'a>(a: &'a Task, b: &'a Task) -> Option<(&'a str, &'a str)> {
    a.writes.iter().find_map(|left| {
        b.writes
            .iter()
            .find(|right| scopes_overlap(left, right))
            .map(|right| (left.as_str(), right.as_str()))
    })
}

/// `ancestors[i][j]` is true when task `i` transitively depends on task `j`.
///
/// Validated plans are acyclic; the visited guard keeps a malformed plan from
/// looping if this helper is ever used before graph validation.
fn ancestor_matrix(tasks: &[Task]) -> Vec<Vec<bool>> {
    let mut ids = HashMap::new();
    for (index, task) in tasks.iter().enumerate() {
        ids.entry(task.id.as_str()).or_insert(index);
    }
    let mut ancestors = vec![vec![false; tasks.len()]; tasks.len()];
    for (index, task) in tasks.iter().enumerate() {
        let mut stack: Vec<usize> = task
            .depends_on
            .iter()
            .filter_map(|dependency| ids.get(dependency.as_str()).copied())
            .collect();
        while let Some(parent) = stack.pop() {
            if parent == index || ancestors[index][parent] {
                continue;
            }
            ancestors[index][parent] = true;
            stack.extend(
                tasks[parent]
                    .depends_on
                    .iter()
                    .filter_map(|dependency| ids.get(dependency.as_str()).copied()),
            );
        }
    }
    ancestors
}

fn validate_size(plan: &Plan) -> Result<(), PlanError> {
    let mut total_scopes = 0;
    for task in &plan.tasks {
        let count = task.reads.len() + task.writes.len();
        if count > MAX_SCOPES_PER_TASK {
            return Err(PlanError::Invalid(format!(
                "{:?}: exceeds {MAX_SCOPES_PER_TASK} read/write scopes",
                task.id
            )));
        }
        total_scopes += count;
        if total_scopes > MAX_SCOPES_PER_PLAN {
            return Err(PlanError::Invalid(format!(
                "plan exceeds {MAX_SCOPES_PER_PLAN} read/write scopes"
            )));
        }
        if task
            .reads
            .iter()
            .chain(&task.writes)
            .any(|path| path.len() > MAX_SCOPE_BYTES)
        {
            return Err(PlanError::Invalid(format!(
                "{:?}: scope exceeds {MAX_SCOPE_BYTES} bytes",
                task.id
            )));
        }
    }

    // Check encoded size, including escaping, without allocating a second JSON buffer.
    struct ByteBudget(usize);
    impl io::Write for ByteBudget {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 = self
                .0
                .checked_sub(bytes.len())
                .ok_or(io::ErrorKind::FileTooLarge)?;
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(ByteBudget(MAX_PLAN_BYTES), plan).map_err(|_| {
        PlanError::Invalid(format!(
            "normalized plan exceeds {MAX_PLAN_BYTES} JSON bytes"
        ))
    })
}

/// Whether either task writes a scope the other reads or writes.
pub fn conflicts(a: &Task, b: &Task) -> bool {
    a.writes.iter().any(|x| {
        b.writes
            .iter()
            .chain(&b.reads)
            .any(|y| scopes_overlap(x, y))
    }) || b
        .writes
        .iter()
        .any(|x| a.reads.iter().any(|y| scopes_overlap(x, y)))
}

fn graph_priority(tasks: &[Task]) -> Result<Vec<usize>, PlanError> {
    let mut ids = HashMap::new();
    for (i, task) in tasks.iter().enumerate() {
        if ids.insert(task.id.as_str(), i).is_some() {
            return Err(PlanError::Invalid(format!("duplicate task {:?}", task.id)));
        }
    }
    let mut successors = vec![Vec::new(); tasks.len()];
    let mut incoming = Vec::with_capacity(tasks.len());
    let mut order = Vec::with_capacity(tasks.len());
    for (i, task) in tasks.iter().enumerate() {
        incoming.push(task.depends_on.len());
        if task.depends_on.is_empty() {
            order.push(i);
        }
        for dependency in &task.depends_on {
            let Some(&parent) = ids.get(dependency.as_str()).filter(|&&parent| parent != i) else {
                return Err(PlanError::Invalid(format!(
                    "{:?}: unknown or self dependency {dependency:?}",
                    task.id
                )));
            };
            successors[parent].push(i);
        }
    }
    let mut cursor = 0;
    while let Some(&parent) = order.get(cursor) {
        cursor += 1;
        for &child in &successors[parent] {
            incoming[child] -= 1;
            if incoming[child] == 0 {
                order.push(child);
            }
        }
    }
    if order.len() != tasks.len() {
        return Err(PlanError::Invalid("dependency cycle detected".into()));
    }

    let mut depth = vec![0; tasks.len()];
    for parent in order.into_iter().rev() {
        depth[parent] = successors[parent]
            .iter()
            .map(|&child| depth[child] + 1)
            .max()
            .unwrap_or(0);
    }
    let mut priority: Vec<_> = (0..tasks.len()).collect();
    priority.sort_by_key(|&i| std::cmp::Reverse(depth[i]));
    Ok(priority)
}

fn validate_task(task: &Task) -> Result<(), PlanError> {
    let invalid = |message: &str| PlanError::Invalid(format!("{:?}: {message}", task.id));
    let mut id = task.id.bytes();
    if task.id.len() > 64
        || !id.next().is_some_and(|c| c.is_ascii_alphanumeric())
        || !id.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return Err(invalid("invalid task id"));
    }
    let angel = match task.role {
        Role::Scout => Archangel::Uriel,
        Role::Visionary => Archangel::Jophiel,
        Role::Architect => Archangel::Raziel,
        Role::Forge => Archangel::Michael,
        Role::Oracle => Archangel::Gabriel,
        Role::Sentinel => Archangel::Raphael,
    };
    if task.archangel != angel {
        return Err(invalid("role and archangel do not match"));
    }
    if task.goal.trim().is_empty() || task.checks.is_empty() {
        return Err(invalid("missing goal or checks"));
    }
    for (name, values) in [
        ("depends_on", &task.depends_on),
        ("reads", &task.reads),
        ("writes", &task.writes),
        ("checks", &task.checks),
        ("skills", &task.skills),
        ("approvals", &task.approvals),
    ] {
        if !nonblank_unique(values) {
            return Err(invalid(&format!(
                "{name} contains blank or duplicate entries"
            )));
        }
    }
    for (name, scopes) in [("reads", &task.reads), ("writes", &task.writes)] {
        for path in scopes {
            // `reads: ["."]` is the explicit whole-repository read scope. It is the
            // only place the scheduler's root sentinel is admitted.
            if name == "reads" && path == "." {
                continue;
            }
            validate_scope(path).map_err(|error| {
                invalid(&format!("{name} contains unsafe scope {path:?}: {error}"))
            })?;
        }
    }
    match task.role {
        Role::Scout | Role::Oracle | Role::Sentinel if !task.writes.is_empty() => {
            Err(invalid("read-only role cannot declare writes"))
        }
        // Runtime must bind each .md scope to an exact file, not a directory or link alias.
        Role::Visionary | Role::Architect if task.writes.iter().any(|p| !p.ends_with(".md")) => {
            Err(invalid("planning roles may write only explicit .md scopes"))
        }
        _ => Ok(()),
    }
}

/// Lexical read/write overlap used by the scheduler.
///
/// Two scopes overlap when their `/`-separated components are equal
/// case-insensitively up to the shorter path, or when either is `.`. This is a
/// scheduling contract for declared text, not a filesystem check: it does not
/// resolve links, symlinks, renames, or case-sensitive lookup.
pub(crate) fn scopes_overlap(a: &str, b: &str) -> bool {
    a == "."
        || b == "."
        || a.split('/')
            .zip(b.split('/'))
            .all(|(x, y)| x.eq_ignore_ascii_case(y))
}

fn nonblank_unique(items: &[String]) -> bool {
    items.iter().all(|item| !item.trim().is_empty())
        && items.iter().collect::<HashSet<_>>().len() == items.len()
}

fn deserialize_approvals<'de, D: Deserializer<'de>>(de: D) -> Result<Vec<String>, D::Error> {
    let approvals = Vec::deserialize(de)?;
    if !nonblank_unique(&approvals) {
        return Err(serde::de::Error::custom(
            "approvals contain blank or duplicate entries",
        ));
    }
    Ok(approvals)
}

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(de: D) -> Result<Option<T>, D::Error> {
    T::deserialize(de).map(Some)
}

// Serde structs also accept positional sequences; plans and tasks must be objects.
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct Map<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for Map<T> {
            type Value = Object<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }

        de.deserialize_map(Map(PhantomData))
    }
}
