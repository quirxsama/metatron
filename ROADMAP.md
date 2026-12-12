# Implementation DAG and ledger

Mode: Orchestra, ceilings 10 concurrent workers and 40 dispatches; retries are dispatches. Metatron is sole conductor; native subagents are the selected backend for this development run. Paths below are ownership boundaries, not filesystem enforcement.

| ID | Depends on | Owner | Deliverable and acceptance | Status |
|---|---|---|---|---|
| P0 | — | URIEL + RAZIEL, integrated by Metatron | Audit, official host contracts, edition architecture, baseline, threat/migration/release gates | Delivered; full paid/model outcome trials not run |
| P1A | P0 | MICHAEL | Rust plan graph, legacy plans, role/mode/scope checks, deterministic scheduling; fixture parity and negative tests | Linux: 9 tests passed, including all three shipped fixtures |
| P1A2 | P1A | MICHAEL | Publish the versioned v2 JSON Schema alongside the unchanged v3 schema | 138 Ajv cases passed, including P1H scope bounds; aggregate bounds remain runtime checks |
| P1H | P1A | MICHAEL | Harden native plan decoding, bound inputs, and reject inconsistent scheduler inputs from the preliminary review | Linux: 13 plan tests passed |
| P1S | P0 | MICHAEL | Bounded checkpoint storage, lock/publication and contention tests; schema version at P1I | Linux: 7 tests passed, including competing processes; independent review at P1R |
| P1SH | P1S | MICHAEL | Interrupted writer and uncertain directory-sync checks | Linux: 2 added tests passed; sync failure injected, no power-loss trial |
| P1B | P0 | MICHAEL | Pure lifecycle, reservations, approvals, evidence and sequenced events; test interrupted dispatch and retry guards | Linux: 11 lifecycle tests passed; trusted host evidence is not wired |
| P1B-R | P1B | RAPHAEL | Preliminary independent lifecycle review before the durable runtime join | Delivered: one high and two medium findings; remediation in progress |
| P1B-F | P1B-R | MICHAEL | Immutable verification artifacts and durable negative outcomes | Linux: 14 lifecycle tests passed; closed by P1R |
| P1A-F | P1B-R | MICHAEL | Reject blank and duplicate approval labels at both levels; align native schema | Linux: 15 Rust plan tests and 146 Ajv cases passed; v3 schema unchanged |
| P1I | P1H, P1S, P1B | MICHAEL | Integrate across one validated lifecycle snapshot and reservation transaction, with bounded checkpoint headroom; verify transactional concurrency and recovery | Linux: 49 workspace tests and Clippy passed; closed by P1R |
| P1R | P1I, P1SH, P1A2, P1B-F, P1A-F | RAPHAEL | Integrated technical review, report severity and test evidence | Pass: no Critical; both Highs fixed and re-verified |
| P1D | P1R | RAZIEL | Read-only design: Specialist Request Protocol, complexity governor and shared performance invariants | Delivered: docs/design/srp-performance.md |
| P1P | P1R, P1D | MICHAEL | Complexity governor, event-driven overhead budgets, evidence reuse and time-aware admission; preservation tests for every gate | Started: normal dispatch enforces governor rejections; `measure` aggregates recorded telemetry offline. Comparative evidence, time-aware admission and overhead budgets remain open |
| P1SRP | P1R, P1D | MICHAEL | Structured specialist requests, five decisions, deduplication, bounded dispatches and durable audit | Started: pure decision engine, bounded grants and audit replay tested. No durable runtime or specialist dispatch integration yet |
| P2D | P0 | RAZIEL | Read-only host contract design from Phase 0 findings | Delivered; [contract](ARCHITECTURE.md#host-adapter-and-recovery), no live host probe |
| P2A | P1R, P2D | MICHAEL | Official OpenCode SDK/API capability probe and native adapter; real Linux checks plus independently labeled mocks | Linux: OpenCode 2.5.0 completion, interruption, loss and scoped tools tested. Production driver authority and upstream identity unproven |
| P2B-D | P1B, P1H | RAZIEL | Design the local Git trust boundary and fixture coverage without mutating projects | Delivered; [contract](ARCHITECTURE.md#local-git-inspection), no fixtures run |
| P2B | P1R, P2B-D | MICHAEL | Project binding, Git worktree isolation/inspection, scope checks and recovery; dirty worktree and symlink cases | Delivered: core `583be0f` and independently verified Git consumer `8b16e21`; inspection is not a sandbox |
| P2C-D | P1B, P2D | RAZIEL | Specify stdio negotiation and channel-bound authorization before coding | Delivered; [contract](ARCHITECTURE.md#local-mcp), no host probe |
| P2C | P1R, P2C-D | MICHAEL | Local MCP, tool authorization and protocol tests; mutation cannot fake host observations | Delivered: independently verified; live OpenCode 2.5.0 observer discovery in both protocol families |
| P3A | P2A, P2B | MICHAEL | Portable v4 skill, profile and specialist contracts, named activation, manual model configuration and migration/install path | Started: [portable contract](metatron/references/portable-v4.md), six-role fixtures and installer checks. Host behavior parity remains open |
| P3B | P2A, P2C | MICHAEL | CLI/TUI using runtime projections; JSON errors, keyboard and resize verification | Started: read-only TUI, JSON snapshot and PTY keyboard/resize/restoration checks on Linux. Native dispatch driver remains open |
| P4 | P1R, P4D | RAZIEL → MICHAEL | Separate private build and core pin, project memory, routing compiler, MIR and budget decisions; isolation, determinism and edition parity tests | Started: Pro budget and memory MVP, offline MIR tested against Community policy output, and separate Pro package verified from clean checkouts with an exact public Community pin. Opt-in checkpoint v4 journals activation and routed reservations. `dispatch_routed_wave` sends the requested route on create; the host's resolved echo does not prove the served model. Served-model proof remains open |
| P4D | P1R | RAZIEL | Read-only design: routing preset compiler, MIR registry/policies, recompile triggers and cost separation | Delivered: docs/design/routing-mir.md |
| P5 | P4, P2A, P2B, P1P | MICHAEL | Hermes profiles on the optimized shared core, risk hard gates and swarm; controlled benchmark evidence | Started: Community keeps the profile rules (fixed review gate, spec resolution, refusal codes) and bounded swarm admission; the three knob bundles and their canonical digest ship from the Pro crate `metatron-pro-hermes` (R5 split); not activated; conductor wiring and benchmark evidence pending |
| P5D | P4D | RAZIEL | Read-only design: three Hermes profiles as compile-time knob bundles, Michael Swarm admission, escalation/approval and review-denial cases, benchmark protocol | Delivered: docs/design/hermes-swarm.md |
| P6 | P4, P5, P2C | JOPHIEL → MICHAEL → GABRIEL | Mission Control using real event stream; sessions/CSRF/origin tests and rendered verification | Pending |
| P7 | P3A, P3B, P5, P6 | RAPHAEL | Independent threat-driven audit, end-to-end suites including the 77-minute Kanban regression, benchmark repeatability, entitlement/packaging-negative checks and platform evidence | Pending |
| P8 | P7 | MICHAEL → RAPHAEL | Separate release candidates, checksums/license notices, installers, docs, genuine demos and owner approval | Pending |

Milestone owners above denote the accountable implementation/review handoff, not a commitment to a dedicated agent per row. Each active assignment must carry objective, constraints, read/write scope, dependencies, acceptance checks, skills, evidence, budget and stop conditions. Parallel workers must have disjoint write scopes; integrate serially. Keep remaining dispatches, accepted decisions, observed commands and unresolved blockers here as work lands.

### Next decision: can normal mode deliver a verified result?

The main table has 20 delivered milestones, seven in progress (P1P, P1SRP,
P2A, P3A, P3B, P4, P5) and three pending. These are unweighted rows, including design work.
The prompt branch and [release gates](ACCEPTANCE_CRITERIA.md) are separate.

1. **Exercised offline:** [normal preview and step](README.md#normal-mode-one-decision-per-checkout)
   share one journal and one detached checkout. A trusted embedding can submit
   one task or reconcile existing work. Dispatch enforces governor rejections
   and obtains routed primaries from the verified, unexpired active archive.
   A fake host lost a prompt acknowledgment; two reopens observed live and
   terminal states with one reservation and one prompt. The real Git fixture
   produced a scoped diff and rejected an out-of-scope follow-up. On SHA-1
   and SHA-256 fixtures the driver supplied a worker report, independent
   candidate selection and verification evidence for one commit. Tests cover
   competing reports, HEAD changes, self-review and explicit, bounded rechecks.
   Two consecutive tasks on the same checkout inherit the last verified
   commit. Rollback stops before launch and a sibling history fails review.
   [Grouped dispatch](README.md#start-independent-runs-together) checks every
   run before starting the first worker. Losing an acknowledgment midway
   leaves individual recovery records and blocks resubmission of the group.
   [Join inspection](README.md#check-a-merge-from-independent-runs) checks
   distinct input journals, scopes, exact parents and combined delta.
   The trusted driver gate additionally requires merge-specific joint
   acceptance and independent review. Driver evidence is synthetic in tests.
2. **Exercised live:** the [routed transport probes](docs/probes/opencode-sdk-1.19.3.md)
   reconciled completion and interruption after runtime reopen, each with
   one dispatch. Only the completed turn had a matching assistant message.
   Deleting an idle session and stopping the service produced distinct
   operator reasons without rewriting the checkpoint. Two separate worktrees
   showed overlapping busy sessions, then one completed attempt per ledger.
   A server killed mid-turn retained a single user message after restart.
   A repeated busy observation no longer writes another recovery event on
   each checkout poll. Upstream identity, progress after restart and costs
   are unknown.
   [Two real tool sessions](docs/probes/opencode-sdk-1.19.3.md#14-two-scoped-writes-through-the-normal-controller)
   with a scripted local provider wrote separate files and rejected each
   other's paths. Their exact merge passed a fixture acceptance check.
3. **Next:** bind effective permissions to the production driver configuration
   and authenticate the origin of worker, runner and review evidence.
   The standalone CLI refuses to self-authorize either dispatch or verification.
4. Apply the [normal-mode comparison](BENCHMARK_PLAN.md#normal-mode-decision)
   before optimizing Hermes or building a dashboard around the event stream.

### Historical dispatch ledger

P0 dispatched three native workers, leaving 37 of 40 at that checkpoint. Recorded evidence: all 38 tracked files audited, 20 existing tests passed, two installer syntax checks and Linux dry runs passed, 10 deterministic baseline trials per path. Real provider comparisons require an approved budget. Remote Pro repository creation and marketplace submission are gated on owner approval.

Four additional native dispatches assigned P1A, P1S, P1B and P2D (7 total, 33 remaining). P1B is pure state logic while P1A and P1S proceed in parallel; their runtime join waits at P1I. P2D design does not start native host implementation.

RAPHAEL started an independent review of the plan and store while lifecycle work continues (8 dispatches total, 32 remaining). The integrated review remains a separate gate.

P1A2 was dispatched separately against the completed plan wire contract (9 dispatches total, 31 remaining).

Preliminary review: no confirmed critical/high standalone defect; five medium findings. P1H covers decoding, contradictory inputs and scheduler bounds. P1I must reserve checkpoint space for required events; P2B must enforce exact Markdown-file writes for planning roles. Durability requires a provisioned run directory and crash/ambiguous-sync tests before release. Plan remediation was dispatched (10 total, 30 remaining).

P1SH was dispatched in parallel for checkpoint failure-boundary verification (11 total, 29 remaining).

Schema limit alignment and durable runtime integration were dispatched (13 total, 27 remaining). Before the runtime join, 33 Rust tests passed and workspace Clippy passed with warnings denied on Linux.

Preliminary lifecycle review and read-only worktree and MCP design run alongside the runtime join (16 dispatches total, 24 remaining). Native host implementation still waits for the integrated Phase 1 review.

Lifecycle review identified mutable revision references (high), missing negative verification events (medium), and blank or duplicate approval labels (medium). Both repair assignments dispatched (18 total, 22 remaining); P1R remains gated on them.

P1I received two follow-ups for the lifecycle replay seam (20 dispatches total, 20 remaining). Pure replay and recovery-fence insertion are separate crate-internal operations; runtime custody and size accounting remain in review scope.

P1I delivered with 47 workspace tests and workspace Clippy passing; P1R independent integrated review dispatched (21 total, 19 remaining). Amendment 01 (shared-core performance, SRP, routing compiler/MIR, SDK adapter, real Kanban benchmark) is integrated into the architecture, feature matrix, threat model, acceptance criteria and benchmark plan without restarting completed work. New design rows P1D and P4D will run read-only in parallel with P1R; implementations stay gated on the review.

P1R closed Phase 1 with no Critical finding. Both High findings were fixed by the conductor and re-verified: the host-facing ingress now has public `Attestation::from_trusted_driver` and `AuthenticatedReport::new` constructors, proven usable from a downstream crate by `crates/metatron-core/tests/public_api.rs`, and the capacity model now credits one reconciliation record per open attempt plus a fixed control reserve, so `ReconcileActive` and pause/resume remain writable at full data capacity (`recovery_reconciliation_and_control_events_fit_at_full_capacity`). Observed at the milestone: 49 workspace tests, workspace Clippy with warnings denied, `rustfmt --check` and 21 Python/Ajv cases (Ajv 8.20.0, pinned in `tests/package.json`).

Deferred review findings, recorded rather than fixed: `SettleFailure.worktree` has no dirty/unknown variant and write scopes release unconditionally (P2B owns dirty-worktree policy); plan admission still accepts check-heavy tasks that the current scheduler cannot dispatch; trusted control strings rely on runtime length checks rather than plan-level bounds; fingerprints are not bound to the repository object format and `valid_scope` permits Git pathspec magic (P2B); `Snapshot::run` exposes the projected fence; replay is O(n²) in journal length; verification of real host effects remains unrun.

## Prompt architecture enhancement

This is an additive DAG branch. [Audit, design and acceptance plan](docs/design/prompt-architecture.md).
`PROMPT-*` IDs are distinct from the original `P0`–`P8` milestones. MIR registry and activation
continue on P4 independently. A live run that uses the new contract must pass its host
preflight. The ledger-bound transport probes are integration checks,
separate from the comparison below.

| ID | Depends on | Owner | Deliverable and acceptance | Status |
|---|---|---|---|---|
| PROMPT-AUDIT | P2A | METATRON | Audit native/portable dispatch and pin an offline baseline; reproduce missing mandatory fields through the fake host | Delivered at baseline `ccdedb1`; no live turn |
| PROMPT-0 | PROMPT-AUDIT | MICHAEL → RAPHAEL | Separate required and optional sections; deterministic optional omission; reject the whole invalid wave before reserve, then allow fresh independent admission; verify effective host permission enforcement | Started: native preflight rejects oversized required prompts before the first reservation; explicit replacement waves re-admit independent tasks from a fresh snapshot. Effective host permission enforcement remains open |
| PROMPT-1 | PROMPT-0 | MICHAEL → RAPHAEL | Pure host-neutral compiler; observable prompt size, version and fingerprint; native/portable parity of required behavior and effective authority; isolate from Routing, state and host effects | Started: core renders six canonical roles, budgets whole optional sections in deterministic order, and reports compiled bytes, version and fingerprint. Native passes required content; portable integration and authority parity remain open |
| PROMPT-2 | PROMPT-1, P1D | MICHAEL → RAPHAEL | Intent, complexity and repo maturity evaluated separately; advisory direct/reuse/delegate/block recommendations; preserve governor/SRP gates and deduplication | Planned |
| PROMPT-3 | PROMPT-1 | MICHAEL → RAPHAEL | Evidence-backed role amendments; separate risk preflight from independent review; preserve design/render ownership | Planned |
| PROMPT-4 | PROMPT-1 | MICHAEL → RAPHAEL | Optional evidence-gated model presentation; generic fallback; immutable required role behavior and authority; keep unproven variants out of defaults | Planned |
| PROMPT-5 | PROMPT-2, PROMPT-3, PROMPT-4 | METATRON → RAPHAEL | Owner-approved paired evaluation: optimize independently verified success and observed resource use; match model/task/tools/state and expose missing coverage | Planned; also gated on P1P's raw sidecar and the first ledger-bound integration smoke |

## Phase 2 run (separate orchestration budget)

Phase 1 closed at local commit `0c41499`. Phase 2 starts a new dispatch ledger with a ceiling of 12 dispatches, independent of the Phase 1 ledger (24 used there). Phase 2 owns host integration only: P2A OpenCode adapter, P2B Git/worktree enforcement, P2C local MCP. Design documents from Phase 1 stay reference-only; they are not rewritten unless an implementation contradicts them.

P2A slice 1 dispatched as a read-only offline capability audit of the installed `@opencode-ai/sdk` 1.19.3 and `@opencode-ai/plugin` 1.19.3 against `opencode` v2.5.0, with no network access, no model calls and no live session. Output is `docs/probes/opencode-sdk-1.19.3.md` plus exact TypeScript signatures for the Rust adapter contract. Live probing of worker sessions, cancellation, permissions and usage telemetry remains a separate approval-gated step: it consumes real model usage.

P2A slice 1 closed (Phase 2: 1 of 12 dispatches). Offline audit plus a conductor-run live probe without any model turn resolved four of the ten unknowns. Confirmed: the server requires HTTP Basic auth with user `opencode` and a password that `OPENCODE_SERVER_PASSWORD` sets at launch; the v1 API is not mounted on `opencode serve` v2.5.0 (`/session/{id}` answers with the web UI), so the adapter targets v2 only; per-session `location.directory` is genuinely free and `POST /api/session` is idempotent by `id`; the SDK's `/api/session/{id}/event` does not exist (404) and the durable resumable stream is the experimental `/api/experimental/session/{id}/log?after=&follow=`, while `/api/event` is documented as volatile; `interrupt` returns `{"interrupted": bool}` rather than `204 void`; model and agent discovery are scoped to the server root, not to a session. Remaining unknowns need one model turn: interrupt terminal-event guarantee, permission ruleset suppression, per-prompt model override, mid-turn cost granularity and event parity.

P2A slice 2 closed (Phase 2: 2 of 12 dispatches) with one approval-granted live model turn on `opencode-go/deepseek-v4.1-flash`, recorded in `docs/probes/opencode-sdk-1.19.3.md` section 6. Interrupt during a turn ends the attempt with `session.step.failed` then `session.execution.interrupted {"reason":"user"}` and sets `outcome: interrupted`; `session.idle` does not exist in this version, and an interrupt on an idle session answers `{"interrupted": false}`. An all-`allow` session ruleset suppressed every permission prompt while a real shell tool ran. Per-prompt model override does not exist: the model is session-scoped at create or by `POST /api/session/{id}/model`. Tokens are granular per step, but reported `cost` was 0 for a paid provider, so spend is advisory only. Critically, the experimental durable log never replayed stored events at any `after` value, so recovery must reconcile from session state and the message list. Adapter consequences and the still-open list are in the probe document.

P2A slice 3 closed (Phase 2: 5 of 12 dispatches). New crate `crates/metatron-host-opencode` (MIT, edition 2024, `ureq` 3.4.0 without TLS, `sha2` for identity) implements the verified v2 surface: Basic auth with loopback-only default plus explicit `allow_non_loopback` opt-in, `create_session` with SHA-256-derived `ses_<32 hex>` ids and a post-create echo check on id and directory, session-scoped `set_model`, `prompt`, `interrupt` with `confirmed`/`needs_reconciliation`, `state` exposing tokens as `Option` and spend only as `ReportedCost::Advisory`, `messages`, and an SSE `stream` that requires `text/event-stream`, tolerates foreign frames, dedupes at least-once delivery by fingerprint, passes unknown event kinds through, and is `Send` for a worker thread with a documented caller-owned deadline. An independent review found no critical or high issues and six mediums; all six plus seven lows were fixed, adding 22 tests. Verified on Linux: 67 adapter tests and the full workspace green under `--locked --offline`, Clippy `-D warnings`, rustdoc `-D warnings`, rustfmt and `git diff --check`.

P2A slice 4 closed (Phase 2: 7 of 12 dispatches). `delete_session` and `examples/live_smoke.rs` were added, and the example drove the real host end to end under an owner-approved single model turn on `opencode-go/deepseek-v4.1-flash`: connect and `/api/info`, deterministic `ses_cb788feb7dc702fa761816d34f7096a4`, create in a scratch directory, `set_model` (an endpoint the probe never pinned), prompt, 15 events over `/api/event` with zero duplicates, terminal `session.execution.succeeded`, `outcome: succeeded`, confirmed idle, `tokens {input 28509, output 11, cache_read 640}`, advisory cost 0.0 exactly as the probe predicted, and `delete: ok`; exit 0. The session was created in `/tmp/opencode/p2a-smoke`, not in this repository, so the all-`allow` ruleset had no write path into the project.

P2B closed (Phase 2: 11 of 12 dispatches). `validate_scope` now rejects pathspec magic, negation, globs, absolute and drive-letter paths, control and non-ASCII characters, traversal, trailing separators, Git metadata and reserved names at plan admission; `worktree.rs` adds `inspect_scopes` (symlink escape, alias, missing, directory, regular-file and special-file reporting), `diff_against_scopes` with exact-case covering and an explicit `AmbiguousCase`, and `expand_rename`. Settlement gained `FailedWorktree::{Dirty, Unknown}`, and a dirty or unknown settlement now installs a hold that retains the failed task's declared writes, its read set and the observed dirty paths; it blocks writes into that frozen set, reads of it, writes into held reads, every writer under `Unknown`, `Retry` and competing reservations, survives restore, and clears only through an evidence-bearing `ReleaseWorktreeHold`. The repository object format is mandatory at run creation and checked at integrate, verify, recheck and restore. Path-list reserves cover both the maximal dirty settlement and its later release.

The independent review found no critical issue and one high: the hold originally retained only the declared writes, so an observed dirty path, a held read and a write-less role were not barriers. It also found case-insensitive containment that approved `src/API/file.rs` under `src/api`, a maximal dirty settlement that exceeded the settlement reserve, a fail-open object format that could not be bound after observation, a `Clean` verdict covering FIFOs, and a green suite that survived all four. Every finding was fixed and re-reviewed; the re-review confirmed each closed and checked the tests by reverting the invariants. It then caught a regression of our own making - evidence paths had been given the plan-scope grammar, which refused legitimate names such as `docs/Türkçe.md` and invited a caller to filter evidence until the hold weakened. That, a reader-vs-held-write gap and a release payload with no reserve were fixed in the final round.

Residual and unverified, recorded rather than claimed: a journal with no artifact events restores under any attested object format; `ReleaseWorktreeHold` inspects bounds but not coverage and is trusted-driver attestation; `Approve.actor` and `Skip.evidence` remain unbounded trusted control strings (pre-existing P1R low); nothing in the workspace calls `inspect_scopes` or `diff_against_scopes` outside tests, so no live Git or host consumer exists yet; Windows, macOS, case-insensitive filesystems, hard links outside the root, symlink TOCTOU and non-UTF-8 paths are unproven; the capacity model is a worst-case debit model, not a measurement of serialized size. P2C local MCP is not started and moves to the next orchestration run. `delete_session` and `examples/live_smoke.rs` were added, and the example drove the real host end to end under an owner-approved single model turn on `opencode-go/deepseek-v4.1-flash`: connect and `/api/info`, deterministic `ses_cb788feb7dc702fa761816d34f7096a4`, create in a scratch directory, `set_model` (an endpoint the probe never pinned), prompt, 15 events over `/api/event` with zero duplicates, terminal `session.execution.succeeded`, `outcome: succeeded`, confirmed idle, `tokens {input 28509, output 11, cache_read 640}`, advisory cost 0.0 exactly as the probe predicted, and `delete: ok`; exit 0. The session was created in `/tmp/opencode/p2a-smoke`, not in this repository, so the all-`allow` ruleset had no write path into the project.

Remaining P2A gaps, recorded rather than claimed: live interrupt through this client, live recovery of an interrupted or lost session, and whether a host clears `time.idle` while busy. Each needs its own approval-gated turn; the unit-tested mappings are not a substitute.

## P2C run: independent dispatch budgets

Order: exact-commit P2B verification (RAPHAEL) → local MCP implementation
(MICHAEL) → independent MCP verification (RAPHAEL). Any blocking finding loops
through scoped remediation and fresh verification. P1P and P1SRP remain queued.
Historical dispatches above are not charged to this run.

Freeze a base allocation at launch: development **4**, remediation **2**, independent verification **6** (total **12**, including retries). Two verification slots stay reserved for remediation follow-ups; general reviews can use at most four. These are dispatch counts, separate from provider spend and concurrency limits. The base is a floor for planning, not a hard stop on finishing verified work:

- The conductor may extend any class with an explicit `budget_grant` ledger row: amount, class, reason, the bounded remaining work it covers, and the reviewer capacity that matches it. Verification grants must preserve the protected reserve and are never used to skip a review. Grants are recorded before the dispatch they fund, reference the checkpoint revision, and are replayed with the ledger; a silent ceiling edit is a policy violation.
- A grant is admissible when the unfinished work is evidenced by a recorded finding, a failed review or a named release gate, and the requested amount is the smallest that closes it. Speculative or open-ended grants are refused. Grants never refund a started dispatch and never relax independence, digest pinning or fail-closed gates.

- The conductor assigns the class from the approved task or a recorded
  security/correctness finding; workers and MCP callers cannot classify or
  dispatch work. Before starting remediation, atomically debit its dispatch
  and earmark one follow-up slot in the verification reserve. Refuse
  remediation admission if either is unavailable.
- The reserved slot can only be consumed by an independent, read-only reviewer
  for the same finding and its repaired artifact digest. It survives normal
  budget exhaustion, restart and ambiguous dispatch. Changed artifacts need
  fresh review; failed or unavailable reviews keep the gate open. Release an
  unspent slot only when the repair is explicitly abandoned and excluded.
- Persist the frozen ceilings plus each dispatch's unique attempt ID, class,
  task/finding, assigned role, review reservation, artifact digest once known,
  and disposition before external effects. Use the same locked revision check
  as dispatch admission; replay reconstructs counters and reservations. Never
  refund a started or ambiguous dispatch. Record denials without allocating
  additional dispatches. Exhausted reserve means blocked, never approved.

This is a conductor policy for this run and a design for future runtime
enforcement; it does not change checkpoint formats or add MCP budget controls.

| Dispatch | Class | Assignment |
|---|---|---|
| V1 | Independent verification | RAPHAEL: verify exact `583be0f` and N1/N2/N3 |
| D1 | Development | MICHAEL: implement the private local MCP transport |
| V2 | Independent verification | RAPHAEL: review the private local MCP candidate |
| R1 | Remediation | MICHAEL: address V2 metadata validation, control boundary and replay documentation |
| V3 | Independent verification reserve (R1) | RAPHAEL: recheck V2 findings on R1 manifest `638d0bf9c324f6bddc449bf16f20938863cd9a0245acbf8286803a87b2631db6` |

V1 reviewed the exact commit from a scratch `git archive`. The 41 scope/worktree tests, two capacity tests and one evidence grammar test passed. Scratch mutations failed at their expected assertions. N1 passes for supported textual paths only; N2 passes for dirty holds (`Unknown` blocks writers); N3 passes for bounded payloads at zero debit slack, not necessarily at a serialized size of 1 MiB. The previous workspace count of 168 included subprocess helpers; the baseline has 165 top-level tests. Live Git/host integration, release coverage, control-string bounds and platform/filesystem checks remain open. P2C does not close them.

D1 added `crates/metatron-mcp`. Against the built binary, an isolated OpenCode 2.5.0 server connected in both families: legacy `initialize` → `notifications/initialized` → `tools/list`, modern `server/discover` → `tools/list`. The default `auto` setting also negotiated modern. All three connections advertised only `status` on an observer pipe and left the checkpoint byte-for-byte unchanged. The live check used no model turn and did not exercise conductor mutations; spawned-binary tests cover those separately. Linux: 173 top-level workspace tests, formatting and Clippy passed.

V2 blocked candidate manifest `33e18a7dfa963d218ba3cf5fd1f05a93cd6f50c2e3616e8d380142b2fbfe4624`: malformed handshake metadata could pin the protocol family, the MCP control mapping used the trusted-observation constructor despite its contract, and lost-response replay semantics were undocumented. Authorization, frame limits, concurrent revision checks and scratch-injected publication uncertainty passed. R1 spends one remediation slot and earmarks one independent slot for V3 on the repaired digest.

V3 passed the exact R1 manifest independently: 109 core and MCP tests, targeted scratch mutations, post-rename uncertainty injection, formatting and workspace Clippy. The conductor also passed 177 top-level workspace tests and repeated the live three-mode observer smoke on the repaired binary. Closed request `_meta` keys are a documented compatibility limit. Real power-loss and non-Linux behavior remain unverified. Final dispatch use: development 1/4, remediation 1/2, independent verification 3/6 (one protected slot used).

## Community MVP runs

The product gate is a fresh local installation and a documented first workflow through the actual product entry point. MVP claims require a real checkout and independent verification; stable-release and Pro requirements retain their existing gates. P1P and P1SRP remain deferred.

MVP-GIT and MVP-ENTRY use separate ceilings of 4 development, 2 remediation and 6 independent-verification dispatches each, with two verification slots reserved for remediation as above. Commit only independently verified milestones locally.

| Run | Dispatch | Class | Assignment |
|---|---|---|---|
| MVP-GIT | D1 | Development | MICHAEL: bounded Git consumer and real repository checks (`ses_da359d442ffeGg0ARR2CM3xqLg`) |
| MVP-GIT | D2 | Development | MICHAEL: immutable Git binding identifier for reopen |
| MVP-GIT | D3 | Development | MICHAEL: checked-out roots and Git metadata exclusion for external state |
| MVP-GIT | V1 | Independent verification | RAPHAEL: inspect exact Git candidate and real checkout fixtures (`ses_da3523273ffeawdcSVOCdY6n4j`) |
| MVP-GIT | R1 | Remediation | MICHAEL: native symlink status, explicit empty trees, exact planning paths; protected V2 slot earmarked |
| MVP-GIT | V2 | Independent verification reserve (R1) | RAPHAEL: verify the six-file repair manifest and real Git regressions |
| MVP-ENTRY | D1 | Development | RAZIEL: entry point and fresh-install acceptance contract (`ses_da359bc08ffeDgKSvluXRjzWOg`) |
| MVP-ENTRY | D2 | Development | MICHAEL: installer and first-run documentation (`ses_da357a424ffecx24gWS4fusKul`) |
| MVP-ENTRY | D3 | Development | MICHAEL: native CLI and subprocess checks (`ses_da353ad8effeBHvXygJZXtfJ5Y`) |
| MVP-ENTRY | D4 | Development | MICHAEL: workspace membership, root lockfile, integrated install and smokes (`ses_da340e004ffeQsvI8hiNPmkrVZ`) |
| MVP-ENTRY | V1 | Independent verification | RAPHAEL: review CLI, installer and documentation candidate (`ses_da34dae3bffeeYnKN3GadxUSB9`) |
| MVP-ENTRY | R1 | Remediation | MICHAEL: checkpoint reopen under restrictive umask, rejected legacy-state side effects and first-run guidance; protected V2 slot earmarked |
| MVP-ENTRY | V2 | Independent verification reserve (R1) | RAPHAEL: verify the repaired CLI/README digest (`ses_da33f0bdaffeF37nb5rw9xPIlE`) |
| MVP-ENTRY | V3 | Independent verification | RAPHAEL: full integrated candidate, source install and first-run gate (`ses_da33f0b99ffeubaDBhxv5pM9S9`) |

The Linux source-install alpha gate is `validate` → `init` → `status` from installed binaries on an owner-provisioned detached linked worktree. A new private checkpoint must reopen in a separate process and match the OpenCode observer projection. Check legacy plan conversion without importing legacy runtime state; reject dirty worktrees and mismatched bindings. OpenCode discovery and raw MCP status are separate checks and require no model turn. This gate does not qualify unattended worker effects.

MVP-GIT V1 held candidate manifest `b208bf8b3d2aab41ff95573713da43983fa351501902e8791245a86a6f5cae3e`: native symlink type changes and explicit empty trees could be missed; planning candidate scopes could match descendants. The 12 bundled tests passed, with 7 independent cases passing and 3 confirming findings. Fixes require independent re-review before a Git milestone.

Conductor accounting for provider refusals: two dispatches of this run (MVP-GIT V2 and MVP-ENTRY R1) were refused by the subagent provider before the worker performed any tool call or file effect. They are recorded with disposition `provider_unavailable`, do not debit a class ceiling, and are not treated as consumed dispatches; the refusals are listed so the record is auditable. Any dispatch that reaches a worker effect is debited normally and is never refunded. MVP-ENTRY R1 did reach an effect on its next attempt (two regression tests written before a second refusal), so that remediation slot is debited.

Dispatch ledger for the community MVP runs:

| Attempt | Run | Class | Disposition |
|---|---|---|---|
| V2a | MVP-GIT | Independent verification | `provider_unavailable`, no effect |
| R1a | MVP-ENTRY | Remediation | `provider_unavailable`, no effect |
| R1b | MVP-ENTRY | Remediation | Partial effect (2 red regression tests), then `provider_unavailable`; slot debited |
| V2b | MVP-GIT | Independent verification | Reviewer session reused, refused again by provider; superseded |
| R1c | MVP-ENTRY | Remediation | Implementer session reused, refused again by provider; superseded |
| V2c | MVP-GIT | Independent verification | New reviewer session `ses_da3487230ffehnAbWgkkt5sEi5` on the conductor provider after the OpenAI quota exhausted; completes V2 |
| R1d | MVP-ENTRY | Remediation | New implementer session `ses_da348722dffec64V2OGSreqajI` on the conductor provider; completes R1b/R1c |

Both retries were required by an exhausted provider quota, not by a review finding, so they do not add a development or remediation ceiling; the V2 and R1 slots already debited are the ones being filled.

MVP-ENTRY R1 delivered by `ses_da348722dffec64V2OGSreqajI`: `init` fails closed with `invalid_umask` before writing when the process umask would strip owner bits, `status` requires the native `checkpoint.lock` before opening the store so a legacy-only directory is rejected untouched, and README documents the `/usr/bin/git` profile, the local-config allowlist, the umask requirement and the `status`-before-retry rule. `crates/metatron-core/src/store.rs` and the Git crate were read, not modified. Conductor re-ran the CLI suite in the scratch workspace: 9/9 integration tests passed, including both regressions, and the README allowlist matches `crates/metatron-git/src/git.rs::check_config`. Residual and unproven: POSIX ACLs, filesystems that ignore mode bits, the momentary umask probe if the binary ever becomes threaded, non-CLI store creators keeping their old creation modes, and `status` now refusing native state whose lock was removed.

MVP-GIT V2 passed the repaired manifest independently (`ses_da3487230ffehnAbWgkkt5sEi5`): all three V1 findings closed at the enforcement layer — `-c core.symlinks=true` in the shared Git invocation, `-t` plus an explicit-empty-tree guard in the parser, and exact planning-path equality with a directory-named-write refusal. 22 independent real-Git cases passed, including pre-bind and post-bind symlink swaps with a refreshed stat cache, sha1 and sha256 empty trees, tree removal, in-scope fail-closed, and clean-path controls that kept ordinary trees out of the delta. Workspace suite, 17 Git tests, rustfmt, Clippy and `git diff --check` were green. Review notes: `crates/metatron-cli` is visible to no gate until the entry dispatch adds it, forced `core.filemode=true` fails closed on mounts without an exec bit, tree records are dropped from the public change list, and the direct-child timeout caveat is unchanged.

Planned remaining order: GIT V2 pass → local Git milestone commit → MVP-ENTRY D4 (workspace membership, root lockfile, integrated build and installed-binary smoke) → ENTRY V2 protected repair review of the CLI/README digest → ENTRY V3 general review of the exact integrated candidate → local ENTRY commit. No push.

MVP-GIT milestone committed locally as `8b16e21` after the V2 pass: `Cargo.toml`, `Cargo.lock`, `crates/metatron-git/**` and this roadmap. No push.

MVP-ENTRY D4 delivered by `ses_da340e004ffeQsvI8hiNPmkrVZ`: `crates/metatron-cli` is now the first workspace member, the root lock gained only its package stanza with no new external crate, and README plus both OpenCode references describe the shipped state instead of an integration target. Conductor re-checked the member list, the lock entry, the `rust-version = "1.89"` claim and `cargo build --locked --offline`. Worker evidence: 203 workspace tests, Clippy and rustfmt clean, both binaries installed from the locked offline path, and both conductor smokes passed with the installed CLI and live OpenCode 2.5.0 discovery. Unproven: the install commands without `--offline`.

Final candidate manifest frozen at /tmp/opencode/metatron-mvp-entry-final.sha256 (ten files, `main.rs 03e9d9bb…`, `entry.rs 17f399ea…`, `README.md 41318788…`, `Cargo.lock 083c0a1c…`). ENTRY V2 (protected repair slot, `ses_da33f0bdaffeF37nb5rw9xPIlE`) and ENTRY V3 (general integrated gate, `ses_da33f0b99ffeubaDBhxv5pM9S9`) run read-only against that digest.

Current ceilings after these dispositions: MVP-GIT development 3/4, remediation 1/2, independent verification 1/6; MVP-ENTRY development 4/4, remediation 1/2, independent verification 1/6. Each run keeps two protected verification slots.

ENTRY V2 passed the repaired digest (`ses_da33f0bdaffeF37nb5rw9xPIlE`) with no Critical, High or Medium finding and no manifest drift. It reproduced independently: umask 0777/0200/0400/0700 refused with `invalid_umask` and an unchanged tree; umask 0000 and 0077 published both files at 0600 and a separate-process status returned revision 0; a legacy-only directory and a native state whose lock was removed were both refused without creating or recreating a lock; `output_failed` after publication still leaves a readable checkpoint and a retry reports `state_not_empty`, so the README procedure is accurate. The README Git-profile claims were matched line by line against `check_config`, the binding checks, the index-mode bound and the error mapping.

Open follow-ups recorded by the reviewers, none blocking this milestone:
- `metatron-mcp/src/control.rs` can still create a lock beside a legacy checkpoint when pointed at such a directory; the CLI now refuses, the observer path does not.
- `remote.url` without a subsection is accepted by `check_config` while README documents only `remote.<name>.url`; documentation precision.
- No dedicated suite test covers a native checkpoint whose lock was removed; the same gate branch is covered by the legacy test and was reproduced manually.
- Unchanged from earlier: direct-child Git timeout, forced `core.filemode=true` on mounts without an exec bit, tree records absent from the public change list, POSIX ACLs and non-POSIX mode semantics, and install commands exercised only with `--offline`.

ENTRY V3 passed the integrated candidate (`ses_da33f0b99ffeubaDBhxv5pM9S9`) with no Critical, High or Medium finding and no manifest drift. It installed both binaries from source into a fresh prefix, ran its own detached linked-worktree fixture through `validate`, `--emit-v2`, `init` and a separate-process `status` (revision 0, `ready: ["R1"]`, seven-argument observer command), drove both MCP protocol families from the emitted array (`status` only, six shared fields equal to the CLI, `pause` refused as `forbidden`, checkpoint bytes unchanged), and confirmed a conductor-principal control could mutate, so the refusal is authorization and not a broken path. Live OpenCode 2.5.0 discovery reported legacy, modern and auto connected with no model turn. It reproduced the workspace gates at a fresh target directory (203 tests), confirmed the lock gained only `metatron-cli` with no new external crate, exercised six independent negative fixtures, checked the adapter profiles against `/api/agent`, ran the documented Python helper commands and the installer smoke, and matched every documented error code and Git-profile claim to the code.

Remaining Low follow-ups from V3: the observer path can still create `checkpoint.lock` beside a checkpoint-only directory (same as the `control.rs` note above); the `status` projection fields are not enumerated in the repo docs though the run calls them documented; the README package-contents tree omits `Cargo.toml`, `Cargo.lock` and `crates/`; and the declared floors (Rust 1.89, Python 3.9, non-Linux installers, plain `cargo install` without `--offline`) remain unexercised.

## Release run: Community 4.0 and Pro MVP

Owner directive (2026-12-10): do not stop until MVP 4.0 ships for Community and
Pro; the conductor may raise dispatch capacity and must also improve the budget
system itself. Base ceilings for this run: development **4**, remediation **2**,
independent verification **6**. The first grants under the policy above:

| Grant | Class | Amount | Reason |
|---|---|---|---|
| G1 | Development | +6 (→10) | Release-candidate work: Low-finding closure, artifacts, demo and edition split, each a named gate |
| G2 | Remediation | +4 (→6) | Six protected review slots imply capacity to repair what those reviews confirm |
| G3 | Independent verification | +8 (→14) | Six protected remediation slots plus bounded release gates (Community RC, Pro RC, install, demo) |

Release gates for this run, in order:

1. Close V3 Low findings: observer refuses a checkpoint-only directory without
   creating a lock; `status` projection documented; README package tree accurate;
   unexercised floors stated or exercised.
2. Release artifacts: version decision, `CHANGELOG` entry, checksums and license
   notice for the shipped tree, and a clean-path install check that does not
   depend on the local registry cache.
3. Genuine first-run demo from the released artifacts, recorded as text evidence.
4. Community and Pro split: Community stays MIT and unconstrained; Pro is a
   separate private source tree. Repository creation, publishing and any push
   require the owner's explicit approval, which the owner gives per target.
5. Independent verification of the release candidate; local commit and tag after
   a pass.

Budget grants never bypass these gates. Any change to a reviewed digest
invalidates the review it was pinned to.

Release and core-extension ledger for this run:

| Attempt | Task | Class | Disposition |
|---|---|---|---|
| RC-D1 | MICHAEL `ses_da3323e5effeuNT2hZoa4Gn10L` | Development | Delivered the six-file release candidate (observer pre-check, status table, CHANGELOG, `scripts/release.sh`, `docs/RELEASE.md`); debited |
| RC-V1 | RAPHAEL `ses_da32c3e24ffeLAlvsXCirIw612` | Independent verification | PASS with six Low findings; debited |
| RC-R1 | MICHAEL `ses_da32571feffeYNzHq3cB03zHGu` | Remediation | Closed all six; debited, one protected slot earmarked |
| RC-V2 | RAPHAEL `ses_da32262b3ffeG1OF9NdRhKPAIu` | Independent verification (protected) | PASS plus one new Low on `awk -v` prefix escaping; debited |
| RC-F1 | Conductor | Remediation | One-line `ENVIRON` prefix fix with a targeted `release.sh` matrix; debited |
| RC-V2b | RAPHAEL `ses_da32262b3ffeG1OF9NdRhKPAIu` | Independent verification (protected follow-up) | PASS, finding closed; debited |
| P-D1 | RAZIEL `ses_da3308f78ffedwZD59vUQfmLMA` | Development | Pro MVP decision record, read-only; debited |
| C1 | MICHAEL `ses_da31bbe51ffe61V73eqOrPkTS4` | Development | CLI extracted to `metatron_cli::run`, behaviour byte-identical; debited |
| C2 | MICHAEL `ses_da31bbe05ffevBiyZ15gNjkRgY` | Development | Read-only journal accessors plus checkout-free `ArchivedRun::replay_readonly`; debited |
| C-V1 | RAPHAEL `ses_da313b4e5ffe8cpgLS0uay64V8` | Independent verification | PASS on both files; four Low notes, none blocking; debited |
| C3 | MICHAEL `ses_da30d6a8bffeod2UJpuFrSAlPN` | Development | Journal version 2 with the frozen budget event family and the `reserve` gate; debited |
| C-V2 | RAPHAEL `ses_da3072e01ffeZFbkHBzk1odUDW` | Independent verification (protected) | PASS on digest `81c93c21…`; one Medium liveness finding plus six Low notes; debited |
| C-M1 | Conductor | Milestone | Local commit `10c430b` after the C-V1 pass; no push |
| C-M2 | Conductor | Milestone | Local commit `f476275` for the reviewed budget journal; no push |
| C3-R1 | MICHAEL `ses_da2fe3098ffeegvaLiCmzMKfoi` | Remediation | Settled-without-record attempts become unknowns instead of frozen estimates; doc truths; gate ordering; debited |
| C3-V3 | RAPHAEL `ses_da2f9d190ffeGckfcSvTz2r4FX` | Independent verification (protected) | PASS on the R1 close-out: M1 deadlock gone, 44 probes, no bypass; one Medium version-marker note accepted; debited |
| C3-DOC | Conductor | Documentation | Cap wording, SRP plan and `ARCHITECTURE` usage bullet aligned with the shipped version 3 fence; debited |
| C3-V3b | RAPHAEL `ses_da2f29302ffeLZxcsBz09rUI0M` | Independent verification (protected delta) | PASS: nine doc lines only, M-1 accepted because version 2 is unreleased; debited |
| C-L5 | RAZIEL `ses_da2f961e1ffercajyDDbbuL4H6` | Development | Decided per-open-attempt budget credit with 96-byte fields and 6 records; read-only; debited |
| C3-R2 | MICHAEL `ses_da2efe213ffeOomMTjrrvpGsyr` | Development | Capacity credit, bound tightening and additive writer floor; debited |
| C3-V4 | RAPHAEL `ses_da2f9d190ffeGckfcSvTz2r4FX` | Independent verification (protected) | BLOCK: unreadable v2 journals after tightening, `ReconcileActive` eating the budget reserve; debited |
| C3-R3 | MICHAEL `ses_da2d51687ffepomNDrh1CyuRZL` | Remediation | Version 3 fence for the tightened bounds, dedicated reconcile reserve, cap prose; debited |
| C3-V5 | RAPHAEL `ses_da2f9d190ffeGckfcSvTz2r4FX` | Independent verification (protected) | BLOCK: unfenced bound attempts lose their record credit to the reconcile; flat reserve over-books; debited |
| C3-R4 | MICHAEL `ses_da2c09fb3ffesMHwAFDqc6SJ9d` | Remediation | Per-attempt reconcile reservation covering every open attempt; debited |
| C3-V6 | RAPHAEL `ses_da2f9d190ffeGckfcSvTz2r4FX` | Independent verification (protected) | PASS: both V5 orderings clear, residual has legal exits, nine-attempt boundary honest; debited |
| C3-R5 | MICHAEL `ses_da29dd506ffeRlwN7gcCrJhu7r` | Remediation | Minimal-entry invariant, residual liveness tests, admission wording; debited |
| C3-V7 | RAPHAEL `ses_da2f9d190ffeGckfcSvTz2r4FX` | Independent verification (protected delta) | PASS: delta is exactly the three items, tests assert measured values, 240 green; debited |

Capacity decision disposition for risk 6 (reaching the unknown-attempt cap): treated as a
terminal policy state, not a deadlock. `reserve` refuses, and the run exits through
`control(Cancel)`, which is recovery-class and therefore keeps the full hard floor even
when the additive floor is exhausted. No accounting escape hatch is added; the cap
remains exclusive and a run over its declared ceiling is expected to end.

Journal-derivation rule recorded after MVP-CORE V3: the conversion of a settled-without-record
attempt is unjournaled, and an earlier uncommitted draft carried it inside `CHECKPOINT_VERSION = 2`
only because no released binary had ever written version 2. The shipped fence is version `3`, which
is the first release that carries any budget journal at all. Any future change to journal-derived
state needs its own version bump or an explicit marker, and neither the conversion nor the tightened
budget bounds may be backported into a binary claiming the earlier version.

Capacity residual accepted at MVP-CORE V6: after a reconcile driven to a zero floor and all six
record credits written, a second crash refuses a second `ReconcileActive` as `Store(TooLarge)`, but
`Terminal`, `SettleFailure` and `control(Cancel)` all commit and recorded figures survive. So the
run cannot continue past that point yet never loses a legal exit; the close-only limitation is
documented rather than solved by raising `CHECKPOINT_BYTES`/`MAX_BYTES` to 4 MiB.

Community 4.0.0 shipped (2026-12-10). Local commit `e1243b2` (`release: 4.0.0 Community with
the budget journal`) over the core milestone `edeccbd`, annotated tag `v4.0.0`, pushed to
`https://github.com/quirxsama/metatron` together with `main`. The release delta was reviewed as a
four-file candidate, then a five-file candidate after the checklist rewrite; the doc-only
confirmation failed once on two residuals (README capacity causality, alpha test count) and passed
after the fix on `/tmp/opencode/metatron-400c.sha256`. Artifacts were rebuilt from a clean clone of
the tag: `metatron-4.0.0.tar.gz` (311 774 bytes, 129 entries, every file identical to
`git ls-tree -r` on the tag) plus `SHA256SUMS`, verified member-by-member, and published at
`https://github.com/quirxsama/metatron/releases/tag/v4.0.0`.

Known environment limitation recorded with the release: this Git host stores the repository with
SHA-256 object IDs, so a cargo `git` dependency cannot clone it (cargo initialises SHA-1
repositories and libgit2 rejects the remote format). Pro's pre-release manifest therefore points at
the reviewed Community checkout by path with the version requirement `4.0.0`, and the Pro packaging
gate re-pins and verifies the public tag before any artifact is built.

Remaining ceilings for this run are recorded against the grants above; the
conductor debits a class only when a dispatch reaches a worker effect.

## Pro MVP decision (RAZIEL D1, `ses_da3308f78ffedwZD59vUQfmLMA`)

Pro 4.0 is a local project ledger, not a scheduler fork: **cost/token budget
accounting** and **persistent project memory** over the journal the Community
binaries already write. Adaptive routing, Lightning/Turbo/Extreme with Michael
Swarm, a Mission Control server and agent-facing memory tools are explicitly
deferred; the five-target matrix is a target, not an MVP promise. Each of the
four deferred targets needs a live host, paid model turns or a third product
surface, so none can be demonstrated under the offline MVP rule.

Accepted consequences, with the reversal cost stated in the decision record:

1. The narrowing gate lives in `metatron-core`, not in the private tree, so the
   shared conductor cannot bypass a Pro ceiling. Journal `CHECKPOINT_VERSION`
   goes 1 → 2 and a version 1 journal is refused with the existing
   `unsupported lifecycle checkpoint version` text; the new
   `EventKind::Budget` family is a strict, closed event kind, never an ignorable
   extension envelope.
2. `metatron-core` gains read-only journal accessors and `replay_readonly`, so
   Pro reads an archived run without binding a live checkout or forking
   lifecycle semantics.
3. `metatron-cli` is extracted into a library with `main.rs` as a thin wrapper.
   Community behaviour and the error-code contract stay identical; Pro adds
   subcommands over the same dispatcher.
4. The private tree consumes Community through a pinned public tag (published
   crate deferred to the 4.1 planning gate), never a path dependency, vendored
   fork or patch series. Pro ships the Community binaries as verified vendored
   artefacts instead of rebuilding them, and Pro's pinned commit must equal the
   commit recorded in that provenance.
5. Pro crates are `LicenseRef-Metatron-Pro` with retained MIT `LICENSE-MIT` and
   a `NOTICE` naming the upstream commit; `rusqlite` (bundled SQLite + FTS5) is
   a Pro-only dependency and never enters the Community graph.
6. The SQLite database is a rebuildable projection; the journal is
   authoritative; only `note` is non-derivable and it ships with export and
   forget in the MVP.

Stated limits: the ledger is owner-writable, so the budget bounds agents and not
the operator; every cost figure is operator-declared and must be reported as
recorded, estimated or unknown, never as a single "spend"; Pro inherits the
Linux `/usr/bin/git` requirement.

Order: Community 4.0 alpha tag → shared core extensions (journal v2, budget
events, accessors, CLI library) → Pro budget and memory slices → Pro packaging
and an independent edition/licence/capacity audit.

Release candidate `4.0.0-alpha.1` passed independent verification
(`ses_da32c3e24ffeLAlvsXCirIw612`) with the six-file digest stable before and
after, no Critical, High or Medium defect, and 204 workspace tests reproduced at
HEAD `ebf3941`. It rebuilt the lone-checkpoint refusal through the real CLI path
rather than the candidate test: observer exit 2 with no lock file and unchanged
bytes, CLI `checkpoint_unavailable`, native state still opening. It confirmed the
seven-field status table against live output, the `remote.*` allowlist entries,
every CHANGELOG claim, and the archive, checksum, dirty-tree, argument and
no-network behaviour of `scripts/release.sh` in a clean clone. Six Low items were
returned: three wrong observables in `docs/RELEASE.md` (dirty refusal exit 1 not
2, `validate` prints `{"valid":true}`, clippy writes a status line to stderr),
subsection-less `branch.remote`/`branch.merge` accepted but undocumented, a
`--output ./dist` false dirty refusal on a second run, and `.gitignore` missing
from the README package tree. It also confirmed the tag must be taken from the
commit that contains all candidate files, never from `ebf3941`.

## Release run: Community 4.1 and Pro MVP build

Community 4.0.0 is published: commit `e1243b2`, annotated tag `v4.0.0`,
`main` pushed, archive `metatron-4.0.0.tar.gz` (311 774 bytes) with
`SHA256SUMS` attached to the GitHub release. The released tree contains no
journal-only session mode, so Pro cannot pin it yet.

| Attempt | Task | Class | Disposition |
|---|---|---|---|
| REL-1 | Conductor | Milestone | 4.0.0 delta committed, tagged, pushed and released with verified artifacts; debited |
| P-D2 | Conductor | Milestone | Private `metatron-pro` repository created and scaffolded at `0627d09`; debited |
| P1 | MICHAEL `ses_da28464e2ffeQLcb7ZmfqlOm21` | Development | Budget library with `status`/`approve`/`record` and CAS variants; debited |
| P1-V1 | RAPHAEL `ses_da27c693bffezqgU4W5fq97Ud3` | Independent verification | HOLD: live-session fence side effect from adapter writes plus six Low findings; debited |
| P1-R1 | MICHAEL `ses_da2741d1effefKDeY6lGq8LUd1` | Remediation | Error identity, unreachable code, doc truth and regression holes; protected slot earmarked; running |
| P2 | MICHAEL `ses_da284353bffeL3VmxH5FtM2q0f` | Development | Memory projection library over `ArchivedRun`; debited |
| P2-V1 | RAPHAEL `ses_da272c494ffei6VMG2NpVn5Yn5` | Independent verification | Running |
| C4 | MICHAEL `ses_da2744be4ffekM507lFBSqQY2H` | Development | Journal-only session mode so adapters never fence a live run; debited |
| C4-V1 | RAPHAEL `ses_da2f9d190ffeGckfcSvTz2r4FX` | Independent verification | BLOCK on Q5: `RuntimeError` is a closed public enum, so the new variant breaks downstream matches; implementation itself passed; debited |
| C4-R1 | MICHAEL `ses_da26b55b1ffeqlMtxnOwkHli7j` | Remediation | `RuntimeError` became `#[non_exhaustive]`; journal-only snapshot warning added; debited |
| RC-4.1 | Conductor | Milestone | 4.1.0 delta: version, lock, CHANGELOG entry; frozen for review; debited |
| RC-4.1-V1 | RAPHAEL `ses_da2f9d190ffeGckfcSvTz2r4FX` | Independent verification | Running |
| P2-V1 | RAPHAEL `ses_da272c494ffei6VMG2NpVn5Yn5` | Independent verification | HOLD: project-wide `forget` behind a per-note contract, stale equal-length journals, stale `brief` recency, ten surviving mutations in the test suite; debited |
| P2-R1 | MICHAEL `ses_da284353bffeL3VmxH5FtM2q0f` | Remediation | Scoped `forget_note`, content-checked import, import-order recency with schema 2, identity hardening, read-only fallback, mutation-killing tests; protected slot earmarked; running |
| P1-R2 | MICHAEL `ses_da2741d1effefKDeY6lGq8LUd1` | Remediation | Budget library switched to the journal-only session so a budget write never fences a live run; running |

Decisions recorded in this run:

- The Pro budget CLI must never mutate a live run's dispatch state. P1's
  review found that the ordinary `Runtime::open` path appends
  `RecoveryStarted` on its first write and empties `ready()`; the fix is the
  journal-only session in C4 rather than documentation of a side effect.
- Because that API does not exist in tag `v4.0.0`, Community ships 4.1.0
  before Pro pins a release. `RuntimeError` is public and not
  `#[non_exhaustive]`, so the new `JournalOnly` variant is match-visible to
  downstream code; the release notes must say so, and the review decides
  whether the enum should become non-exhaustive in the same release.
- Pro's `Cargo.toml` resolves Community by path while both trees are local,
  because the Community build host stores Git SHA-256 objects and cargo
  cannot fetch that repository form. The packaging gate must re-pin to the
  public tag and prove a clean-room build before any Pro artifact ships; no
  Pro artifact may be produced from a path dependency.
