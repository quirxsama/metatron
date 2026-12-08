# Verification and release gates

Verification is evidence collection, not a congratulatory message. A task is not complete
until the required acceptance checks have observable results.

## Technical gate — SENTINEL / RAPHAEL

Use for integrated implementation and proportionate to risk. Inspect:

- actual diff against the correct baseline, including untracked/generated files;
- behavior against requirements and accepted architecture;
- edge cases, invalid inputs, error paths and boundary conditions;
- API/schema compatibility and migration/rollback safety;
- authn/authz, secrets, injection, trust boundaries and dependency risk where relevant;
- concurrency, lifecycle, retries, idempotency and data integrity where relevant;
- test quality, meaningful coverage and maintainability;
- regression risk and unrelated user changes.

SENTINEL is read-only on production source. The author is never the sole technical reviewer.

## Experience gate — ORACLE / GABRIEL

Use only when rendered UX or interaction changes materially. Inspect the real integrated
application using available browser/device/screenshot/accessibility tools:

- primary user journey and navigation;
- layout, hierarchy, density, typography, components and visual consistency;
- mobile/tablet/desktop behavior at representative viewports;
- keyboard navigation, focus, semantics, accessible names and touch targets;
- loading, empty, error, success and disabled states;
- console/runtime errors visible during the flow;
- alignment with the approved design contract.

Static markup, source code or a design mock is not proof of the rendered experience. If
no rendering capability exists, mark the UX gate `NOT RUN` and state why. GABRIEL does not
rewrite the design; JOPHIEL owns direction.

## Mechanical gate

Use actual project commands where available:

- formatter;
- linter;
- type checker;
- unit/integration/e2e tests;
- build/package check;
- dependency/security scan where relevant.

Do not invent a command, install tooling, run destructive fixtures or imply a missing check
passed. Prefer targeted checks during development and one relevant integration suite after
integration. If integration changes a previously tested artifact, repeat impacted checks.

## Severity model

- **Critical:** unsafe/destructive behavior, data loss, serious security/privacy breach,
  compromised trust boundary or severe integrity failure.
- **High:** core acceptance criterion fails, major regression, exploitable weakness or
  release-blocking migration/compatibility defect.
- **Medium:** material non-blocking defect, meaningful edge-case failure or important test
  gap with a workaround.
- **Low:** limited polish, small usability issue or non-blocking maintainability concern.

Fix critical/high findings before calling the work complete. Medium/low findings may be
accepted only when within the user's scope/budget or explicitly documented as residual risk.

## Final release gate

Before reporting `COMPLETE`, confirm:

1. all required tasks are verified and all planned work is either complete or explicitly
   removed from scope with the user's agreement;
2. changed files and integration result are inspected;
3. relevant tests/build/lint/type checks have actual results;
4. RAPHAEL reviewed technical changes when required;
5. GABRIEL reviewed rendered experience when required and possible;
6. critical/high findings are resolved or the result is marked blocked/incomplete;
7. unrun checks, unavailable tools, assumptions and residual risks are disclosed;
8. dispatches/retries are counted from observed backend events, not guessed;
9. no user changes were lost and no unauthorized side effects occurred.

Final report format: outcome; implemented deliverables; changed files; verification
commands/results; RAPHAEL findings; GABRIEL findings; actual dispatch/retry count;
unrun checks; unresolved risks/limitations; status `COMPLETE`, `INCOMPLETE` or `BLOCKED`.
