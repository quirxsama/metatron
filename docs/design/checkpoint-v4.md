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
  The index is bounded at `8`; a larger value is `routing_binding_invalid`.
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

`activate` verifies the artifact's plan digest against the run plan, publishes
the immutable content-addressed copy at `<run-dir>/routing/policy-<digest>.json`
(owner-only file, atomic rename, directory sync) and only then commits the
activation event. A refusal after the artifact write leaves an unreferenced,
inert file. `reserve` reads the same artifact, requires its digest to equal the
journal's active digest, and selects the frozen decision by task, intent and
chain index; a slot the artifact does not freeze is refused
(`routing.reserve.route_unavailable`), never inferred. `status` reports the
journal's active digest and verifies exactly that artifact; a missing file is
reported as `artifact_missing`, not replaced with another archived policy.

## Deliberately not in this slice

- No routed host dispatch: the conductor's plain wave now fails closed with
  `routing_required`, and no code sends `reserve_routed` to a host.
- No live routing claim. The requested-and-served model identity proof required
  by `routing-mir.md` §15 is still missing from the host adapter.
- No automatic fallback or escalation advance, no route-failure accounting, no
  halt on missing evidence, and no artifact re-verification on resume. Those need
  journaled outcomes this slice does not add.
- No sidecar authority. The telemetry sidecar stays observation-only; activation
  and reservation authority live solely in the journal.
- No timestamps. Durations remain unmeasurable from the journal by design.
