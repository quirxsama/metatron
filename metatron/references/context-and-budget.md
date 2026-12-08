# Context, models and budget discipline

## Prompt construction

Keep METATRON's context as a compact decision ledger:

- user objective and constraints;
- accepted architecture/design decisions;
- current task DAG and status;
- important discoveries with source paths;
- active risks, approvals and unresolved blockers;
- actual backend/session handles and budget use.

Workers receive only relevant paths, findings, contracts and checks. Do not send the full
conversation, every skill body, full logs or unrelated code. Store large outputs in a
controlled scratch location and pass a concise summary with exact references.

## Skill context

Discover once, rank candidates, then load selected skills as needed. Do not repeatedly scan
the inventory without new evidence. A skill's metadata is not a substitute for reading its
instructions. Workers load only the specific skills named in their task payload.

## Model selection

- Preserve the user's configured lead model and host model policy.
- Prefer economical competent workers for bounded research, implementation and mechanical
  tasks when the backend exposes model selection.
- Escalate complex reasoning or a failed task at most once within the approved pool.
- Never hardcode provider model IDs, assume model availability, or silently change user
  settings.
- Never claim actual token/cost measurements unless the host provides them.
- Do not use a paid fallback or incur new charges without authorization.

## Parallelism

Ten is the Orchestra ceiling, not an objective. Dispatch only when independent work exists.
Use lower concurrency when:

- tasks share write scopes or unstable contracts;
- context or model capacity is limited;
- review/integration cannot keep up;
- the host has limited worker slots;
- the task is more efficiently solved serially.

A useful default is one worker for a narrow task, two to four for Standard, and only the
number needed (up to ten) for Orchestra.

## Budget accounting

Count every confirmed spawn and retry as a dispatch. Record actual backend handles. If a
spawn fails before a worker exists, record the failure in the run ledger but do not claim a
successful dispatch unless the host actually created it. The scheduler's budget counts
started attempts; METATRON also tracks any orchestration overhead not represented there.

Do not let a worker spend beyond the approved task or tool scope. Do not broaden a task
because it has spare tokens or spare worker slots.
