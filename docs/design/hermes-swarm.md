# Hermes profiles and Michael Swarm

Status: proposed design (P5D). Read-only deliverable. No implementation, no source changes,
no model claims, no benchmark results.

Reviewed inputs: `ROADMAP.md`, `ACCEPTANCE_CRITERIA.md`, `FEATURE_MATRIX.md`,
`BENCHMARK_PLAN.md`, `docs/design/routing-mir.md` (§3, §4.4–4.6), `docs/design/srp-performance.md`
(§5 governor, §6.2 evidence reuse), and the shipped code in `crates/metatron-core/src/plan.rs`
(`Mode::limits`) and `crates/metatron-core/src/routing/`.

Implementation is gated on P4 activation (MIR registry + policy activation), P1P (performance
governor integration, evidence reuse), and P2A/P2B (real host adapter and Git gates).

---

## 1. Requirements and non-goals

### 1.1 Requirements

1. Three named profiles — Lightning Fast, Turbo, Extreme — that select existing compile-time
   knobs. A profile is data, not a new scheduler.
2. Every profile compiles through the same deterministic compiler and is re-validated by the
   same core checks. A profile may reorder or bound work; it may not bypass a gate.
3. Michael Swarm: multiple independent tasks in flight at once, bounded by the mode ceiling,
   the profile target and disjoint write scopes.
4. Risk remains a hard gate. High and Critical work keeps mandatory independent review at every
   profile; a profile that removes it is invalid, not fast.
5. Escalation and conductor-approval paths stay separate and bounded (routing §4.5).
6. No performance claim without benchmark evidence produced by `BENCHMARK_PLAN.md`'s matched
   workload, counters included.

### 1.2 Non-goals

- No Hermes in Community. `FEATURE_MATRIX.md` marks Lightning/Turbo/Extreme and Swarm as Pro-only;
  the Community archive must not ship them.
- No adaptive reordering at runtime. Selection stays a table lookup over a frozen policy.
- No mid-run profile change. A profile is compiled into the policy; changing it requires a new run.
- No invented throughput numbers, no skipped verification, no demo data in place of run events.
- Mission Control and agent-facing memory tools remain out of scope (P6 and Pro MVP respectively).

---

## 2. What a profile is

A profile is a named bundle of existing fields, resolved at compile time:

| Field | Source | Effect |
|---|---|---|
| `mode` | plan v2 | Hard ceiling: Lite `(1, 1)`, Standard `(4, 12)`, Orchestra `(10, 40)` — `Mode::limits` |
| `target_parallel` | profile | Wanted concurrency, must be `<=` the mode's parallel ceiling |
| `dispatch_budget` | profile | Wanted dispatch ceiling, must be `<=` the mode's dispatch ceiling and `<=` plan `max_dispatches` |
| `selection_mode` | preset / Pro pool | `locked`, `preferred`, `adaptive` (routing §4.4) |
| `fallback` | preset | `max_fallbacks` `<= 3`, `max_escalations` `<= 1` |
| `spend` | preset / Pro pool | Cost-tier and unknown-cost ceilings, already frozen on first approval |
| `independence` | preset | `identity_only`, `distinct_model`, `distinct_family` |
| `review_gate` | profile | Which task classes require an independent reviewer dispatch |
| `observations` | profile | Target observations per dispatch window (bounded by P1P) |

Two invariants follow directly:

1. A profile can only lower what the mode ceiling already allows. `target_parallel` and
   `dispatch_budget` above the mode limit are a compile refusal, not a clamp — the same rule the
   spend pass already enforces.
2. A profile that would remove a mandatory check, a reviewer-independence rule, or a risk gate is
   refused at compile. Fast is fewer round trips, never less evidence.

`POLICY_ORIGIN` is currently the constant `"community_preset"` in `routing/compile.rs`. Pro
profiles need their own origin, so activation work must let the origin be supplied per compile
rather than defaulted. Until that exists, a Pro profile must not be written to a run journal;
this is an open item in §7.

