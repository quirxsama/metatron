# Release acceptance criteria

All rows are necessary for a stable 4.0.0 release. No completion claim follows solely from a worker report. Attach commands, output, artifact digests and relevant screenshots to the release candidate.

| Gate | Required observed evidence |
|---|---|
| Shared core | Community builds independently from the locked public dependency graph. Same legacy plan fixtures load or have explicit versioned migration errors; test all DAG and mode ceilings, identity, retries, scopes and approval rules. |
| Runtime and recovery | Race-safe checkpoints, structured events, no duplicate ambiguous dispatch, tested cancellation/timeout/reconciliation, dirty worktree preservation and scope limitations documented. |
| Shared performance | Event-driven scheduling with no routine selection model call; measured orchestration overhead, critical-path and integration latency; evidence reuse proven by digest; complexity governor rejects disproportionate decomposition; no mandatory gate removed. |
| Specialist requests | Structured SRP fields validated, all five decisions exercised, duplicate and over-budget requests refused, only the conductor dispatches, and no scope/permission expansion. |
| Routing | Community presets compile deterministically and make no per-task routing call; Pro MIR registry provenance, Locked/Preferred/Adaptive policies, fallback/escalation, unknown-capability refusal and frozen spend are tested; conductor-model swap requires approval. |
| OpenCode adapter | Official SDK/API probe records worker session, model, event, cancellation, permission and usage support against a pinned version; experimental status until all pass; engine builds without host-specific types. |
| Host and protocol | Real tested OpenCode Linux workflow; current MCP initialization, tool contracts and permission-denial tests. Distinguish portable/MCP/native/full/experimental/unsupported per host. |
| Community surfaces | Markdown fallback without Rust and native paths with Rust, all six roles, optional extensions, CLI JSON/exit codes, basic TUI keyboard/resize. |
| Pro superset | Integration runs all Community contracts in Pro; public archive contains no private modules/URLs. Pro SQLite project isolation, manual overrides, adaptive routing constraints, budget accounting and upgrade/downgrade checks pass. |
| Hermes | Three policies plus escalation/approval and independent-review denial cases pass; no mandatory verification may be skipped. Benchmark evidence precedes performance claims. |
| Mission Control | Authenticated, loopback-first dashboard driven by actual runtime events; graph/timeline/controls functional, independent responsive and accessible verification, no invented progress. |
| Hardening | Unit, integration, realistic end-to-end and platform suites; independent security review complete with critical/high issues resolved and remaining lower findings disclosed. |
| Distribution | Portable ZIP, source and tested binaries with checksums, owner-reviewed Pro legal terms, retained MIT/third-party notices, installers with addressed backup/rollback cases, compliant marketplace artifacts and actual demos. Owner approval for remote publication. |

**Full release gate: not qualified.** The [implementation ledger](ROADMAP.md)
records Linux CLI, PTY and MCP observer checks. Live routed completion
and interruption reconciled after reopening the ledger. A deleted idle session
and an offline service retained the original reservation. Two tool-free live
sessions overlapped and reconciled separately. Real linked Git tests
with a fake driver cover group preflight, partial submission, repeated recovery, commit-bound reports, bounded
rechecks, serial handoff, exact merge inspection and joint acceptance.
They do not establish authentication of real runners or reviewers. Killing
the service mid-turn and restarting preserved one submission and the
recovery fence; the persisted busy state did not prove continued execution.
Concurrent scoped edits and cross-scope denials passed with real OpenCode
tools and a local scripted provider. The joined Git fixture uses synthetic
review identities. Production permission enforcement, served-model
identity and the [comparative suite](BENCHMARK_PLAN.md) remain unverified.
The published Community build does not close these gates.
