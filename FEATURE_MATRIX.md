# Edition feature matrix

The table describes the target 4.0 editions. A target does not indicate availability.

| Capability | 3.0 baseline | Community target | Pro target |
|---|---|---|---|
| Portable skill; six Archangels | Available | Included | Same Community capability |
| Lite, Standard, Orchestra | Skill and Python policy | Included, mechanically enforced with runtime | Same Community capability |
| Deterministic Rust DAG, checkpoint and evidence | Python tracker with limited evidence/recovery | Included | Same Community capability |
| Worktree coordination; Skill Guardian; OpenCode adapter | Prompt-level guidance and optional static profiles | Included | Same Community capability |
| Optional specialist extensions | Not present | Included | Same Community capability |
| MCP, CLI and TUI | Python helper CLI only | Included | Same Community capability |
| Manual model selection and usage | Host-dependent guidance | Included where backend supports it | Included plus optional adaptive routing |
| Dispatch budget and current-run state | Helper counts starts | Included | Included plus cost/token budgets, analytics and optimization |
| Complexity governor; event-driven performance | Not present | Included | Same Community capability |
| Specialist Request Protocol | Prompt-level escalation only | Included | Same Community capability |
| Routing preset compiler; manual routing | Host-dependent guidance | Included, deterministic presets | Advisory MIR plus adaptive policy bounded by approved pools |
| OpenCode SDK adapter | Prompt-level skill | Included where the host capability probe passes | Same Community capability |
| Lightning Fast/Turbo/Extreme and Michael Swarm | Not present | Not shipped | Included |
| Persistent project memory | Not present | Not shipped | Included |
| Mission Control | Not present | Not shipped | Included |

Licensing and proposed pricing: Community MIT; Pro proprietary additions with retained MIT notices, $9.99 one-time. The release checks must compare real artifacts, build Community without access to private dependencies, exercise all Community modes in Pro, and reject proprietary contents in Community archives.