---

## 3. The three profiles

Numbers below are proposals for review, not measurements. They are the shape the acceptance
criteria test; the values are operator-tunable.

### 3.1 Lightning Fast

For small, low-risk work where a single writer plus mechanical checks is enough.

- `mode`: Standard, `target_parallel` 2, `dispatch_budget` 6.
- `selection_mode`: `preferred`. No adaptive ordering; the operator's order is the order.
- `fallback`: `max_fallbacks` 1, `max_escalations` 1.
- `independence`: `identity_only` permitted only when the plan risk is Low; otherwise refused.
- `review_gate`: independent review for `rendered_review` and `technical_review`; High/Critical
  always reviewed.
- Shape: one to two parallel writers over disjoint scopes plus one verifier. A third concurrent
  writer is refused rather than queued, because the plan is too small to benefit.

### 3.2 Turbo

The default for multi-component work.

- `mode`: Orchestra, `target_parallel` 6, `dispatch_budget` 24.
- `selection_mode`: `adaptive` allowed, frozen at compile; `preferred` remains valid.
- `fallback`: `max_fallbacks` 2, `max_escalations` 1.
- `independence`: `distinct_model` required for reviewer tasks whose authors are in the
  dependency closure.
- `review_gate`: reviewer dispatch per integration point rather than per edit; every required
  check still recorded exactly once.
- Shape: several writers in parallel, one integration, one independent reviewer. Escalation is a
  single attempt-level budget, not a per-task retry loop.

### 3.3 Extreme

The largest legal shape. Orchestra ceiling, highest concurrency, no relaxation of gates.

- `mode`: Orchestra, `target_parallel` 10, `dispatch_budget` 40.
- `selection_mode`: `adaptive` with a latency weight; the score formula is routing §4.4 v1
  unchanged, so a below-`min_samples` model cannot claim a performance advantage.
- `fallback`: `max_fallbacks` 3, `max_escalations` 1.
- `independence`: `distinct_family` for Critical work, `distinct_model` otherwise. A missing
  family makes the obligation unprovable, so the compile is refused — never downgraded silently.
- `review_gate`: at least one independent reviewer per critical path, and a second opinion when
  the governor reports reject-level findings the operator keeps.
- Shape: full wave of writers, explicit join, verification capacity reserved before the wave is
  admitted so the run cannot end with unverified output.

### 3.4 Profile differences are bounded

The three profiles differ only in concurrency target, dispatch budget, selection mode, fallback
caps, evidence expectations and review granularity. They never differ in: which checks exist,
who may be a reviewer, whether risk gates apply, whether spend is frozen, or whether the
checkpoint is valid. Those are edition-independent and profile-independent.

---

## 4. Michael Swarm

Swarm is the execution policy, not a second scheduler. It answers one question per scheduling
observation: which ready tasks may hold a worktree at the same time?

Admission order, evaluated against the frozen policy:

1. `Run::ready` supplies the deterministic ordering (longest successor path, plan-order ties).
2. Take the first `min(target_parallel, mode_parallel, occupied-slot headroom)` eligible tasks.
3. Skip any task whose writes overlap a task already in flight. Cross-task overlap inside one
   wave is the governor's `OverlappingWriters` case; the scheduler serializes it.
4. Skip any task with a non-empty `depends_on` that is not verified.
5. Stop at the dispatch budget. A budget refusal is reported, never silently queued.
6. Hold back verification capacity: a wave may not consume every slot when unresolved tasks
   remain, so the integration step always has room to run.

Swarm never widens the plan. It cannot add a task, merge two tasks, reorder a dependency, or
take a scope outside the task's `writes`. Independent work with disjoint write scopes is the only
thing it accelerates.

---

## 5. Escalation, approval and denial cases

### 5.1 Escalation

