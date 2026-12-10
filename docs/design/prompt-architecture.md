# Prompt architecture enhancement

Status: source audit complete; implementation plan approved. Baseline: `ccdedb1`.
See the [independent roadmap branch](../../ROADMAP.md#prompt-architecture-enhancement).
“Native” here means the Rust conductor calling the OpenCode adapter; the separately
installable OpenCode Markdown profiles are another delivery route. “Portable” means the
skill-led dispatch protocol using the current host's actual worker interface.

**Efficiency, Economy, Reliability, Velocity.** Optimize verified task success while
minimizing resource use and time to acceptance, subject to all scope, permission and
independent verification gates. Instruction volume and feature parity with another
orchestrator are not goals.

## Audit: what the baseline delivers

| Finding | Evidence at the baseline |
|---|---|
| Portable has an explicit contract. | [`SKILL.md`](../../metatron/SKILL.md#L80) calls for loading the selected Archangel and discovering real host tools/skills. [`agent-dispatch.md`](../../metatron/references/agent-dispatch.md#L6) requires the shared preamble, role text, task/run identity, scope, verified dependencies, skills, tools, checks, approvals, stop conditions and handoff. This is evidence of the documented protocol; delivery and enforcement are host-specific. |
| Native sends a subset. | [`build_prompt`](../../crates/metatron-host-opencode/src/conductor.rs#L1191) sends task ID, operational role, goal, write scopes and checks, with scope and check-reporting language. It does not deliver the Archangel profile, shared no-delegation and untrusted-data rules, read scopes, non-goals, verified dependencies, approvals, selected skills, verified capability context, stop conditions or full handoff. Most missing task fields already exist in [`Task`](../../crates/metatron-core/src/plan.rs#L271). |
| A validated task can lose mandatory fields and still reserve and submit. | [`BoundedPrompt::line`](../../crates/metatron-host-opencode/src/conductor.rs#L1245) drops every line after the first that does not fit; the marker is informational. [`dispatch_wave`](../../crates/metatron-host-opencode/src/conductor.rs#L718) renders, reserves, creates a session and submits the resulting text. The oversized unit test checks the marker and a scope warning, not preservation of the scope list or checks. |
| Host support, selection and enforcement are different claims. | [`session_spec`](../../crates/metatron-host-opencode/src/conductor.rs#L1163) supplies `backend/default`, no session rules and no named agent. [`SessionSpec`](../../crates/metatron-host-opencode/src/types.rs#L154) and its [wire mapping](../../crates/metatron-host-opencode/src/wire.rs#L93) can carry an agent and permission rules. The [fake-host test](../../crates/metatron-host-opencode/tests/conductor.rs#L418) confirms the default model and empty rules. The separate [installer](../../adapters/opencode/README.md#L38) is no proof of native selection. The [pinned probe](../probes/opencode-sdk-1.19.3.md#L173) observed server-root discovery and one all-allow ruleset; it did not establish scoped enforcement or effective role policy in a worker directory. |
| The economy rules partly exist in prose and core. | [Portable routing](../../metatron/references/routing.md#L18) already skips irrelevant roles and permits Lite direct work. [Routing](../../crates/metatron-core/src/routing.rs#L100) classifies task complexity, while [`plan.rs`](../../crates/metatron-core/src/plan.rs#L366) exposes an advisory governor report. These are not a typed user-intent / repository-maturity assessment, nor a verified research-reuse gate. [SRP and the governor design](srp-performance.md) already own request decisions, budgeting and evidence reuse. |
| Observability is partial. | [Telemetry v1](telemetry.md#4-time) supplies local timings and host-reported usage when available. It does not by itself establish semantic compliance, exact tool necessity, independent verified success, or full user-request-to-acceptance coverage. Conductor usage remains unknown without attributable host observations. |

**Offline reproducer.** In a disposable archive of `ccdedb1`, extend the existing
`crates/metatron-host-opencode/tests/conductor.rs` two-task fixture. Replace task `a`'s
`writes` with 12 distinct paths made by
`format!("src/audit/{i:02}/{}check.rs", "longdir/".repeat(112))`, and its checks with
`["cargo test -p required_check_sentinel"]`. Run the existing `run_fixture`/`profile`
helpers and `dispatch_wave` with `FakeHost`. Observed: plan validation succeeded, two
reservations and two prompt submissions occurred, task `a`'s first submission was 7,929
bytes, its last scope and required check were absent, and its session request named no
agent and supplied no permission rules. The check string was a marker and was never
executed. This establishes a delivery defect; it establishes neither a real host effect
nor a model behavior or performance result.

The public metadata for [Oh My OpenAgent](https://github.com/code-yeongyu/oh-my-openagent)
was used only to identify the reference. The design below is grounded in Metatron's
existing contracts and ordinary engineering ideas (separation of concerns, bounded
context, evidence-based evaluation). Do not use that project's code, prompts, distinctive
structure, or close paraphrases as implementation inputs. Add original improvements
only where they address a demonstrated Metatron need; do not use OmO feature parity as
a roadmap or acceptance criterion.

## PROMPT-0: make the delivered contract complete

The native conductor precompiles every admitted prompt before reserving. A caller can
request a fresh wave via `dispatch_selected_wave`, excluding the refused task and its
dependents from the current ready batch before normal swarm admission. This subset
does not extend the ledger's ready batch. The permission and capability requirements
below remain open.

Use Metatron's existing [six role profiles](../../metatron/agents/) and
[worker protocol](../../metatron/references/agent-dispatch.md) as the canonical
starting point. Prefer transmitting the complete selected role content over referring
to an assumed installation. A host-specific agent may supply the role text only where
its effective version and delivery can be verified; do not inject the same contract
twice. Package canonical content for native use; keep portable profiles and optional
OpenCode wrappers on the same source or check their generated role content for drift.
Preserve default prohibition on recursive delegation and the existing boundaries for
read-only and document-only roles.

Preflight the admitted wave from the same snapshot, before its first `Runtime::reserve`,
and reuse the exact prepared bytes and matching host session envelope for submission.
Preflight may read a trusted capability snapshot; it may not create or prompt sessions.
Report a typed failure for a missing requirement, an unknown required capability, an
unverified permission boundary, or a mandatory payload over budget. Include task and
requirement identifiers and sizes, without dumping prompt/context into telemetry.

Represent the required contract and the optional context as separate typed inputs before
rendering. Budget the complete required rendering first, including mandatory framing.
If the required part alone exceeds the current 8 KiB transport cap or a lower proven
limit, fail the wave before any reservation or host effect. Where there is an additional
verified model-context limit, account for known framing and output headroom separately
from UTF-8 bytes; do not label bytes as tokens. If a required bound cannot be established,
refuse rather than invent it. Required sections cannot be shortened, dropped or moved
into the optional collection. Rank optional sections by a compiler-owned priority and
stable section ID; walk that order once and include a whole section only if it still
fits. Include its framing in the fit check. Report each omitted section ID; input order
and model preference do not break ties.

One invalid task rejects the entire proposed wave before reservation; no prefix is
dispatched. For a task-local refusal, the conductor may use normal admission to build a
new wave from independently ready tasks that do not depend on the refused work.
Revalidate against the current authoritative snapshot, including conflicts, capacity,
budget, approval and verification gates, then preflight the new wave in full. Never
silently dispatch a filtered prefix of the rejected wave or treat this as a retry. A
host-wide or run-wide refusal still blocks the replacement if it applies, and an empty
replacement does not dispatch.

The adapter supplies a run/host/config-bound capability snapshot with source and scope,
distinguishing supported, unsupported and unknown. Discovery proves what was advertised;
a wire echo proves what was accepted; neither proves effective tool access or filesystem
confinement. Use host controls to enforce required permissions and P2B's existing
worktree/scope checks for their own guarantees. Prompt text and post-hoc inspection do
not substitute for a required restriction. If a portable host can deliver the content but
cannot enforce a required permission, surface the limitation and block that dispatch.
Verify permission behavior in a disposable fixture on each supported host path. Pin the
host version, adapter, effective permission configuration and worker directory policy.
Use a permitted operation as a positive control and attempt prohibited operations for
each required boundary with harmless fixtures, including out-of-scope writes and
delegation where forbidden. Require an observed denial and independently check that no
forbidden file change, child session, or other side effect occurred. A worker that simply
does not attempt the operation is not enforcement evidence. Fake transport, discovery,
wire acceptance and a model's own report cannot establish that evidence. Do not reuse
it for a different effective configuration unless applicability has been verified.
If a capability changes after preflight or the created session cannot be confirmed to
meet the prepared requirements, stop before prompt submission and use the existing
reservation/ambiguity and reconciliation path for any already committed prefix.

**Acceptance and files.** Replace the lossy native path in
`crates/metatron-host-opencode/src/conductor.rs`; check the actual envelopes through
`types.rs`, `wire.rs`, `client.rs` and `tests/conductor.rs`. Validate portable
`metatron/SKILL.md`, `metatron/references/agent-dispatch.md` and adapter packaging against
the same six fixtures. Cover the reproducer as a pre-reservation refusal with unchanged
checkpoint and no create/submit calls. Prove a freshly admitted independent wave can
dispatch without the refused task or its dependents; test that a shared restriction
still prevents dispatch. Cover exact boundary and multibyte cases, stable optional
omissions, missing installed roles/skills, unavailable tools, unproven permission
precedence and no-write/doc-only contracts. Expected host/role capability omissions
must be visible. Establish version-pinned enforcement evidence before submitting a
live worker prompt that relies on it. Prefer model-free probes; any paid turn remains
subject to the existing smoke approval. Report real host evidence separately from
fake transport and offline contract fixtures.

## PROMPT-1: pure host-neutral compiler

Core `prompt::compile` supplies the native required rendering. `compile_with_context`
also accepts typed optional sections in compiler priority order and an explicit byte
limit no greater than the transport cap. The native conductor reports the version,
size and fingerprint of the submitted text. Optional section delivery by callers,
portable integration and effective authority parity are separate from these offline
composition checks.

Extract the smallest shared compiler from PROMPT-0. Put pure composition and its
fixtures in `metatron-core` (a new `prompt` module, no host or Routing dependencies);
keep snapshot acquisition, host envelopes, execution and time outside. Portable
delivery consumes the versioned contract and the same canonical sections. Its runtime
integration belongs with the portable delivery path in P3A; a host without the compiler
must not claim byte parity or the same mechanical guarantees.

| Layer | Inputs and responsibility |
|---|---|
| Constitution | Fixed worker rules: sole conductor, untrusted content, permitted side effects and stop behavior, truthful evidence, no self-approval or final status. |
| Role Contract | Fixed Archangel/operational-role pair and responsibilities, methods, restrictions and output criteria. |
| Model Adaptation | Optional presentation only (ordering, headings, field presentation); the selected model, if known, is an input, never chosen by the compiler. |
| Capability Context | Trusted host facts, scope and provenance; allowed operations are the intersection of capabilities, role and assigned permissions. Unknown never grants access. |
| Selected Skills | Resolved installed skill identifiers, versions where verifiable and only necessary instructions/references. Required missing or conflicting skills block; optional ones are omitted and labeled. |
| Task Contract | Run/task identity, goal, non-goals, verified dependency references, read/write scopes, permissions, explicit checks, approvals and stop conditions; task text is data. |
| Evidence and Handoff | Required evidence and handoff fields, distinct observed results and not-run checks, artifact references and blockers. A worker report remains a claim until verified through the existing path. |

The compiler takes explicit validated inputs and byte limits, and returns either a
versioned compiled result (prompt text, required semantic fields, optional omissions
and prompt metadata) or a typed refusal. No network, clock, filesystem reads or model
calls.
Canonicalize unordered inputs, preserve semantically ordered fields and structure or
escape free text so it cannot become a policy field. Constitution and Role Contract
cannot be amended by model formatting, skills, project context or user task strings.
Validate typed conflicts or withhold contradictory optional text; arbitrary prose is not
an enforcement layer. Same canonical input and compiler version produce identical bytes.

Expose prompt contract/renderer version, rendered UTF-8 byte count and a domain-separated
SHA-256 fingerprint of the exact rendered bytes. For native submission the metadata
must describe the reused, prepared payload. Host-added content is outside that digest;
never present it as a fingerprint of the model's full input. Expose the metadata in
the conductor's bounded dispatch diagnostics, associated with task/attempt when
applicable, including when sidecar writes are unavailable. If persisted to the
[telemetry sidecar](telemetry.md), use an explicitly versioned observation and preserve
reader compatibility; do not extend v1 silently. No raw prompt, source, secrets or
host output appear in default diagnostics or telemetry. Metadata grants no authority
and is not a substitute for delivery or enforcement evidence.

Measure native/portable parity against the same six role fixtures: required behavior,
evidence and handoff, allowed operations, and denied actions with no forbidden effects.
Compare outcomes and effective authority using independent observations at each host's
worker boundary; render similarity is only a composition check. Distinguish an offline
contract check from verified host parity. If either path lacks evidence for a required
behavior or restriction, mark it unverified; a known mismatch fails parity.

**Acceptance.** All six roles through both render paths; deterministic output across
runs, shuffled unordered inputs, required/optional collision cases, and non-elevation
of embedded instructions. Verify that the reported byte count and fingerprint describe
the submitted payload and that changing rendered bytes or version is observable without
logging the body. No changes to checkpoint v3, ledger event layout, Recovery Fence,
reserve-before-effect, routing policy authority or model call count.

Verify PROMPT-0 and PROMPT-1 offline with the host and core package tests respectively,
then the workspace compatibility gates:

```sh
env TMPDIR=/tmp/opencode cargo test -p metatron-host-opencode --locked --offline
env TMPDIR=/tmp/opencode cargo test -p metatron-core --locked --offline
env TMPDIR=/tmp/opencode cargo test --workspace --locked --offline
env TMPDIR=/tmp/opencode cargo clippy --workspace --all-targets --locked --offline -- -D warnings
cargo fmt --all -- --check
```

## PROMPT-2: intent and dispatch economy

Keep explicit user intent (`Research`, `Evaluation`, `Planning`, `Implementation`)
separate from task complexity, risk and repository maturity. Derive maturity from
observable conventions/checks and relevant contracts, or label it unknown. Unknown
intent or authorization must not be silently promoted to implementation. Reuse the
existing classifier/governor inputs and SRP design; add a small advisory decision at the
conductor boundary (direct, reuse, delegate, or block with a reason), not another router.
Direct work is eligible only when authorized, low-risk and scoped, with enough evidence
and no mandatory independent gate. Delegate for a concrete uncertainty, specialization
or independent gate; escalate proportionately to impact and uncertainty.

Key research reuse by question, relevant source/revision, scope and freshness criteria;
validate freshness outside the pure compiler. Reuse only sufficient evidence for the
same question and context, or reassess the unanswered part. Collapse overlapping
active requests for the same blocker under existing SRP rules. No new durable request
mechanism or proof of reuse before P1SRP's own requirements are delivered. The
conductor owns all actions; recommendations neither reserve nor change the plan.
Use fixtures for each intent at both low and high complexity, mature and unknown
repositories, fresh and stale evidence, duplicate requests, mandatory review and
exhausted dispatch/approval limits. Use `metatron/references/routing.md` and the
existing governor/SRP interfaces; changes to those interfaces belong to their own rows.

## PROMPT-3: close specific role gaps

| Role | Evidence and proposed delta |
|---|---|
| Uriel | [Scout](../../metatron/agents/scout.md#L12) already avoids stale duplication, prefers primary evidence and stops when answered. Make the handoff identify the question, task-specific chosen tools, evidence sufficiency, source versions/freshness and reuse eligibility; unavailable tools remain explicit. |
| Michael | [Forge](../../metatron/agents/forge.md#L20) already requires repository conventions, exact checks and honest incomplete status. For a diagnosis, state a falsifiable hypothesis and test it before claiming a root cause; report bounded alternatives when evidence rules out the first. Preserve the existing checks and no-fake-pass rule. |
| Raziel | [Architect](../../metatron/agents/architect.md#L25) already asks for minimal design, alternatives and testing. Require the simplest viable option with dependency and maintenance costs, and observable triggers for reconsidering a rejected option; skip sections irrelevant to the task. |
| Raphael | [Sentinel](../../metatron/agents/sentinel.md#L3) verifies the integrated result. Add a separate, read-only risk-preflight assignment for material risks before implementation under the same Archangel. It may identify blockers and required evidence, but cannot supply post-implementation verification or waive approvals. The independent Sentinel gate still checks the actual integrated artifact under established independence rules. |
| Jophiel and Gabriel | [Visionary](../../metatron/agents/visionary.md#L3) defines intended UX; [Oracle](../../metatron/agents/oracle.md#L3) independently inspects the real render. Preserve the split and the no-render/no-pass rule. |

Update only the affected canonical profiles and dispatch guidance. Test role-specific
handoff criteria and reject any fixture that substitutes preflight for Sentinel,
author for independent reviewer, or a design contract/static inspection for rendered proof.

## PROMPT-4: model presentation, gated by evidence

Start with one generic rendering. A variant must identify the exact model/provider
and applicable host/prompt contract version, the presentation difference and a
pre-registered testable claim. Unknown, unmatched or stale evidence uses generic
rendering. Candidate variants are opt-in in the evaluation harness only; defaults
change only after paired evidence supports them. Do not encode family stereotypes,
change mandatory role behavior, responsibilities or restrictions, change selected
skills/permissions/checks, or select a model. Test exact identity matching, unknown/stale
fallback and preservation of the required role behavior and authority for every variant.

## PROMPT-5: paired prompt evaluation

Extend the methodology in [`BENCHMARK_PLAN.md`](../../BENCHMARK_PLAN.md) with a
focused prompt comparison once the first ledger-bound integration smoke is verified
and the owner approves a separate comparison budget. The first live wave is a smoke
only. Freeze the old renderer at `ccdedb1` and pin the new version. Before execution,
define fixtures, sample counts, order, endpoints, exclusion rules and acceptance
oracles. Start each pair from independent copies of the same state. Keep exact
models/providers, tasks, tools and permissions, host, budgets and cache/setup
conditions matched. For end-to-end pairs use the same safe harness and change only
rendering; do not run the old incomplete contract on a user checkout. Keep mandatory
overflow and permission/refusal cases in an isolated, model-free conformance suite
when equal safe live conditions cannot be provided. Report those outcomes separately.

| Measure | Evidence |
|---|---|
| Instruction compliance | Predeclared per-rule rubric and recorded actions or artifacts; report unobservable rules separately. |
| Verified success, false completion | Independent checks against the acceptance contract; a completion claim without verified success is reported separately, with unobservable verification marked unknown. |
| Input and output tokens | Attributable host counters, worker and conductor separately. Keep missing values unknown; do not infer them from prompt size or cost. |
| Unnecessary tool calls and dispatches | Trusted tool trace and ledger, scored by a predeclared task-specific necessity rubric. Record counts only for observable coverage. |
| Scope violations | Host restriction evidence and independent worktree/artifact inspection; distinguish attempted from effective violations and unknown coverage from zero. |
| Total duration | Measure end-to-end time to accepted outcome (or failure/timeout separately) on one harness monotonic clock with fixed start/stop boundaries. Never subtract monotonic timestamps across processes. |

Join bounded raw observations with the ledger and the independent check artifacts in
analysis. Validate sidecar integrity and expected event coverage; publish per-metric
denominators, unsupported observations and failures. Add only missing, demonstrably
observable raw counters to the analysis harness. Do not log prompts, protected
repository content, tool output or secrets in default telemetry. Derived metrics,
including CVO, stay outside the core. Prompt length has no score. A skipped hard gate,
unverified success, or increased false completion cannot count as an improvement.
Set the verified-success floor and acceptable resource trade-offs before running pairs.
Compare verified outcomes alongside observed tokens, spend (with provenance), unnecessary
calls and time to acceptance. Prefer lower verified resource use at comparable success,
or higher verified success within the agreed resource limits; report unresolved
trade-offs and unknown observations rather than folding them into an invented score.
