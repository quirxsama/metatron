# Checkpoint version 4: opt-in routing records

Checkpoint version 4 exists for one reason: a run that activates a compiled
routing policy must record that decision and the route of every reservation in
the same journal that already owns dispatch state. Version 3 is unchanged and
remains the default. No run is migrated, and a version 3 journal is still read
exactly as before.

## Why a version bump

`Event { sequence, kind }` carries no timestamp, and the v3 event set has no
place for a policy digest or a route. Adding fields to `Event` would change every
stored journal and every consumer of the replay format. Two new event kinds in an
opt-in version are a smaller, checkable change:

- an unrouted run never writes them and keeps publishing version 3;
- a version 3 journal that contains one is refused, not reinterpreted;
- replay accepts both versions and rejects everything else.

## Version gate

| Stored | Accepted by `Run::replay` / `ArchivedRun::replay_readonly` | Written by `Run::checkpoint` |
| --- | --- | --- |
| 3, no routing events | yes | yes |
| 3, any routing event | no (`routing_events_require_checkpoint_version_four`) | never |
| 4, exactly one activation | yes | yes |
| 4, no activation | no (`routing_journal_invalid`) | never |
| anything else | no | never |

`Run::checkpoint()` writes version 4 only when an activation is present;
otherwise it preserves the stored schema, which is 3. Activation itself starts
from a version 3 journal and opts in on the first commit.

## Events

Both variants live in `EventKind::Routing(RoutingEvent)` and are **not**
`TrustedAction`s. `Runtime::attest` cannot append them; only
`Run::activate_routing` and `Run::reserve_routed` do. They carry no verification,
integration or host authority.

### `RoutingEvent::Activated(RoutingActivation)`

- `policy_digest`: lowercase 64-character SHA-256 of the compiled artifact.
- `plan_digest`: lowercase 64 characters, recomputed from the run's validated
  plan during replay; a stored value alone is never trusted.
- `actor`: non-blank, fewer than 96 bytes.
- `evidence`: non-blank, at most 512 bytes (the CLI names the archived artifact).

Activation is refused (`routing_activation_late`) unless the journal has zero
dispatches, no open attempt and no recovery fence. It is refused a second time
(`routing_activation_repeated`) and a malformed payload is refused
(`routing_activation_invalid`).

### `RoutingEvent::Reserved(RoutedReservation)`

- `reservation`: exactly the `Reserved` event it belongs to.
- `policy_digest`: must equal the active digest.
- `intent`: `primary`, `fallback` or `escalation`.
- `chain_index`: position inside the intent's own chain. The primary is `0`, the
  fallbacks are `1..`, and the escalation is `0` because its chain has one entry.
  New reservations reject a wrong intent/index pair or an index above `8`
  (`routing_binding_invalid`). Replay preserves the original v4 bounds check
  so older journals remain readable.
- `provider` and `model`: non-blank, at most 128 bytes each.

## Reservation rules

- Once a policy is active, `Run::reserve` refuses with `routing_required`: a
  plain reservation could bypass the compiled route, so it fails closed.
- `Run::reserve_routed` refuses before activation
  (`routing_activation_required`), validates the binding shape
  (`routing_binding_invalid`), then applies the same readiness and budget checks
  as a plain reservation.
- The routed reservation appends `Reserved` and its `Routing::Reserved` marker in
  one journal transaction. `Runtime::reserve_routed` adds
  `ReservationPersisted` in that same transaction, so an observer never sees a
  reservation without its route or an acknowledgement without the reservation.
- Replay requires the marker to immediately follow its `Reserved` event. A
  journal that ends with an unmatched reservation, or whose marker names another
  policy, is refused with `routing_mismatch`.

## CLI

```
metatron routing activate --policy POLICY --run-dir DIR \
  --source SOURCE --repo ASSIGNED --baseline FULL_OID --run-id ID

metatron routing reserve --policy POLICY --task TASK \
  [--intent primary|fallback|escalation] [--index N] \
  --run-dir DIR --source SOURCE --repo ASSIGNED --baseline FULL_OID --run-id ID

metatron routing status --run-dir DIR --source SOURCE --repo ASSIGNED \
  --baseline FULL_OID --run-id ID
```

