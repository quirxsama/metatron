# Metatron 4.0 architecture

**Truth before theatre.** Metatron owns orchestration decisions. Rust deterministically validates and records operations; host adapters supply capabilities and observations; agents perform semantic work. A worker report is evidence to inspect, not an authority that can approve itself.

## Boundaries

- Start with an MIT `metatron-core` crate, divided by responsibility (plan, policy, schedule, lifecycle, evidence). Split crates when a separately built consumer or dependency boundary warrants it. Runtime persistence and external I/O must stay outside pure scheduling logic.
- Keep Rust `metatron` CLI and stdio MCP transports thin. The CLI and tools share validation, runtime operations, and structured event projections; the TUI observes those projections. MCP does not itself spawn agents.
- Pro is built in the separate private `metatron-pro` repository using a pinned public core revision. The public dependency graph has no optional private dependency, private URL, or bundled Pro source. Extensions can narrow policy or sort eligible work, but cannot expand scopes, budgets, approvals, or relax verification requirements.
- Keep `metatron/SKILL.md` as the portable entry point. A missing runtime downgrades mechanical enforcement explicitly. Keep the existing Python helper available during migration.

## Plan and schedule

Admit strict 3.0 plan inputs with no version marker and a separately recognized v2 plan shape. Reject unknown fields, versions, role/codename mismatches, and reserved Pro-only options in Community. Use nonempty literal project-relative scopes. Canonical filesystem checks belong to runtime/project-root binding; lexical scope comparison is a scheduling contract only.

Topologically validate once, precompute longest successor paths, use original plan order for ties, and only schedule verified dependencies. Eligible work is capped by both mode limits and approved run limits, excluding conflicting read/write scopes and unsettled write scopes. Pro policy may reorder eligible work, never make an ineligible task eligible. Mode changes must fit both consumed and outstanding resources and may not increase approved ceilings.

## Shared performance contract

Performance is a mandatory Community property, never a Pro-only benefit and never bought by weakening verification, approvals, scope or security gates. The runtime is event-driven: host and store events wake the conductor, routine scheduling and model selection make no LLM call, and polling loops are forbidden. The scheduler already prefers the longest successor chain; extend it with time-aware admission so long-running work starts early, deadlines and timeouts are explicit, and waiting workers do not duplicate checks.

A complexity governor keeps decomposition proportional: task count, documentation volume and test depth scale with risk and surface area, and over-decomposition is rejected rather than rewarded. Parallel work is contract-first with stable interfaces and disjoint scopes, integrated incrementally so downstream tasks start from verified artifacts. Evidence and repeated checks are keyed by immutable artifact digest and check identity, so an identical check on the same digest is reused instead of re-run. Task payloads stay compact and role-scoped.

Measure orchestration overhead separately from worker latency and assert budgets in the benchmark suite. A performance change that removes a mandatory gate fails the release regardless of its timing result.

## Specialist Request Protocol

A worker may ask for another specialist only through a structured request: requester identity and attempt, requested specialist, task, blocker, evidence, attempts already made, proposed scope and expected deliverable. Metatron evaluates it and records exactly one decision: `APPROVE`, `GUIDE`, `REDIRECT`, `DEFER` or `SELF-RESOLVE`. Only Metatron dispatches. Duplicate requests for the same blocker and specialist are collapsed, the number of open requests and their dispatches count against the run budget, and a request can never expand scopes, permissions, approvals or spending. Denials and guidance are durable events so the decision is auditable.

## Routing compiler and model router

Community keeps manual model configuration. A routing preset compiles before orchestration into a deterministic execution policy: role and task class map to a primary, fallback and escalation model with explicit capability and spending constraints. Routine selection performs no model call; the policy is recompiled only when provider availability, model metadata, quotas, budgets, verification requirements or the execution profile materially change.

