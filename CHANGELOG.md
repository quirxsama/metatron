# Changelog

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