Fallback and escalation stay separated (routing §4.5). A transport or model failure advances the
fallback chain without consuming the escalation budget; an attempt failure may escalate once, and
only when the policy allows it. A failed fallback leaves escalation available. A profile that
declares `max_escalations: 0` accepts that attempt failures end the task.

### 5.2 Conductor approval

A conductor-model change is a new run with a new policy and an approval record. It is not an
override, not a profile knob, and not a runtime reorder. Budget-triggered rerouting to a cheaper
model stays off by default; when enabled it is a recorded activation that must still satisfy
every requirement and independence rule, and it can never raise a ceiling.

### 5.3 Independent-review denial cases

Each of these must be a typed refusal or a denial, with a test at every profile:

1. Reviewer model equals an author chain model → denied (`distinct_model`).
2. Reviewer family equals an author family → denied (`distinct_family`).
3. Reviewer family unknown while `distinct_family` is required → compile refused, not guessed.
4. Reviewer is the integrator or the author of the artifact → denied.
5. Reviewer records fewer observations than the task's declared checks → denied.
6. Cached evidence produced by the same runner being verified → not reusable.
7. A profile claims a mandatory check is unnecessary → the profile is invalid.

---

## 6. Benchmark protocol

Any Hermes claim is read off this protocol, not asserted.

Same plan, same repository snapshot, same acceptance criteria, same checks, for every arm:

1. Serial baseline: `target_parallel` 1 under Standard.
2. Normal parallel: current Community behaviour with disjoint scopes and risk-gated review.
3. Lightning Fast, Turbo, Extreme as above.

Recorded per arm: wall time to acceptance, orchestration overhead, dispatch latency, model and
review execution time, dependency wait, integration time, verification time, retry count,
reviewer dispatches, repeated checks, and check coverage. A run that finishes without every
required check and the required review is not an accepted run and does not appear as a speedup.
Report medians with raw samples; state the host, the pinned revision and the model refs.

Evidence reuse (§6.2 of `docs/design/srp-performance.md`) is the largest expected structural win
and is measured separately, because it changes what the journal carries.

---

## 7. Open decisions

1. **Pro origin.** `POLICY_ORIGIN` is a constant; Pro policies need a distinguishable origin
   before any Pro policy is activated.
2. **Where profiles live** — *decided (R5)*: the numbers are not in Community. `metatron-core`
   keeps `ProfileSpec::new`, the fixed review gate, `resolve_spec` and the refusal codes; the
   three bundles and their activation live in the private Pro crates
   (`metatron-pro-hermes`). No cryptographic enforcement is claimed: the boundary is which code
   and data are shipped, and a Community binary has neither the numbers nor a profile-aware CLI
   surface.
3. **Evidence reuse compatibility.** §6.2 adds `profile` and `reused_from` to `CheckObservation`
   inside the journal, which collides with the strict `CHECKPOINT_VERSION == 3` reader. Decide
   before implementing: a v4 journal for runs that reuse evidence, or gated fields.
4. **Verification capacity reservation.** Reserve one slot per wave always, or only when an
   integration task exists.
5. **Governor enforcement.** The governor is report-only today. Profiles assume reject-level
   findings can block admission; that is a separate compatibility decision.

---

## 8. Acceptance mapping

| Acceptance row | What this design provides |
|---|---|
| Hermes: three policies | §3 profile table, compiled through one compiler |
| Escalation/approval cases | §5.1, §5.2 |
| Independent-review denial cases | §5.3, seven enumerated cases |
| No mandatory verification skipped | §2 invariant 2, §3.4, §5.3 case 7 |
| Benchmark evidence precedes claims | §6 protocol, `BENCHMARK_PLAN.md` fixture |
| Routing: Locked/Preferred/Adaptive tested | §2 field table reuses §4.4 modes unchanged |
| Shared performance: no routine model call | Selection stays a frozen table lookup |

This document is not release evidence. It is a design proposal pending review, and it claims no
speedup.