`activate` verifies the artifact's plan digest against the run plan, checks expiry, publishes
the immutable content-addressed copy at `<run-dir>/routing/policy-<digest>.json`
(owner-only file, atomic rename, directory sync) and only then commits the
activation event. A refusal after the artifact write leaves an unreferenced,
inert file. `reserve` requires the supplied policy's digest to match the
journal's active digest. It reopens the matching archive, verifies the digest,
checks expiry and selects the frozen decision from that archive by task, intent and
chain index; a slot the artifact does not freeze is refused
(`routing.reserve.route_unavailable`), never inferred. `status` reports the
journal's active digest and verifies exactly that artifact; a missing file is
reported as `artifact_missing`, not replaced with another archived policy.

At or after `valid_until_unix_s`, both CLI mutations refuse with
`routing.policy.expired`. A missing or unverifiable active archive blocks CLI
reservation with `routing.policy.evidence_missing` even with a valid staging
copy. Both exit `3` without a journal write. A refusal does not journal a halt
or replace the policy; this version permits only one activation per run.

## Routed dispatch

`metatron_host_opencode` now has a routed wave alongside the plain one:

```
dispatch_wave(...)          // unchanged: one reserve per admitted task
dispatch_routed_wave(..., routes: &RouteTable, ...)
```

Both paths compare the entire normalized plan against the journal before
admission (`DispatchError::PlanMismatch`). Matching task IDs alone do not
establish that the goals, scopes and checks match.

`RouteTable` is a caller projection of the compiled artifact, keyed by task.
The caller must verify the active artifact, its freshness and membership of
each route. The library does not run the CLI's archive checks.
The CLI's `normal preview` and `normal step` build this table only from
the active archive, using the journal plan and primary index zero. `step`
rechecks the archive and expiry after the driver boundary check and before
dispatch. Recovery reads the recorded attempt instead: a missing or expired
policy prevents new work but cannot prevent observation of an existing worker.
`Run::reserve_routed` requires an active policy and validates binding shape.
The routed wave rejects an absent or malformed binding for any admitted task
before reserving or starting the first task (`DispatchError::Route`).

The routed wave prepares every create spec from the frozen `RouteBinding`
(`provider`/`model`) rather than the run backend. It then reserves each task
with `reserve_routed` before creation and never calls `Host::set_model`: the model travels on
the create request, so there is no second write that could disagree with it.

The plain wave keeps working on an unrouted run and now fails closed with
`routing_required` on an activated one. `dispatch_wave` and
`dispatch_routed_wave` share one loop; the routed entry point only supplies the
table.

### Evidence, not proof

After a routed create the conductor compares the host's answer with the request:

| Host answer | Report | Effect |
| --- | --- | --- |
| same provider and model | `RouteEvidence::Resolved` | the wave continues and the observation carries that model |
| different provider or model | none — the wave stops | `SpawnAmbiguous` is journaled, the attempt is left for reconciliation, the task is never prompted |
| no model identity | `RouteEvidence::Unreported` | the wave continues; the route is recorded without an echo |

`Resolved` means the host accepted and echoed the requested model on the session
it created. It is **not** proof of the upstream model that served the turn:
`docs/probes/opencode-sdk-1.19.3.md` records that the SDK exposes no field
distinguishing the requested from the actually served model, and §13 item 4 of
`routing-mir.md` keeps that unknown open. A mismatch is a contradiction the host
stated itself, so it is refused before the prompt; an absent identity is not a
contradiction, so it is reported as unknown rather than converted into a
permissive default.

Telemetry gains no new event kind. Routed observations reuse the existing
spawn/prompt kinds and fill their `model`/`provider` fields: the requested route
on `SpawnRequested`, the resolved model (when reported) on `SpawnConfirmed`,
`PromptRequested` and `PromptAccepted`. The sidecar stays observation-only.

## Deliberately not in this slice

- No live routing claim. The requested-and-served model identity proof required
  by `routing-mir.md` §15 is still missing from the host adapter; the routed wave
  reports `Resolved` or `Unreported`, never "served".
- No automatic fallback or escalation advance, route-failure accounting,
  persistent halt on missing evidence or general resume-time artifact check.
- No sidecar authority. The telemetry sidecar stays observation-only; activation
  and reservation authority live solely in the journal.
- No timestamps. Durations remain unmeasurable from the journal by design.
