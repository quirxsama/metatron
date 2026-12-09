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
| P2B | P1R, P2B-D | MICHAEL | Project binding, Git worktree isolation/inspection, scope checks and recovery; dirty worktree and symlink cases | Core slice committed at `583be0f`; exact-commit review pending; real Git consumer still open |
| P2C-D | P1B, P2D | RAZIEL | Specify stdio negotiation and channel-bound authorization before coding | Delivered; [contract](ARCHITECTURE.md#local-mcp), no host probe |
| P2C | P1R, P2C-D | MICHAEL | Local MCP, tool authorization and protocol tests; mutation cannot fake host observations | Delivered: independently verified; live OpenCode 2.5.0 observer discovery in both protocol families |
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

P2B closed (Phase 2: 11 of 12 dispatches). `validate_scope` now rejects pathspec magic, negation, globs, absolute and drive-letter paths, control and non-ASCII characters, traversal, trailing separators, Git metadata and reserved names at plan admission; `worktree.rs` adds `inspect_scopes` (symlink escape, alias, missing, directory, regular-file and special-file reporting), `diff_against_scopes` with exact-case covering and an explicit `AmbiguousCase`, and `expand_rename`. Settlement gained `FailedWorktree::{Dirty, Unknown}`, and a dirty or unknown settlement now installs a hold that retains the failed task's declared writes, its read set and the observed dirty paths; it blocks writes into that frozen set, reads of it, writes into held reads, every writer under `Unknown`, `Retry` and competing reservations, survives restore, and clears only through an evidence-bearing `ReleaseWorktreeHold`. The repository object format is mandatory at run creation and checked at integrate, verify, recheck and restore. Path-list reserves cover both the maximal dirty settlement and its later release.

The independent review found no critical issue and one high: the hold originally retained only the declared writes, so an observed dirty path, a held read and a write-less role were not barriers. It also found case-insensitive containment that approved `src/API/file.rs` under `src/api`, a maximal dirty settlement that exceeded the settlement reserve, a fail-open object format that could not be bound after observation, a `Clean` verdict covering FIFOs, and a green suite that survived all four. Every finding was fixed and re-reviewed; the re-review confirmed each closed and checked the tests by reverting the invariants. It then caught a regression of our own making - evidence paths had been given the plan-scope grammar, which refused legitimate names such as `docs/Türkçe.md` and invited a caller to filter evidence until the hold weakened. That, a reader-vs-held-write gap and a release payload with no reserve were fixed in the final round.

Residual and unverified, recorded rather than claimed: a journal with no artifact events restores under any attested object format; `ReleaseWorktreeHold` inspects bounds but not coverage and is trusted-driver attestation; `Approve.actor` and `Skip.evidence` remain unbounded trusted control strings (pre-existing P1R low); nothing in the workspace calls `inspect_scopes` or `diff_against_scopes` outside tests, so no live Git or host consumer exists yet; Windows, macOS, case-insensitive filesystems, hard links outside the root, symlink TOCTOU and non-UTF-8 paths are unproven; the capacity model is a worst-case debit model, not a measurement of serialized size. P2C local MCP is not started and moves to the next orchestration run. `delete_session` and `examples/live_smoke.rs` were added, and the example drove the real host end to end under an owner-approved single model turn on `opencode-go/deepseek-v4.1-flash`: connect and `/api/info`, deterministic `ses_cb788feb7dc702fa761816d34f7096a4`, create in a scratch directory, `set_model` (an endpoint the probe never pinned), prompt, 15 events over `/api/event` with zero duplicates, terminal `session.execution.succeeded`, `outcome: succeeded`, confirmed idle, `tokens {input 28509, output 11, cache_read 640}`, advisory cost 0.0 exactly as the probe predicted, and `delete: ok`; exit 0. The session was created in `/tmp/opencode/p2a-smoke`, not in this repository, so the all-`allow` ruleset had no write path into the project.

Remaining P2A gaps, recorded rather than claimed: live interrupt through this client, live recovery of an interrupted or lost session, and whether a host clears `time.idle` while busy. Each needs its own approval-gated turn; the unit-tested mappings are not a substitute.

## P2C run: independent dispatch budgets

Order: exact-commit P2B verification (RAPHAEL) → local MCP implementation
(MICHAEL) → independent MCP verification (RAPHAEL). Any blocking finding loops
through scoped remediation and fresh verification. P1P and P1SRP remain queued.
Historical dispatches above are not charged to this run.

Freeze three non-transferable ceilings at launch: development **4**, remediation
**2**, independent verification **6** (total **12**, including retries). Keep two
verification slots exclusively for remediation follow-ups; general reviews can
use at most four. These are dispatch counts, separate from provider spend and
concurrency limits.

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
