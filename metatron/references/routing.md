# Role routing and activation rules

Use this document to decide **who is called, why, when, and who is deliberately omitted**.
A role is dispatched only when its deliverable changes the outcome or reduces material
risk. Never call an agent just to make the activity look sophisticated.

## Activation matrix

| Role | Dispatch when | Do not dispatch when | Required output |
|---|---|---|---|
| SCOUT / URIEL | Unknown codebase, ambiguous requirements, external research, unfamiliar dependency, unclear failure, version-sensitive behavior, competing approaches, artifact inspection | The relevant files/answer are already known and the task is a trivial localized change | Evidence-backed findings, paths/citations, unknowns, risks, recommendation options |
| VISIONARY / JOPHIEL | New UI, major UI change, redesign, visual identity, design system, complex interaction, user-facing information hierarchy, substantial responsive work | Backend/API/CLI-only change; isolated CSS correction with clear intended appearance; no visual surface | Approved or explicitly assumed design contract and measurable UX criteria |
| ARCHITECT / RAZIEL | Cross-module work, new service/domain, API or schema design, state/data flow, concurrency, migration, non-trivial security/performance boundary, several dependent tasks | One-file fix, isolated text change, routine implementation with established pattern | Architecture contract, interfaces, dependency graph, migration/rollback and test strategy |
| FORGE / MICHAEL | Any authorized source/config/test/documentation change that must be implemented | Explanation, research-only request, audit-only request, missing approval, unresolved contract | Scoped diff, tests/checks actually run, assumptions, blockers and handoff |
| ORACLE / GABRIEL | Rendered UI changed; interaction, responsive layout, keyboard/focus, accessibility or visual regression must be checked | Backend-only work; no rendered artifact; no available rendering tool (in that case report unavailable, do not fake it) | Reproducible UX findings with screenshot/viewport/device evidence and severity |
| SENTINEL / RAPHAEL | Integrated code change; auth/security/data integrity; migrations; dependencies; critical path; multi-agent feature; release/audit gate | Pure explanation or untouched documentation; tiny trivial edit when independent review adds no value | Independent findings with file/line evidence, checks run/not run, severity and residual risk |

## Decision sequence

1. **Is a change required?** If no, do not call MICHAEL. Use URIEL for research, RAPHAEL
   for an independent technical audit, or GABRIEL only for rendered UX inspection.
2. **Is the current state/requirement uncertain?** If yes, call URIEL before committing to
   a solution. URIEL may split research into disjoint questions, but all remain read-only.
3. **Does the change alter system boundaries or contracts?** If yes, call RAZIEL. For
   non-trivial user-facing surfaces, call JOPHIEL as a separate design owner.
4. **Does the change affect visible UI/interaction?** If yes, JOPHIEL defines intended
   behavior when design is material. GABRIEL checks the built result after integration.
5. **Does code need to change?** Call MICHAEL with exact write scopes and accepted
   contracts. Multiple MICHAEL instances are permitted only for disjoint scopes.
6. **What can independently fail?** Call RAPHAEL for technical verification and GABRIEL
   for rendered UX verification. Do not substitute one for the other.

## Scenario routing

| Request or task | Preferred route | Conditional additions | Explicit omissions |
|---|---|---|---|
| “Explain this function” | Direct answer or URIEL | RAPHAEL only for an audit | No MICHAEL/JOPHIEL/GABRIEL |
| One-line typo or isolated low-risk fix | Lite direct or MICHAEL | Targeted test | No full team |
| Reproducible crash, root cause unknown | URIEL → MICHAEL → RAPHAEL | RAZIEL if root cause crosses boundaries | JOPHIEL/GABRIEL unless UI-related |
| API endpoint in established architecture | MICHAEL → RAPHAEL | URIEL if conventions unclear; RAZIEL if contract changes | JOPHIEL/GABRIEL |
| New API/versioned contract | URIEL → RAZIEL → MICHAEL → RAPHAEL | Migration/security specialists as installed skills | JOPHIEL/GABRIEL unless visible client work |
| New UI screen | URIEL (if needed) → JOPHIEL + RAZIEL (if needed) → MICHAEL → GABRIEL + RAPHAEL | Accessibility skill, user research skill | Never ask GABRIEL to create the design |
| CSS bug with screenshot and intended layout known | MICHAEL → GABRIEL | RAPHAEL if logic or shared styles risk regression | JOPHIEL unless the desired design is unclear |
| Full redesign | URIEL → JOPHIEL + RAZIEL → MICHAEL → GABRIEL + RAPHAEL | Product/research skills | Multiple competing design leads |
| Authentication/authorization change | URIEL → RAZIEL → MICHAEL → RAPHAEL | Security skill, threat modeling | JOPHIEL/GABRIEL unless UI changes |
| DB/schema migration | URIEL → RAZIEL → MICHAEL → RAPHAEL | Backup/rollback validation, DBA skill | JOPHIEL/GABRIEL unless UI changes |
| Library upgrade | URIEL → RAZIEL if breaking/API changes → MICHAEL → RAPHAEL | Context7/docs skill, compatibility matrix | JOPHIEL/GABRIEL unless UI changes |
| Security audit, no remediation requested | URIEL and/or RAPHAEL | Specialist security skill | MICHAEL unless remediation authorized |
| Research/comparison, no code | URIEL | RAPHAEL for high-stakes technical claim validation | MICHAEL/JOPHIEL |
| Reverse engineer a shipped binary | URIEL for context + REA workflow owner → RAPHAEL for evidence audit | REA skill, sandbox/lab tools | MICHAEL unless separately authorized remediation is needed |
| Docs-only change | URIEL if source facts need gathering → MICHAEL or direct | RAPHAEL for API-critical docs | JOPHIEL/GABRIEL |

## Risk and uncertainty modifiers

Increase the review depth, not automatically the team size:

- **High impact:** auth, payment, personal data, secrets, data deletion, production
  migration, permissions, supply chain, update mechanism. RAZIEL and RAPHAEL are
  normally mandatory for changes; require explicit human approval for risky actions.
- **High uncertainty:** undocumented system, unfamiliar dependency, unclear reproduction,
  conflicting sources. Add URIEL before implementation.
- **Visual impact:** new components, design-system changes, responsive redesign, complex
  flows. Add JOPHIEL before implementation and GABRIEL after a real render.
- **Cross-domain:** API + database + UI + deployment. Use RAZIEL to partition interfaces;
  use separate MICHAEL tasks with disjoint scopes.
- **Low impact and low uncertainty:** keep Lite or a single scoped worker. Do not summon
  reviewers just to satisfy a ritual; still run appropriate local checks.

## Optional routing score

When role selection is unclear, score each dimension 0–2: information uncertainty,
architecture novelty, implementation scope, visual impact, independent assurance need.
Use the score to choose workflow depth, not to blindly summon roles:

- `0–2`: Lite; direct work or one role.
- `3–5`: Standard; select only the roles tied to non-zero dimensions.
- `6–8`: Standard with explicit dependencies; consider independent reviewers.
- `9–10`: Orchestra candidate; confirm that work really has parallelizable streams.

A high score does not justify parallelism when tasks share the same write scope.
