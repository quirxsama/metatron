# OpenCode and worker-backend adapters

Use only tools exposed by the current host session and obey their live schemas. This
reference describes selection principles, not a guarantee that any tool is installed.
For current OpenCode versions, project-local Markdown agents live under
`.opencode/agents/<name>.md` and global agents under `~/.config/opencode/agents/<name>.md`.
The package includes ready native profiles in `adapters/opencode/agents/`; see the
adapter README and official documentation at https://opencode.ai/docs/agents.

## Backend selection

Choose one backend per run:

1. **Ensemble** when its skill/tools are installed, exposed and suitable for persistent
   parallel teamwork.
2. **Native subagents** when available and Ensemble is absent or unsuitable.
3. **Serial degraded mode** when no worker backend is available.

Do not mix backends in one run to evade capacity, permission or failure constraints. Do not
spawn duplicate work in native workers while an Ensemble teammate is already responsible.

## Ensemble route

If `team_spawn` and related operations are exposed:

- Read the installed Ensemble skill/docs and discover exact argument schemas.
- Use one team owned by METATRON; do not create a second leader.
- Discover team creation, task creation, spawning, status, messaging, integration and
  cleanup operations before using them.
- Assign distinct task IDs, role profiles and user-configured models when supported.
- Verify returned worktree/branch details and actual state. Teammate naming does not
  prove that work is isolated.
- Integrate only accepted results, inspect diffs and re-run impacted checks.
- Do not force-merge or clean up user branches/worktrees without permission.

Upstream reference: https://github.com/hueyexe/opencode-ensemble

## Native subagent route

- Discover actual exposed Task/agent tools and allowed agent types.
- Map role profiles to the closest available worker type; role names are not assumed to be
  native agent IDs.
- Pass the shared worker preamble, the relevant Archangel profile and task payload.
- Use parallel dispatch only if the host supports it. Otherwise work serially.
- For shared working directories, use the DAG scope-conflict rules and inspect real diffs
  between tasks.

## No-worker route

If no worker is exposed:

- For low-risk Lite work, METATRON may execute directly.
- For high-risk work requiring genuinely independent review, do not pretend that direct
  self-review is independent. Stop or disclose the limitation and ask for another
  authorized reviewer/backend.
- For Standard/Orchestra work, reduce to serial steps only when that still meets the
  user's requested assurance level.

## Model selection

Respect host configuration. Discover available model choices if the backend exposes them.
Prefer lower-cost capable workers for bounded tasks and preserve the configured strong lead
for orchestration. Never invent IDs, override user settings, buy credits or trigger paid
fallbacks without permission.

## Configuration safety

Do not silently modify `opencode.json`, `ensemble.json`, global `AGENTS.md`, plugin
configuration, model routing or global permissions. If registration/configuration is
necessary, prepare a proposed change and obtain approval first.
