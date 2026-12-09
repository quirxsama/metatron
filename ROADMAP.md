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
| P1P | P1R, P1D | MICHAEL | Complexity governor, event-driven overhead budgets, evidence reuse and time-aware admission; preservation tests for every gate | Pending |
| P1SRP | P1R, P1D | MICHAEL | Structured specialist requests, five decisions, deduplication, bounded dispatches and durable audit | Pending |
| P2D | P0 | RAZIEL | Read-only host contract design from Phase 0 findings | Delivered; [contract](ARCHITECTURE.md#host-adapter-and-recovery), no live host probe |
| P2A | P1R, P2D | MICHAEL | Official OpenCode SDK/API capability probe and native adapter; real Linux checks plus independently labeled mocks | Linux: 68 adapter tests, Clippy, rustdoc; live round trip passed. Live interrupt and recovery unproven |
| P2B-D | P1B, P1H | RAZIEL | Design the local Git trust boundary and fixture coverage without mutating projects | Delivered; [contract](ARCHITECTURE.md#local-git-inspection), no fixtures run |
| P2B | P1R, P2B-D | MICHAEL | Project binding, Git worktree isolation/inspection, scope checks and recovery; dirty worktree and symlink cases | Pending |
| P2C-D | P1B, P2D | RAZIEL | Specify stdio negotiation and channel-bound authorization before coding | Delivered; [contract](ARCHITECTURE.md#local-mcp), no host probe |
| P2C | P1R, P2C-D | MICHAEL | Local MCP, tool authorization and protocol tests; mutation cannot fake host observations | Pending |
| P3A | P2A, P2B | MICHAEL | Portable v4 skill, profile and specialist contracts, named activation, manual model configuration and migration/install path | Pending |
| P3B | P2A, P2C | MICHAEL | CLI/TUI using runtime projections; JSON errors, keyboard and resize verification | Pending |
| P4 | P1R, P4D | RAZIEL → MICHAEL | Separate private build and core pin, project memory, routing compiler, MIR and budget decisions; isolation, determinism and edition parity tests | Pending |
| P4D | P1R | RAZIEL | Read-only design: routing preset compiler, MIR registry/policies, recompile triggers and cost separation | Delivered: docs/design/routing-mir.md |
| P5 | P4, P2A, P2B, P1P | MICHAEL | Hermes profiles on the optimized shared core, risk hard gates and swarm; controlled benchmark evidence | Pending |
| P6 | P4, P5, P2C | JOPHIEL → MICHAEL → GABRIEL | Mission Control using real event stream; sessions/CSRF/origin tests and rendered verification | Pending |
| P7 | P3A, P3B, P5, P6 | RAPHAEL | Independent threat-driven audit, end-to-end suites including the 77-minute Kanban regression, benchmark repeatability, entitlement/packaging-negative checks and platform evidence | Pending |
| P8 | P7 | MICHAEL → RAPHAEL | Separate release candidates, checksums/license notices, installers, docs, genuine demos and owner approval | Pending |

Milestone owners above denote the accountable implementation/review handoff, not a commitment to a dedicated agent per row. Each active assignment must carry objective, constraints, read/write scope, dependencies, acceptance checks, skills, evidence, budget and stop conditions. Parallel workers must have disjoint write scopes; integrate serially. Keep remaining dispatches, accepted decisions, observed commands and unresolved blockers here as work lands.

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

## Phase 2 run (separate orchestration budget)

Phase 1 closed at local commit `0c41499`. Phase 2 starts a new dispatch ledger with a ceiling of 12 dispatches, independent of the Phase 1 ledger (24 used there). Phase 2 owns host integration only: P2A OpenCode adapter, P2B Git/worktree enforcement, P2C local MCP. Design documents from Phase 1 stay reference-only; they are not rewritten unless an implementation contradicts them.

P2A slice 1 dispatched as a read-only offline capability audit of the installed `@opencode-ai/sdk` 1.19.3 and `@opencode-ai/plugin` 1.19.3 against `opencode` v2.5.0, with no network access, no model calls and no live session. Output is `docs/probes/opencode-sdk-1.19.3.md` plus exact TypeScript signatures for the Rust adapter contract. Live probing of worker sessions, cancellation, permissions and usage telemetry remains a separate approval-gated step: it consumes real model usage.

P2A slice 1 closed (Phase 2: 1 of 12 dispatches). Offline audit plus a conductor-run live probe without any model turn resolved four of the ten unknowns. Confirmed: the server requires HTTP Basic auth with user `opencode` and a password that `OPENCODE_SERVER_PASSWORD` sets at launch; the v1 API is not mounted on `opencode serve` v2.5.0 (`/session/{id}` answers with the web UI), so the adapter targets v2 only; per-session `location.directory` is genuinely free and `POST /api/session` is idempotent by `id`; the SDK's `/api/session/{id}/event` does not exist (404) and the durable resumable stream is the experimental `/api/experimental/session/{id}/log?after=&follow=`, while `/api/event` is documented as volatile; `interrupt` returns `{"interrupted": bool}` rather than `204 void`; model and agent discovery are scoped to the server root, not to a session. Remaining unknowns need one model turn: interrupt terminal-event guarantee, permission ruleset suppression, per-prompt model override, mid-turn cost granularity and event parity.

P2A slice 2 closed (Phase 2: 2 of 12 dispatches) with one approval-granted live model turn on `opencode-go/deepseek-v4.1-flash`, recorded in `docs/probes/opencode-sdk-1.19.3.md` section 6. Interrupt during a turn ends the attempt with `session.step.failed` then `session.execution.interrupted {"reason":"user"}` and sets `outcome: interrupted`; `session.idle` does not exist in this version, and an interrupt on an idle session answers `{"interrupted": false}`. An all-`allow` session ruleset suppressed every permission prompt while a real shell tool ran. Per-prompt model override does not exist: the model is session-scoped at create or by `POST /api/session/{id}/model`. Tokens are granular per step, but reported `cost` was 0 for a paid provider, so spend is advisory only. Critically, the experimental durable log never replayed stored events at any `after` value, so recovery must reconcile from session state and the message list. Adapter consequences and the still-open list are in the probe document.

P2A slice 3 closed (Phase 2: 5 of 12 dispatches). New crate `crates/metatron-host-opencode` (MIT, edition 2024, `ureq` 3.4.0 without TLS, `sha2` for identity) implements the verified v2 surface: Basic auth with loopback-only default plus explicit `allow_non_loopback` opt-in, `create_session` with SHA-256-derived `ses_<32 hex>` ids and a post-create echo check on id and directory, session-scoped `set_model`, `prompt`, `interrupt` with `confirmed`/`needs_reconciliation`, `state` exposing tokens as `Option` and spend only as `ReportedCost::Advisory`, `messages`, and an SSE `stream` that requires `text/event-stream`, tolerates foreign frames, dedupes at least-once delivery by fingerprint, passes unknown event kinds through, and is `Send` for a worker thread with a documented caller-owned deadline. An independent review found no critical or high issues and six mediums; all six plus seven lows were fixed, adding 22 tests. Verified on Linux: 67 adapter tests and the full workspace green under `--locked --offline`, Clippy `-D warnings`, rustdoc `-D warnings`, rustfmt and `git diff --check`.

P2A slice 4 closed (Phase 2: 7 of 12 dispatches). `delete_session` and `examples/live_smoke.rs` were added, and the example drove the real host end to end under an owner-approved single model turn on `opencode-go/deepseek-v4.1-flash`: connect and `/api/info`, deterministic `ses_cb788feb7dc702fa761816d34f7096a4`, create in a scratch directory, `set_model` (an endpoint the probe never pinned), prompt, 15 events over `/api/event` with zero duplicates, terminal `session.execution.succeeded`, `outcome: succeeded`, confirmed idle, `tokens {input 28509, output 11, cache_read 640}`, advisory cost 0.0 exactly as the probe predicted, and `delete: ok`; exit 0. The session was created in `/tmp/opencode/p2a-smoke`, not in this repository, so the all-`allow` ruleset had no write path into the project.

Remaining P2A gaps, recorded rather than claimed: live interrupt through this client, live recovery of an interrupted or lost session, and whether a host clears `time.idle` while busy. Each needs its own approval-gated turn; the unit-tested mappings are not a substitute.
