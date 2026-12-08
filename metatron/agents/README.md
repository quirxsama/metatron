# Archangel agent profiles

These are copy-ready role contracts for METATRON. They are deliberately host-agnostic:
they do not assume a model ID, tool name, permission schema or agent registration format.
METATRON reads the relevant profile and passes it to the real worker backend discovered
in the current session. The codename is a display identity, not a backend agent ID. Native OpenCode-ready
subagent files are also supplied separately under `adapters/opencode/agents/`.

| Profile | Codename | Scope |
|---|---|---|
| `scout.md` | URIEL | Read-only discovery and research |
| `visionary.md` | JOPHIEL | Design contract only |
| `architect.md` | RAZIEL | Architecture and planning contract only |
| `forge.md` | MICHAEL | Bounded implementation |
| `oracle.md` | GABRIEL | Read-only rendered UX review |
| `sentinel.md` | RAPHAEL | Read-only technical review |

Every dispatch must prepend the shared worker contract in `references/agent-dispatch.md`
and append task-specific goal, dependencies, selected skills, scope, checks and stop
conditions. Never give an agent a vague role-only request.
