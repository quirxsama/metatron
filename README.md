# Metatron 3.0.0

**Metatron is a role-routed multi-agent orchestration skill.** It coordinates six specialist Archangels, installed skills, dependency-aware task plans, bounded parallel execution and independent verification. Metatron is the sole conductor; it is not a seventh worker.

## The Archangels

| Operational role | Archangel | Responsibility |
|---|---|---|
| SCOUT | **URIEL** | Research, requirements, codebase discovery and evidence |
| VISIONARY | **JOPHIEL** | UI/UX direction, visual systems and interaction contracts |
| ARCHITECT | **RAZIEL** | System architecture, interfaces, data flow and task decomposition |
| FORGE | **MICHAEL** | Bounded implementation, tests and approved fixes |
| ORACLE | **GABRIEL** | Independent inspection of the real rendered user experience |
| SENTINEL | **RAPHAEL** | Independent technical, security and regression review |

**METATRON** is the conductor and highest-level coordinating identity in this naming scheme. RAZIEL is the ARCHITECT worker; the two are intentionally distinct.

## Role routing

- **URIEL**: material unknowns, unfamiliar repositories, external research, changing dependencies and unclear root causes.
- **JOPHIEL**: new screens, redesigns, design systems, complex user-facing flows and responsive design.
- **RAZIEL**: non-trivial architecture, APIs, schemas, data flow, migrations, concurrency and dependent workstreams.
- **MICHAEL**: scoped implementation, tests and approved fixes. He does not review his own work.
- **GABRIEL**: real rendered UX, workflows, viewports, focus and accessibility after UI integration.
- **RAPHAEL**: independent technical, security and regression review after integration.

The complete activation matrix, exclusions and scenario combinations live in `metatron/references/routing.md`.

## Portable Agent Skills installation

The portable skill installs into user-level skill directories for Codex, Claude Code, OpenCode, Gemini CLI and Cursor.

| Host | Global skill directory |
|---|---|
| Codex | `~/.agents/skills/metatron/` |
| Claude Code | `~/.claude/skills/metatron/` |
| OpenCode | `~/.config/opencode/skills/metatron/` |
| Gemini CLI | `~/.gemini/skills/metatron/` |
| Cursor | `~/.cursor/skills/metatron/` |

Requirements: Python 3.9+ and POSIX shell. Linux/macOS are supported; on Windows use WSL or Git Bash.

```sh
sh install.sh --dry-run
sh install.sh
sh install.sh --platforms codex,claude,opencode
sh install.sh --replace
```

### Native OpenCode subagents

Six native OpenCode `mode: subagent` profiles are included separately:

```sh
sh adapters/opencode/install.sh --global --dry-run
sh adapters/opencode/install.sh --global
```

## Package contents

- `metatron/SKILL.md`: portable entry point
- `metatron/agents/`: six specialist role contracts
- `metatron/references/`: routing, DAG, dispatch, security, skills, REA and verification
- `metatron/scripts/metatron.py`: standard-library DAG/state helper
- `metatron/schemas/`: plan schema
- `metatron/examples/`: feature, redesign and debug plans
- `adapters/opencode/`: native OpenCode subagents
- `tests/`: unit tests

## Plan helper

```sh
python3 metatron/scripts/metatron.py validate metatron/examples/feature.json
python3 metatron/scripts/metatron.py roles
python3 metatron/scripts/metatron.py inventory --query 'design accessibility'
python3 metatron/scripts/metatron.py init /tmp/plan.json /tmp/state.json
```

The helper validates role alignment, dependency cycles, task budgets, path conflicts, state transitions and dispatch accounting. It does not launch agents or prove worker claims.

## Verification

GABRIEL verifies the rendered product and real user journey. RAPHAEL verifies source-level correctness, security, regressions and tests. Unrun checks are never reported as passing.

## License

See [LICENSE](LICENSE).
