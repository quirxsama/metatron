# Skill discovery and routing

Metatron coordinates **roles** and **skills** separately. A role decides who performs a
task; a skill supplies a workflow, domain procedure or specialized method. A skill name
listed here is a discovery candidate, never proof of installation.

## Discovery order

1. Read repository-local instructions (`AGENTS.md`, `README`, contribution docs,
   `PRODUCT.md`, `DESIGN.md`, tests and build configuration).
2. Inspect the live host skill catalog and descriptions.
3. Optionally use `scripts/metatron.py inventory --query 'terms'` as a local metadata hint.
4. Confirm exact skill name, source, prerequisites, invocation method and availability.
5. Load only selected skill bodies before applying them. Respect their approvals and limits.
6. If a named skill is unavailable, do not silently fetch, imitate or claim it was used.

## Candidate routing map

| Work type | Roles | Candidate skill families (only if installed) |
|---|---|---|
| Repository/source research | URIEL | research, agent-reach, find-docs, feature-research, code-research |
| UI design | JOPHIEL | impeccable, hallmark, design-taste-frontend, appllama-app-design-skill, redesign-existing-projects, stitch-design-taste |
| Architecture/planning | RAZIEL | codebase-design, domain-modeling, writing-plans, ponytail |
| Implementation | MICHAEL | test-driven-development, systematic-debugging, antislop, ponytail |
| UI implementation | MICHAEL + JOPHIEL contract | antislop-ui, antislop-layoutmobile, antislop-copywriting, impeccable implementation workflow |
| Rendered UX review | GABRIEL | impeccable review guidance, antislop-ui, antislop-human, antislop-layoutmobile |
| Technical review | RAPHAEL | code-review, ponytail-review, verification-before-completion |
| Reverse engineering | URIEL + REA workflow | reverse-engineering-anything (REA), relevant binary-analysis tools |
| Version-sensitive library/docs | URIEL or RAZIEL | Context7 or official-doc search workflow |

Do not assume all listed candidates exist. The catalog and actual instructions win.

## Compatibility rules

- **Impeccable:** a candidate design authority. Read its actual setup/context/approval
  protocol. Do not treat it as mandatory for non-UI tasks.
- **AntiSlop:** for UI/copy/mobile tasks, follow the installed core and relevant modules,
  including its actual mode resolution and any required direction approval. Do not assume
  a global mode or bypass its gates with another skill.
- **TDD:** use one primary TDD protocol where appropriate. Do not run two overlapping
  meta-workflows that compete for authority.
- **Ponytail:** implementation simplification, not a replacement for design, security,
  architecture or necessary verification.
- **Context7:** useful for unfamiliar/version-sensitive libraries. Verify actual tool
  availability and current documentation version.
- **Ensemble:** worker transport, not a skill-based second orchestrator.
- **REA:** a specialized artifact-analysis workflow, not a general shortcut for reading
  ordinary source code. See `rea.md`.
- **Finish Guard/DCP/other host integrations:** respect installed behavior and never
  disable or override them silently.

## Skill conflict resolution

1. Identify whether the conflict is real (different task phase, scope or prerequisite may
   explain apparent differences).
2. Compare explicit restrictions, mandatory approvals, phase boundaries and output rules.
3. Higher-priority user/project requirements and host safety take precedence, but never
   use one skill to evade a safety gate.
4. Select one primary workflow and compatible supporting skills.
5. If unresolved, stop and ask METATRON to surface the conflict rather than blending it.