Pro adds the Model Intelligence Router: discover user-accessible providers and models, maintain a provenance-marked capability registry (strengths, weaknesses, context, tool support, latency, cost, observed task performance) and assign models by role, complexity, availability, budget and historical evidence under `Locked`, `Preferred` or `Adaptive` policy. Unknown capabilities are never invented, approved ceilings are frozen, and a conductor-model change requires explicit permission. Actual and estimated cost stay separate. Routing may not relax verification or permissions in either edition.

## OpenCode SDK adapter

Keep the orchestration engine independent of OpenCode. Integrate through the official OpenCode SDK/API in an adapter rather than forking the host, and verify worker session creation, model selection, event streaming, cancellation, effective permissions and usage telemetry against a pinned version. Preserve Ensemble and native subagent compatibility where the host supports them. Until the capability probe passes, label the adapter experimental and keep effects disabled. Host-specific types stay behind the adapter boundary; the core consumes only the capability contract.

## Lifecycle and persistence

`Pending → Ready → Running → Reported → Integrated → Verified`; failure branches include `Failed`, `Retrying`, `Blocked`, `Cancelled`, `Skipped`. These are task states; dispatch authorization and host reservation observations are separate records. Dependencies advance only after `Verified`. Use a persisted reservation identity per attempt before invoking the host, then bind a confirmed worker handle to it. An ambiguous spawn retains the reservation and halts redispatch until reconciled. A timeout or cancel request is not proof that the worker stopped.

The trusted runtime obtains typed observations from adapters/check runners and binds them to attempt, actor and artifact revision. Reported evidence cannot satisfy an independent-review gate; independence needs distinct author/reviewer identities, an approved reviewer role, and evidence for the integrated revision. Runtime policy validates the observation structure and provenance; a raw string or caller-supplied boolean is insufficient.

For the first durable store, use a versioned local checkpoint, an exclusive lock across read/validate/update, and atomically replace a same-directory temporary file after flushing. Persist state and sequenced events in the same transaction; synchronize the parent directory where supported. Leave the lockfile in place while the store exists. Document platform durability differences and reject unsupported storage semantics. Resume validates the checkpoint, backend identity, host handles and worktree state before rescheduling.

## Host adapter and recovery

- Expose bounded `detect`, `create`, `lookup`, `submit`, `observe`, and `request_stop` operations. Detection authenticates the host and binds its namespace, tested protocol contract, and capabilities to the run. No backend switch once a run has reserved work. An unsupported or unverified capability stays disabled.
- Give host mutations a single per-run driver. The driver persists `Reserved`, `CreateIssued`, `Bound`, and `SubmitIssued` before their corresponding effects; no host I/O under the checkpoint lock. The separate create/submit path requires evidence that creating a child does not start model work. Only a confirmed no-effect result or authenticated positive reconciliation can clear an ambiguous mutation. Never replay submission after a lost acknowledgement.
- Quiescence must cover queued and descendant work that can still write. An abort acknowledgement, empty transcript, or disconnect is insufficient. Confirm stop, then settle and inspect the worktree before releasing conflicting scopes. OpenCode's inherited parent Location must match the assigned workspace.
- Attempt usage is cumulative. Replace a prior observation with a newer attributable observation; never sum repeated polls of the same cumulative value. Keep host-reported, estimated, and unknown usage distinguishable. The 4.0 budget journal records operator-declared figures and an unknown counter; host settlement of reported usage is still unimplemented.
- Local MCP grants are bound to the launched channel and run. Mutations may record authorized intent, but cannot submit host effects, arbitrary commands, approvals, or trusted observations. Worker input cannot choose endpoints, credentials, host handles, permissions, or executable arguments.

OpenCode 2.5.0's child correlation, lost acknowledgements, effective permission precedence, confirmed stop, and usage attribution require a pinned local compatibility probe. Until those checks pass, the native adapter is probe/read-only. This also gates Ensemble independently.

## Local Git inspection

