# Changelog

## 4.1.0 — Journal-only sessions

Adds a second session kind so an out-of-band tool can write the budget journal
without touching dispatch state. No command changes and no checkpoint change.

- **Journal-only session.** `Runtime::open_journal_only` opens a run that can
  read a snapshot and write budget approvals and records, and refuses
  `reserve`, `attest`, `report` and `control` with `journal_only_session`, so a
  budget tool can no longer fence a live run. The ordinary `Runtime::open` and
  `Runtime::create` paths are unchanged and still project the recovery fence on
  their first write. A journal-only snapshot is fence-free: its `ready()` and
  `unreconciled()` describe the journal, not the liveness of whoever is driving
  the run, and must not be used to decide dispatch.
- **Breaking change: `RuntimeError` is `#[non_exhaustive]`.** The new
  `JournalOnly` variant made the enum match-visible, so this release takes the
  break once explicitly instead of leaving every future variant breaking: a
  downstream exhaustive match on `RuntimeError` must add a wildcard arm, and
  downstream code can no longer construct its variants directly (the `From`
  conversions still work). In-tree consumers already match with a wildcard and
  their error codes are unchanged. A consumer pinned to `v4.0.0` keeps working
  unchanged until it upgrades.

## 4.0.0 — Community budget journal and stable entry point

First stable Community release of the Rust workspace. It keeps the 4.0.0-alpha.1 commands and
adds the shared journal the private Pro edition reads. It ships no Pro capability: `budget` and
`memory` commands exist only in the private tree.

- **Checkpoint version 3.** The budget journal lives in the checkpoint, so the schema moved from
  version 1 to version 3 in one step. `Run::restore`, `ArchivedRun::replay_readonly` and
  `Runtime::snapshot` accept exactly version 3 and refuse any other version before replaying
  any event, normally with `unsupported lifecycle checkpoint version` (a file that does not
  decode as a checkpoint fails earlier as `checkpoint_unavailable`); the internal replay behind
  every writer applies the same fence. There is no migration and no downgrade; a run
  created with `4.0.0-alpha.1` is refused and must be recreated with `init`. The alpha wrote
  version 1, so no journal is left half-migrated: an alpha state directory must be emptied
  before `init` creates a version 3 run in its place.
- **Budget journal in the core.** `approve_budget` freezes a whole ceiling on the first approval
  (cost micros, input tokens, output tokens, currency and an unknown-attempt cap); later
  approvals that differ are refused. `record_budget` writes cumulative figures per attempt that
  may only rise or fill an unknown dimension. `budget_status` reports `recorded`, `estimated` and
  `unknown_attempts` separately and never merges them. `reserve` refuses with
  `budget_exhausted` when recorded plus estimated figures exceed a ceiling dimension or when the
  unknown cap is reached. An attempt that closes without a record stops holding its estimate and
  counts as an unknown close, so a retry can proceed.
- **Bounded journal.** At most 16 approvals per run, 6 record events per attempt, and actor and
  evidence shorter than 96 bytes. A first approval that cannot be financed inside the checkpoint
  is refused with `Store(TooLarge)` rather than freezing a partial ceiling.
- **Reserved capacity.** Budget and reconciliation writes hold their own credit inside the 1 MiB
  checkpoint, so a run at its ceiling can still write the records that clear it. A run admits ten
  attempts without a frozen ceiling and nine with one. After an unusually deep crash sequence a
  second reconciliation may be refused, but `Terminal`, `SettleFailure` and `Control(Cancel)`
  still commit and the recorded figures survive.
- **Archived journal reads.** `ArchivedRun::replay_readonly` rebuilds a run from a checkpoint
  without a live checkout, refuses a supplied observation rather than ignoring it, and cannot
  dispatch or reserve.
- **CLI as a library.** `crates/metatron-cli` exposes `metatron_cli::run(args) -> ExitCode`;
  `main.rs` is a thin wrapper. Command output, error codes and exit codes are unchanged.