Bind the selected non-bare checkout to canonical top-level, common Git directory and per-worktree Git directory identities, object format and a full baseline OID. Begin with an owner-provisioned detached linked worktree, one active attempt per checkout. Revalidate registration, identity, baseline and effective host location before submission and after quiescence. Do not adopt unknown directories, change the source checkout, or automatically discard dirty work. A clean assigned checkout excludes staged, unstaged, untracked and ignored changes; unknown inspection blocks every candidate that declares a write.

Bind literal scopes component by component, reject links and ambiguous aliases, and bind planning-role Markdown paths as exact regular files or absent leaves beneath safe existing parents. Inspect the entire checkout rather than trusting path-filtered status: fixed Git executable and arguments, controlled environment, bounded NUL-delimited output, and structural baseline-to-candidate delta with paths, modes and object IDs. Verify a full immutable candidate and its scope after authenticated terminal quiescence, then check the independently integrated revision. Unknown outcomes retain the worktree and scope hold. Inspection is not confinement, even with separate worktrees.

The normal controller enforces one open attempt in its bound checkout. It replays passing verification observations in journal order and checks ancestry from the original baseline through each accepted commit. The tip becomes the comparison base for the next scoped delta, not a new run identity. A moved checkout blocks dispatch; divergent candidates fail review. The controller neither resets nor merges checkouts. Reconciliation of an existing session precedes ancestry checks so a broken checkout history cannot strand a running worker.

A failed settlement freezes the task's declared writes, its declared reads and the observed dirty paths. An `Unknown` settlement freezes every candidate write as a whole-tree barrier, because no declared scope can be trusted without an observation. Only a structured `ReleaseWorktreeHold` — a non-empty, bounded list of repository-relative evidence paths plus an evidence reference — clears the freeze. These are ledger invariants: they exclude conflicting tasks from the next ready batch, and they neither prevent nor revert a write. The checkout's Git object format is mandatory at run creation and is not stored in the journal; a checkpoint-v1 restore is re-checked against the runtime-attested format, and lenient fingerprint parsing exists only for that compatibility path.

The core compares supported UTF-8 evidence paths literally; glob-looking names are never expanded. This is a bounded textual grammar, not a complete Linux filename representation: drive-like prefixes and control characters are rejected, non-UTF-8 paths are unrepresentable, and path lists have size and count limits. A future Git consumer must treat incomplete or unrepresentable evidence as `Unknown` rather than omitting it. The release attestation validates shape and bounds, not coverage of the held paths.

## Local MCP

Use newline-delimited JSON-RPC over private stdio, protocol-only stdout and redacted stderr. Support the modern `2026-07-28` discovery and version metadata path or the legacy `2025-11-25` initialization path, with one revision family per process. Require a launch-bound principal outside RPC; no message field supplies identity, run binding or permissions.

The conductor channel may request bounded status and revision-checked ledger mutations for reserve, pause, resume, cancel, and retry. Cancellation does not prove host stop or release scope. A worker channel may only report for its exact authenticated attempt and remains disabled until launch isolation is demonstrated. No transport caller can submit approvals, host effects, terminal or worktree observations, attestations, review, verification or usage. The driver provides trusted observations independently. Strict request shapes and frame limits apply before a transaction; reply success only after durable publication. Ambiguous persistence requires reread and reconciliation.

The current stdio profile accepts only its recognized request `_meta` keys; vendor request metadata is rejected in both protocol families. Well-formed capability extensions in the handshake are accepted within the message limits.

## Dependency decisions

Start with Serde/Serde JSON for wire data; use the standard library for the bounded graph and synchronous policy. Resolve Tokio and an MCP SDK against tested protocol requirements when adding host I/O; evaluate Clap when adding command trees and Ratatui when shipping keyboard-driven terminal views. Structured runtime events are product data; `tracing` is optional diagnostic plumbing, not a substitute for the event log. Declare an MSRV only after testing it.

SQLite with versioned transactions is reserved for Pro project memory and its FTS index. Pro history, analytics and Mission Control consume the same typed event data. The dashboard binds locally and requires authenticated browser sessions, origin checks and CSRF protection for writes.