- **Documentation.** `ARCHITECTURE.md` records that budget figures are operator-declared and that
  host settlement is still unimplemented; `docs/design/srp-performance.md` marks its version
  plan as future design; `README.md` states the worktree capacity and the frozen-ceiling
  admission boundary.

Not verified by this release:

- The declared floors are not exercised: Rust 1.89 (provisional dependency resolution floor,
  verified on 1.99.1) and Python 3.9 (verified on 3.14.10).
- Non-Linux hosts: the CLI is Linux-only and invokes `/usr/bin/git`; macOS, Windows and other
  installers are unexercised.
- Unattended worker effects: no worker, host mutation or model turn is qualified.
- `cargo install` without `--offline` is unproven.
- No cost figure is measured by this release. Every recorded number is operator-supplied.

## 4.0.0-alpha.1 — Community entry point

Community alpha for the Linux source install. This is not a stable release and ships no Pro
capability.

- Added `crates/metatron-git`, a read-only Git consumer and worktree binding. It inspects one
  detached linked worktree: pointer, registration, object format, index and tree contents, and
  an allowlisted repository-local configuration. It rejects a dirty worktree, an unsupported
  pointer or registration, and an identity mismatch without writing to the checkout.
- Added `metatron-cli` with three commands. `metatron validate PLAN [--emit-v2]` accepts or
  rejects a bounded plan. `metatron init` publishes one private checkpoint. `metatron status`
  projects it as `revision`, `state`, `dispatches`, `occupiedSlots`, `unreconciledAttempts`,
  `ready` and `observerCommand`. Failures print one `{"error":{"code":...,"message":...}}`
  object: `usage`, `invalid_plan`, `invalid_state`, `state_not_empty`, `invalid_umask`,
  `git_binding_rejected`, `worktree_dirty`, `checkpoint_unavailable`, `checkpoint_limit`,
  `lifecycle_rejected`, `durability_uncertain` and `output_failed`. `README.md` states the
  binding and state preconditions and the `init` exit behavior.
- Added `crates/metatron-mcp`, a local stdio server. The observer advertises read-only `status`
  only; the conductor also advertises `reserve`, `pause`, `resume`, `cancel` and `retry`. Both
  protocol families are supported: legacy `2025-11-25` with `initialize` and
  `notifications/initialized`, and modern `2026-07-28` with `server/discover` and per-request
  version metadata. One family per process. A checkpoint directory without both native state
  files is refused before the store opens.
- Updated the installer profile and documentation: the portable skill installs into five
  host skill directories with dry-run, host selection, backup and refusal of existing targets;
  the OpenCode child-agent profiles remain a separate optional adapter; the README now
  documents the host and Git profile, the local configuration allowlist and the `status`
  projection.

Not verified by this release:

- The declared floors are not exercised: Rust 1.89 (provisional dependency resolution floor,
  verified on 1.99.1) and Python 3.9 (verified on 3.14.10).
- Non-Linux hosts: the CLI is Linux-only and invokes `/usr/bin/git`; macOS, Windows and other
  installers are unexercised.
- Unattended worker effects: no worker, host mutation or model turn is qualified. The alpha
  gate covers the CLI workflow, the observer projection and host discovery only, and a live
  OpenCode check made no model turn.
- `cargo install` without `--offline` is unproven.

## 3.0.0 — Metatron identity and multi-host packaging

- Established **METATRON** as the sole conductor identity throughout package metadata,
  skill content, helper CLI, paths, documentation, tests and installers.
- Reserved METATRON for the conductor and assigned **RAZIEL** to the ARCHITECT worker,
  eliminating the previous identity collision.
- Standardized the skill directory and helper as `metatron/` and `metatron.py`.
- Added global installation for Codex, Claude Code, OpenCode, Gemini CLI and Cursor.
- Added platform selection, dry-run, conflict refusal and backup-before-replacement behavior.
- Kept native OpenCode child-agent profiles as an optional separate adapter; the ARCHITECT
  child-agent ID is `raziel`.
- Updated plan schema, examples, role maps, tests and all documentation to the new identity.
